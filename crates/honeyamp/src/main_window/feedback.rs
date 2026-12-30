//! What a key changed, when the window does not plainly show it: a toast at the bottom
//! says `Shuffle tracks`, `Volume 45%`, `Lyrics visual glow`.
//!
//! The player carries out its commands on a thread of its own and publishes its state
//! when something changed, so the toast is not made from the command but from the
//! state that answers it: a key [arms](Feedback::arm) its [`Topic`], and the next
//! state in which that part changed is [shown](Feedback::observe). A command that
//! changes nothing (the volume already at its top, shuffle set to the mode it is in)
//! gets no answer; after a short wait the toast shows the state as it is
//! ([`Feedback::tick`]), so that every key is seen to have been taken. Changes nobody
//! asked for here (the tray, the socket, a slider dragged) arm nothing and show
//! nothing.

use std::time::{Duration, Instant};

use gpui::{Context, Task};
use honeyamp_core::command::{Command, FilterOrder, LyricsSync, LyricsVisual, PowerSetting};
use honeyamp_core::config::OutputDelaySetting;
use honeyamp_core::player::{OutputDelayInfo, UiSettings};
use honeyamp_core::queue::{Placement, Repeat, Shuffle};
use honeyamp_i18n::tr;
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};
use honeyamp_ui::toast::ToastText;

pub(crate) fn repeat_label(value: Repeat) -> &'static str {
    match value {
        Repeat::Off => tr("card-off"),
        Repeat::All => tr("card-repeat-all"),
        Repeat::Block => tr("card-repeat-block"),
        Repeat::One => tr("card-repeat-one"),
    }
}

pub(crate) fn shuffle_label(value: Shuffle) -> &'static str {
    match value {
        Shuffle::Off => tr("card-off"),
        Shuffle::Tracks => tr("card-tracks"),
        Shuffle::Albums => tr("card-albums"),
    }
}

pub(crate) fn lyrics_visual_label(value: LyricsVisual) -> &'static str {
    match value {
        LyricsVisual::Off => tr("card-off"),
        LyricsVisual::Glow => tr("card-glow"),
        LyricsVisual::Aurora => tr("card-aurora"),
        LyricsVisual::Halo => tr("card-halo"),
        LyricsVisual::Drift => tr("card-drift"),
    }
}

pub(crate) fn lyrics_sync_label(value: LyricsSync) -> &'static str {
    match value {
        LyricsSync::Words => tr("card-lyrics-words"),
        LyricsSync::Lines => tr("card-lyrics-lines"),
    }
}

pub(crate) fn filter_order_label(value: FilterOrder) -> &'static str {
    match value {
        FilterOrder::Relevance => tr("card-relevance"),
        FilterOrder::View => tr("card-view-order"),
    }
}

pub(crate) fn power_label(value: PowerSetting) -> &'static str {
    match value {
        PowerSetting::Auto => tr("card-auto"),
        PowerSetting::Full => tr("card-full"),
        PowerSetting::Saver => tr("card-saver"),
    }
}

/// How long a toast about a change stays before it fades.
pub(crate) const STATE_TIME: Duration = Duration::from_millis(1400);
/// How long a note or an error stays: they are sentences to read.
pub(crate) const NOTE_TIME: Duration = Duration::from_secs(5);
/// How long a key waits for the player's answer before the toast shows the state as
/// it is.
const ANSWER_WAIT: Duration = Duration::from_millis(250);
/// How long after its key a change still answers it: later changes of the same part
/// (another track's lyric offset, say) are not the key's doing.
const ARMED_FOR: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastScope {
    General,
    SeekLimit,
    Offline,
    Device,
}

/// A window's toast, with its fade and the timer that begins hiding it.
pub(crate) struct ToastSlot {
    pub(crate) text: ToastText,
    pub(super) retry: Option<super::source::Retry>,
    pub(crate) shown: Tween,
    scope: ToastScope,
    _timer: Task<()>,
}

impl ToastSlot {
    pub(crate) fn show<V: 'static>(
        view: &mut V,
        slot: fn(&mut V) -> &mut Option<Self>,
        text: ToastText,
        time: Duration,
        cx: &mut Context<V>,
    ) {
        let open = slot(view);
        let clock = Clock::global(cx);
        let now = clock.now();
        // Key repeat extends the lifetime without restarting an entrance or
        // asking for frames once the toast is already fully visible.
        let shown = match open {
            Some(toast) if toast.shown.target() == 1.0 => toast.shown,
            Some(toast) => clock.tween_at(now, toast.shown.value(now), 1.0, Motion::FADE),
            None => clock.tween_at(now, 0.0, 1.0, Motion::FADE),
        };
        let timer = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(time).await;
            view.update(cx, |view, cx| {
                let _work = honeyamp_ui::debug::ui_work(cx, "timer: toast fade");
                if let Some(toast) = slot(view) {
                    toast.dismiss(cx);
                }
            })
            .ok();
        });
        *open = Some(ToastSlot { text, shown, retry: None, scope: ToastScope::General, _timer: timer });
        cx.notify();
    }

    fn dismiss<V: 'static>(&mut self, cx: &mut Context<V>) {
        if self.shown.target() != 0.0 {
            let clock = Clock::global(cx);
            let now = clock.now();
            self.shown = clock.tween_at(now, self.shown.value(now), 0.0, Motion::FADE);
            cx.notify();
        }
    }

    pub(crate) fn gone(&self, now: Time) -> bool {
        self.shown.target() == 0.0 && self.shown.done(now)
    }
}

impl super::MainWindow {
    pub(super) fn show_offline_progress(&mut self, cx: &mut Context<Self>) {
        self.notify_plugin(tr("offline-working").to_owned(), false, cx);
        if let Some(toast) = &mut self.toast {
            toast.scope = ToastScope::Offline;
        }
    }

    pub(super) fn dismiss_offline_progress(&mut self, cx: &mut Context<Self>) {
        if let Some(toast) = &mut self.toast
            && toast.scope == ToastScope::Offline
        {
            toast.dismiss(cx);
        }
    }

    pub(crate) fn notify_device_error(&mut self, reason: &str, cx: &mut Context<Self>) {
        self.notify_error(reason.to_owned(), cx);
        if let Some(toast) = &mut self.toast {
            toast.scope = ToastScope::Device;
        }
    }

    pub(super) fn dismiss_device_error(&mut self, cx: &mut Context<Self>) {
        if let Some(toast) = &mut self.toast
            && toast.scope == ToastScope::Device
        {
            toast.dismiss(cx);
        }
    }

    pub(crate) fn show_seek_limit(&mut self, text: String, cx: &mut Context<Self>) {
        self.line_seek = None;
        self.show_toast(ToastText::Note(text.into()), NOTE_TIME, cx);
        if let Some(toast) = &mut self.toast {
            toast.scope = ToastScope::SeekLimit;
        }
    }

    pub(crate) fn dismiss_seek_limit(&mut self, cx: &mut Context<Self>) {
        if let Some(toast) = &mut self.toast
            && toast.scope == ToastScope::SeekLimit
        {
            toast.dismiss(cx);
        }
    }
}

pub(crate) fn copied() -> ToastText {
    ToastText::Note(tr("card-clipboard").into())
}

/// A part of the player's state that a key changes without a visible sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Topic {
    /// Playback order and repeat mode.
    Shuffle,
    Repeat,
    /// `volume`: the slider shows the level, not the number.
    Volume,
    /// `mute`.
    Mute,
    /// `lyrics-visual`: the glow is subtle, and off over a quiet passage.
    LyricsVisual,
    LyricsSync,
    Instrumental,
    LyricsBars,
    UiScale,
    /// `toggle-waveform`.
    Waveform,
    /// `toggle-spectrum`.
    Spectrum,
    /// `toggle-format-info`: the chip shows only while something plays.
    FormatInfo,
    /// `zoom`: the covers grow, the level is not shown.
    Zoom,
    /// `filter-order`: shows only while the filter keeps something.
    FilterOrder,
    /// `power`: frame rates change where nothing says so.
    Power,
    /// `fps`: the same, one animation at a time.
    Fps,
    /// `network`: nothing on screen says whether honeyamp may fetch.
    Network,
    /// `musicbrainz-warnings`: the notes of albums out of view change.
    MusicbrainzWarnings,
    /// `artist-pictures`: the pictures of artists out of view change.
    ArtistPictures,
    /// `lyrics-offset`: the lines move by a tenth of a second.
    LyricsOffset,
    /// `output-delay`: everything shown moves by a few milliseconds.
    OutputDelay,
    /// `queue-random-album`: which album was queued.
    RandomAlbum,
    /// `queue-clear`: the queue may be hidden.
    QueueClear,
    /// `rescan`: runs in the background.
    Rescan,
}

impl Topic {
    /// The topic of a command's toast, or `None` for a command whose effect shows on
    /// its own: moving, opening, playing, switching views or panels.
    pub(crate) fn of(command: &Command) -> Option<Topic> {
        Some(match command {
            Command::Shuffle(_) => Topic::Shuffle,
            Command::Repeat(_) => Topic::Repeat,
            Command::Volume(_) => Topic::Volume,
            Command::ToggleMute => Topic::Mute,
            Command::LyricsBars(_) | Command::LyricsBarCount(_) => Topic::LyricsBars,
            Command::UiScale(_) => Topic::UiScale,
            Command::LyricsVisual(_) => Topic::LyricsVisual,
            Command::LyricsSync(_) => Topic::LyricsSync,
            Command::Instrumental(_) => Topic::Instrumental,
            Command::ToggleWaveform => Topic::Waveform,
            Command::ToggleSpectrum => Topic::Spectrum,
            Command::ToggleFormatInfo => Topic::FormatInfo,
            Command::Zoom(_) => Topic::Zoom,
            Command::FilterOrder(_) => Topic::FilterOrder,
            Command::Power(_) => Topic::Power,
            Command::Fps(_) => Topic::Fps,
            Command::Network(_) => Topic::Network,
            Command::MusicbrainzWarnings(_) => Topic::MusicbrainzWarnings,
            Command::ArtistPictures(_) => Topic::ArtistPictures,
            Command::LyricsOffset(_) => Topic::LyricsOffset,
            Command::OutputDelay(_) => Topic::OutputDelay,
            Command::QueueRandomAlbum => Topic::RandomAlbum,
            Command::QueueClear => Topic::QueueClear,
            Command::Rescan => Topic::Rescan,
            _ => return None,
        })
    }

    /// Whether the toast needs no answer from the player and shows at once.
    fn at_once(self) -> bool {
        self == Topic::Rescan
    }

    /// Whether this topic's part of the state differs between `old` and `new`.
    fn changed(self, old: &Watched, new: &Watched) -> bool {
        match self {
            Topic::Shuffle => old.shuffle != new.shuffle,
            Topic::Repeat => old.repeat != new.repeat,
            Topic::Volume => old.volume != new.volume || old.muted != new.muted,
            Topic::Mute => old.muted != new.muted,
            Topic::LyricsBars => {
                old.ui.lyrics_bars != new.ui.lyrics_bars || old.ui.lyrics_bar_count != new.ui.lyrics_bar_count
            }
            Topic::UiScale => old.ui.ui_scale != new.ui.ui_scale,
            Topic::LyricsVisual => old.ui.lyrics_visual != new.ui.lyrics_visual,
            Topic::LyricsSync => old.ui.lyrics_sync != new.ui.lyrics_sync,
            Topic::Instrumental => old.ui.instrumental != new.ui.instrumental,
            Topic::Waveform => old.ui.waveform != new.ui.waveform,
            Topic::Spectrum => old.ui.spectrum != new.ui.spectrum,
            Topic::FormatInfo => old.ui.format_info != new.ui.format_info,
            Topic::Zoom => old.ui.zoom != new.ui.zoom,
            Topic::FilterOrder => old.ui.filter_order != new.ui.filter_order,
            Topic::Power => old.ui.power != new.ui.power,
            Topic::Fps => old.ui.fps != new.ui.fps,
            Topic::Network => old.ui.network != new.ui.network,
            Topic::MusicbrainzWarnings => old.ui.musicbrainz_warnings != new.ui.musicbrainz_warnings,
            Topic::ArtistPictures => old.ui.artist_pictures != new.ui.artist_pictures,
            Topic::LyricsOffset => old.lyrics_offset != new.lyrics_offset,
            Topic::OutputDelay => old.output != new.output,
            Topic::RandomAlbum => {
                new.last_queued.is_some()
                    && old.last_queued.as_ref().map(|(id, _)| id) != new.last_queued.as_ref().map(|(id, _)| id)
            }
            Topic::QueueClear => old.queue_tracks != new.queue_tracks && new.queue_tracks == 0,
            Topic::Rescan => false,
        }
    }

    /// What the toast says of this topic in `state`, or nothing to say.
    pub(crate) fn message(self, state: &Watched) -> Option<ToastText> {
        let on_off = |on: bool| if on { tr("card-on") } else { tr("card-off") };
        Some(match self {
            Topic::Shuffle => value(tr("card-shuffle"), shuffle_label(state.shuffle)),
            Topic::Repeat => value(tr("card-repeat"), repeat_label(state.repeat)),
            // Said with the level, so the silence that follows is not taken for a fault.
            Topic::Volume if state.paused_at_zero_volume && state.volume == 0 => {
                value(tr("card-volume"), tr("card-paused"))
            }
            Topic::Volume => {
                value(tr("card-volume"), honeyamp_i18n::format("card-percent", &[("value", state.volume.into())]))
            }
            Topic::Mute if state.muted => value(tr("card-muted"), ""),
            Topic::Mute => {
                value(tr("card-volume"), honeyamp_i18n::format("card-percent", &[("value", state.volume.into())]))
            }
            Topic::LyricsBars if state.ui.lyrics_bars => value(tr("card-bars"), state.ui.lyrics_bar_count.to_string()),
            Topic::LyricsBars => value(tr("card-bars"), on_off(false)),
            Topic::UiScale => {
                value(tr("card-scale"), honeyamp_i18n::format("card-percent", &[("value", state.ui.ui_scale.into())]))
            }
            Topic::LyricsVisual => value(tr("card-visual"), lyrics_visual_label(state.ui.lyrics_visual)),
            Topic::LyricsSync => value(tr("app-lyrics"), lyrics_sync_label(state.ui.lyrics_sync)),
            Topic::Instrumental => value(tr("app-instrumental"), state.ui.instrumental.name()),
            Topic::Waveform => value(tr("card-waveform"), on_off(state.ui.waveform)),
            Topic::Spectrum => value(tr("card-spectrum"), on_off(state.ui.spectrum)),
            Topic::FormatInfo => value(tr("card-format"), on_off(state.ui.format_info)),
            Topic::Zoom => {
                value(tr("card-zoom"), honeyamp_i18n::format("card-percent", &[("value", state.ui.zoom.into())]))
            }
            Topic::FilterOrder => value(tr("card-filter-order"), filter_order_label(state.ui.filter_order)),
            Topic::Power => value(tr("card-power"), power_label(state.ui.power)),
            Topic::Fps => value(tr("card-fps"), crate::platform::power::rates_text(state.ui.fps)),
            Topic::Network => value(tr("settings-enabled"), on_off(state.ui.network)),
            Topic::MusicbrainzWarnings => value(
                tr("card-warnings"),
                if state.ui.musicbrainz_warnings { tr("card-shown") } else { tr("card-hidden") },
            ),
            Topic::ArtistPictures => value(tr("card-artists"), on_off(state.ui.artist_pictures)),
            Topic::LyricsOffset => match state.lyrics_offset {
                Some(offset) => value(tr("card-offset"), seconds(offset)),
                None => value(tr("card-no-lyrics"), ""),
            },
            Topic::OutputDelay => value(tr("card-delay"), output_delay(&state.output, true)),
            Topic::RandomAlbum => value(tr("card-queued"), state.last_queued.as_ref()?.1.clone()),
            Topic::QueueClear if state.queue_tracks == 0 => value(tr("card-queue"), tr("card-cleared")),
            Topic::QueueClear => return None,
            Topic::Rescan => value(tr("card-rescan"), ""),
        })
    }
}

/// A toast of a setting and its value.
fn value(label: &str, value: impl Into<String>) -> ToastText {
    ToastText::Value { label: label.to_string().into(), value: value.into().into() }
}

/// The output delay and where it comes from: `182 + 40 ms`, the system's report and
/// the correction kept for the device, with the device's name when `device` is asked
/// for (`182 + 40 ms (AirPods Pro)`). A fixed delay of the config says so, and that a
/// correction kept for the device does nothing meanwhile.
pub(crate) fn output_delay(info: &OutputDelayInfo, device: bool) -> String {
    let correction = info.correction_ms;
    let signed = |ms: i32| if ms < 0 { format!("− {}", ms.unsigned_abs()) } else { format!("+ {ms}") };
    let mut text = match info.setting {
        OutputDelaySetting::Fixed(ms) if correction != 0 => honeyamp_i18n::format(
            "card-fixed-wait",
            &[("ms", ms.into()), ("delta", signed(correction).replace(' ', "").into())],
        ),
        OutputDelaySetting::Fixed(ms) => honeyamp_i18n::format("card-fixed", &[("ms", ms.into())]),
        OutputDelaySetting::Auto => match info.reported {
            Some(reported) if correction != 0 => honeyamp_i18n::format(
                "card-ms",
                &[("ms", format!("{} {}", reported.as_millis(), signed(correction)).into())],
            ),
            Some(reported) => honeyamp_i18n::format("card-ms", &[("ms", reported.as_millis().to_string().into())]),
            None if correction != 0 => {
                honeyamp_i18n::format("card-unreported", &[("delta", signed(correction).into())])
            }
            None => tr("card-unknown").to_string(),
        },
    };
    if device && let Some(name) = &info.device {
        text.push_str(&format!(" ({name})"));
    }
    text
}

/// A lyric offset as the toast says it: `+0.3 s`, `−1.25 s`, `0 s`.
pub(crate) fn seconds(milliseconds: i64) -> String {
    if milliseconds == 0 {
        return honeyamp_i18n::format("card-seconds", &[("time", "0".into())]);
    }
    let sign = if milliseconds > 0 { '+' } else { '−' };
    let magnitude = milliseconds.unsigned_abs();
    let fraction = format!("{:03}", magnitude % 1000);
    let fraction = fraction.trim_end_matches('0');
    let time = if fraction.is_empty() {
        format!("{sign}{}", magnitude / 1000)
    } else {
        format!("{sign}{}{decimal}{fraction}", magnitude / 1000, decimal = tr("card-decimal"))
    };
    honeyamp_i18n::format("card-seconds", &[("time", time.into())])
}

/// What was queued, by `name` (`Album — Artist`), after the current track or at the
/// end; without a name the toast only says that something was.
pub(crate) fn queued(placement: Placement, name: Option<String>) -> ToastText {
    let label = match placement {
        Placement::Next => tr("card-next"),
        Placement::End => tr("card-queued"),
    };
    match name {
        Some(name) => value(label, name),
        None => value(if placement == Placement::Next { tr("card-next") } else { tr("card-added") }, ""),
    }
}

/// What a rescan the user asked for found: the albums added, changed and removed.
pub(crate) fn scanned(added: usize, changed: usize, removed: usize) -> ToastText {
    let counts = [(added, "card-added-count"), (changed, "card-changed-count"), (removed, "card-removed-count")];
    let parts: Vec<String> = counts
        .iter()
        .filter(|(count, _)| *count > 0)
        .enumerate()
        .map(|(index, (count, what))| {
            let count = if index == 0 {
                honeyamp_i18n::format("card-album-count", &[("count", (*count).into())])
            } else {
                count.to_string()
            };
            honeyamp_i18n::format(what, &[("count", count.into())])
        })
        .collect();
    if parts.is_empty() {
        value(tr("card-scanned"), tr("card-unchanged"))
    } else {
        value(tr("card-scanned"), parts.join(" · "))
    }
}

/// The parts of the player's state the toasts speak of, as last published.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Watched {
    pub device: Option<crate::api::external::DeviceCommands>,
    pub history_sync: honeyamp_core::player::HistorySync,
    pub shuffle: Shuffle,
    pub repeat: Repeat,
    /// The volume in percent.
    pub volume: u8,
    pub muted: bool,
    /// The volume reaching 0 paused the track (`playback.pause_at_zero_volume`).
    pub paused_at_zero_volume: bool,
    pub ui: UiSettings,
    /// The user's lyric offset of the playing track in milliseconds; `None` while it
    /// has no synced lyrics.
    pub lyrics_offset: Option<i64>,
    /// Whether this track is pinned to its local lyrics, if available.
    pub lyrics_local: Option<bool>,
    /// How many tracks the queue holds.
    pub queue_tracks: usize,
    /// The last album of the queue: the id of its block, and its name (`Album —
    /// Artist`).
    pub last_queued: Option<(u64, String)>,
    /// The output delay in use and where it comes from.
    pub output: OutputDelayInfo,
    /// How far the cache build is, while one runs.
    pub cache_build: Option<honeyamp_core::task::TaskProgress>,
}

/// A key that waits for its toast.
#[derive(Clone, Copy, Debug)]
struct Armed {
    device: bool,
    topic: Topic,
    at: Instant,
    /// Whether a toast has answered it yet.
    told: bool,
}

/// The keys waiting for their toasts and the state they compare.
#[derive(Debug, Default)]
pub(crate) struct Feedback {
    state: Option<Watched>,
    armed: Vec<Armed>,
}

impl Feedback {
    pub(super) fn watched(&self) -> Option<&Watched> {
        self.state.as_ref()
    }

    pub(super) fn lyrics_local(&self) -> Option<bool> {
        self.state.as_ref()?.lyrics_local
    }

    /// A key asked for `topic` at `now`. Returns the toast of a topic that shows at
    /// once; the others wait for the player's answer.
    pub(crate) fn arm(&mut self, topic: Topic, now: Instant) -> Option<ToastText> {
        if topic.at_once() {
            return topic.message(&self.state.clone().unwrap_or_default());
        }
        self.armed.retain(|armed| armed.topic != topic);
        self.armed.push(Armed { topic, at: now, told: false, device: false });
        None
    }

    // A remote device often takes longer than ANSWER_WAIT. Its previous
    // volume or playback mode does not acknowledge the command.
    pub(super) fn arm_device(&mut self, topic: Topic, now: Instant) {
        self.armed.retain(|armed| armed.topic != topic);
        self.armed.push(Armed { topic, at: now, told: true, device: true });
    }

    /// A failed command can still change the live state, for example when
    /// switching offline succeeds but saving the setting fails. Its update
    /// and the fallback timer must not replace the error with a status.
    pub(super) fn dismiss_pending(&mut self) {
        self.armed.clear();
    }

    /// The player published `state` at `now`. Returns the toast of the latest key
    /// whose part of the state it changed.
    pub(crate) fn observe(&mut self, state: Watched, now: Instant) -> Option<ToastText> {
        self.forget_old(now);
        let old = self.state.replace(state.clone())?;
        if state.device != old.device {
            // A missing value (or the local player coming back) is not
            // confirmation of a request sent to the device.
            self.armed.retain(|armed| {
                let Some(device) = state.device else { return !armed.device };
                match armed.topic {
                    Topic::Volume | Topic::Mute => armed.device && device.volume,
                    Topic::Shuffle => armed.device && device.shuffle,
                    Topic::Repeat => armed.device && device.repeat,
                    _ => true,
                }
            });
        }
        let index = self.armed.iter().rposition(|armed| armed.topic.changed(&old, &state))?;
        let armed = self.armed[index];
        if armed.device {
            self.armed.remove(index);
        } else {
            self.armed[index].told = true;
        }
        armed.topic.message(&state)
    }

    /// Time passed: a key that got no answer within the wait gets the toast of the
    /// state as it is (the latest such key, if there are several).
    pub(crate) fn tick(&mut self, now: Instant) -> Option<ToastText> {
        let state = self.state.clone().unwrap_or_default();
        let mut toast = None;
        for armed in self.armed.iter_mut().filter(|armed| !armed.told && now >= armed.at + ANSWER_WAIT) {
            armed.told = true;
            toast = armed.topic.message(&state).or(toast);
        }
        self.forget_old(now);
        toast
    }

    /// When [`Feedback::tick`] has something to do next, if ever.
    pub(crate) fn next_tick(&self) -> Option<Instant> {
        self.armed.iter().filter(|armed| !armed.told).map(|armed| armed.at + ANSWER_WAIT).min()
    }

    fn forget_old(&mut self, now: Instant) {
        self.armed.retain(|armed| now < armed.at + if armed.device { Duration::from_secs(6) } else { ARMED_FOR });
    }
}

/// A note or an error as a toast says it: a sentence, with a capital first letter.
/// The player and the dispatcher word their messages in lower case, as command-line
/// replies are; the toast is where they are read as sentences.
pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => first.to_uppercase().chain(chars).collect(),
        _ => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn notes_read_as_sentences() {
        assert_eq!(super::sentence("there is no view named \"x\""), "There is no view named \"x\"");
        assert_eq!(super::sentence("нет такого вида"), "Нет такого вида");
        assert_eq!(super::sentence("Already a sentence"), "Already a sentence");
        assert_eq!(super::sentence("`foo` is not a command"), "`foo` is not a command");
        assert_eq!(super::sentence(""), "");
    }

    use super::*;
    use honeyamp_core::command::{Change, LyricsVisual, Zoom};

    fn text(toast: Option<ToastText>) -> Option<String> {
        toast.map(|toast| match toast {
            ToastText::Value { label, value } if value.is_empty() => label.to_string(),
            ToastText::Value { label, value } => format!("{label} {value}"),
            ToastText::Note(text) | ToastText::Error(text) => text.to_string(),
        })
    }

    fn state() -> Watched {
        Watched { volume: 40, ..Watched::default() }
    }

    fn ms(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    #[test]
    fn the_toast_says_the_state_that_answers_the_key() {
        let start = Instant::now();
        let mut feedback = Feedback::default();
        feedback.observe(state(), start);
        assert_eq!(feedback.arm(Topic::Shuffle, start), None, "waits for the player");
        let answered = Watched { shuffle: Shuffle::Tracks, ..state() };
        assert_eq!(text(feedback.observe(answered, start + ms(5))).as_deref(), Some("Shuffle tracks"));
        // Answered: the wait ends without a second toast.
        assert_eq!(feedback.tick(start + ms(300)), None);
        assert_eq!(feedback.next_tick(), None);
    }

    #[test]
    fn device_waits_for_the_actual_volume_and_answers_once() {
        let start = Instant::now();
        let mut feedback = Feedback::default();
        feedback.observe(Watched { volume: 100, ..state() }, start);
        feedback.arm_device(Topic::Volume, start);
        assert_eq!(feedback.next_tick(), None);
        assert_eq!(feedback.tick(start + ANSWER_WAIT), None);
        let reply = feedback.observe(Watched { volume: 12, ..state() }, start + ms(1500));
        assert_eq!(text(reply).as_deref(), Some("Volume 12%"));
        assert_eq!(feedback.observe(Watched { volume: 20, ..state() }, start + ms(2000)), None);
    }

    #[test]
    fn losing_the_volume_control_does_not_confirm_a_pending_change() {
        let start = Instant::now();
        for next in [None, Some(crate::api::external::DeviceCommands::default())] {
            let mut feedback = Feedback::default();
            let device = Some(crate::api::external::DeviceCommands { volume: true, ..Default::default() });
            feedback.observe(Watched { device, volume: 39, ..state() }, start);
            feedback.arm_device(Topic::Volume, start);
            assert_eq!(feedback.observe(Watched { device: next, volume: 0, ..state() }, start + ms(90)), None);
            assert_eq!(feedback.observe(Watched { device, volume: 77, ..state() }, start + ms(210)), None);
        }
    }

    #[test]
    fn a_key_that_changes_nothing_still_shows_the_state() {
        let start = Instant::now();
        let mut feedback = Feedback::default();
        let top = Watched { volume: 100, ..state() };
        feedback.observe(top.clone(), start);
        feedback.arm(Topic::Volume, start);
        assert_eq!(feedback.next_tick(), Some(start + ANSWER_WAIT));
        assert_eq!(feedback.tick(start + ms(100)), None, "still waiting");
        assert_eq!(text(feedback.tick(start + ANSWER_WAIT)).as_deref(), Some("Volume 100%"));
        assert_eq!(feedback.tick(start + ms(600)), None, "once");
    }

    #[test]
    fn a_late_answer_corrects_the_toast() {
        let start = Instant::now();
        let mut feedback = Feedback::default();
        feedback.observe(state(), start);
        feedback.arm(Topic::LyricsVisual, start);
        assert_eq!(text(feedback.tick(start + ANSWER_WAIT)).as_deref(), Some("Lyrics visual aurora"));
        let late = Watched { ui: UiSettings { lyrics_visual: LyricsVisual::Off, ..UiSettings::default() }, ..state() };
        assert_eq!(text(feedback.observe(late, start + ms(400))).as_deref(), Some("Lyrics visual off"));
    }

    #[test]
    fn changes_nobody_asked_for_show_nothing() {
        let start = Instant::now();
        let mut feedback = Feedback::default();
        feedback.observe(state(), start);
        // The tray changed the volume.
        assert_eq!(feedback.observe(Watched { volume: 70, ..state() }, start + ms(10)), None);
        // A key asked for shuffle; the volume changing meanwhile is not its answer.
        feedback.arm(Topic::Shuffle, start + ms(20));
        assert_eq!(feedback.observe(Watched { volume: 75, ..state() }, start + ms(30)), None);
        // Long after a key, its part changing is not its doing.
        feedback.arm(Topic::LyricsOffset, start + ms(40));
        let other_track = Watched { lyrics_offset: Some(300), ..state() };
        assert_eq!(feedback.observe(other_track, start + ms(40) + ARMED_FOR), None);
    }

    #[test]
    fn a_save_error_survives_the_state_change_and_timer_until_another_key() {
        let start = Instant::now();
        let mut feedback = Feedback::default();
        let mut online = state();
        online.ui.network = true;
        feedback.observe(online.clone(), start);
        feedback.arm(Topic::Volume, start);
        feedback.arm(Topic::Network, start);
        feedback.dismiss_pending();
        let mut offline = online.clone();
        offline.ui.network = false;
        assert_eq!(feedback.observe(offline, start + ms(5)), None);
        assert_eq!(feedback.next_tick(), None);
        assert_eq!(feedback.tick(start + ms(300)), None);
        feedback.arm(Topic::Network, start + ms(305));
        assert_eq!(text(feedback.observe(online, start + ms(310))).as_deref(), Some("Network access on"));
    }

    #[test]
    fn steps_in_a_row_show_the_last_level() {
        let start = Instant::now();
        let mut feedback = Feedback::default();
        feedback.observe(state(), start);
        // `3+`: three steps, each answered.
        for (step, volume) in [(0, 45), (1, 50), (2, 55)] {
            feedback.arm(Topic::Volume, start + ms(step));
            let shown = text(feedback.observe(Watched { volume, ..state() }, start + ms(step + 2)));
            assert_eq!(shown, Some(format!("Volume {volume}%")));
        }
    }

    #[test]
    fn a_pause_at_zero_volume_is_said_with_the_level() {
        let start = Instant::now();
        let mut feedback = Feedback::default();
        feedback.observe(Watched { volume: 5, ..state() }, start);
        feedback.arm(Topic::Volume, start);
        let paused = Watched { volume: 0, paused_at_zero_volume: true, ..state() };
        assert_eq!(text(feedback.observe(paused, start + ms(5))).as_deref(), Some("Volume 0% · paused"));
        // Played on at 0 (the setting is off, or play was pressed): nothing was paused.
        feedback.observe(Watched { volume: 0, ..state() }, start + ms(10));
        feedback.arm(Topic::Volume, start + ms(20));
        assert_eq!(text(feedback.tick(start + ms(20) + ANSWER_WAIT)).as_deref(), Some("Volume 0%"));
    }

    #[test]
    fn a_rescan_shows_at_once() {
        let mut feedback = Feedback::default();
        assert_eq!(text(feedback.arm(Topic::Rescan, Instant::now())).as_deref(), Some("Rescanning the library"));
        assert_eq!(feedback.next_tick(), None);
    }

    #[test]
    fn the_first_state_is_only_kept() {
        let start = Instant::now();
        let mut feedback = Feedback::default();
        feedback.arm(Topic::Zoom, start);
        assert_eq!(feedback.observe(state(), start + ms(1)), None, "nothing to compare with");
        assert_eq!(text(feedback.tick(start + ANSWER_WAIT)).as_deref(), Some("Grid zoom 100%"));
    }

    #[test]
    fn commands_whose_effect_shows_get_no_toast() {
        for command in [
            Command::Next,
            Command::PlayPause,
            Command::Seek(Change::By(10_000)),
            Command::NextView,
            Command::TogglePanel(honeyamp_core::command::Panel::Left),
            Command::ToggleLyricsFullscreen,
            Command::GotoPlaying,
            Command::GotoPlayingTrack,
        ] {
            assert_eq!(Topic::of(&command), None, "{command}");
        }
        assert_eq!(Topic::of(&Command::Shuffle(None)), Some(Topic::Shuffle));
        assert_eq!(Topic::of(&Command::Volume(Change::By(-5))), Some(Topic::Volume));
        assert_eq!(Topic::of(&Command::Zoom(Zoom::Reset)), Some(Topic::Zoom));
        assert_eq!(Topic::of(&Command::LyricsVisual(None)), Some(Topic::LyricsVisual));
    }

    #[test]
    fn every_toast_says_its_value() {
        let state = Watched {
            device: None,
            history_sync: Default::default(),
            shuffle: Shuffle::Albums,
            repeat: Repeat::Block,
            volume: 35,
            muted: true,
            paused_at_zero_volume: false,
            ui: UiSettings {
                waveform: false,
                format_info: true,
                zoom: 120,
                filter_order: FilterOrder::View,
                ..UiSettings::default()
            },
            lyrics_offset: Some(-1250),
            lyrics_local: Some(false),
            queue_tracks: 0,
            last_queued: Some((7, "Loveless — My Bloody Valentine".into())),
            output: OutputDelayInfo {
                device: Some("AirPods Pro".into()),
                reported: Some(Duration::from_millis(182)),
                correction_ms: 40,
                ..OutputDelayInfo::default()
            },
            cache_build: None,
        };
        let says = |topic: Topic| text(topic.message(&state));
        assert_eq!(says(Topic::OutputDelay).as_deref(), Some("Output delay 182 + 40 ms (AirPods Pro)"));
        assert_eq!(says(Topic::Shuffle).as_deref(), Some("Shuffle albums"));
        assert_eq!(says(Topic::Volume).as_deref(), Some("Volume 35%"));
        assert_eq!(says(Topic::Mute).as_deref(), Some("Muted"));
        assert_eq!(
            text(Topic::Mute.message(&Watched { muted: false, ..state.clone() })).as_deref(),
            Some("Volume 35%")
        );
        assert_eq!(says(Topic::LyricsVisual).as_deref(), Some("Lyrics visual aurora"));
        assert_eq!(says(Topic::Waveform).as_deref(), Some("Waveform off"));
        assert_eq!(says(Topic::Spectrum).as_deref(), Some("Spectrum on"));
        assert_eq!(says(Topic::FormatInfo).as_deref(), Some("Format info on"));
        assert_eq!(says(Topic::Zoom).as_deref(), Some("Grid zoom 120%"));
        assert_eq!(says(Topic::FilterOrder).as_deref(), Some("Search result order as in the view"));
        assert_eq!(says(Topic::Power).as_deref(), Some("Power auto"));
        assert_eq!(
            says(Topic::Fps).as_deref(),
            Some("Frame rates spectrum 60 · visual default · marquee default · markers 30 · gap 15")
        );
        let mut set = state.clone();
        set.ui.fps.set(honeyamp_core::command::Animation::Spectrum, honeyamp_core::command::FrameRate::Vsync);
        set.ui.fps.set(honeyamp_core::command::Animation::Visual, honeyamp_core::command::FrameRate::Fps(60));
        set.ui.fps.set(honeyamp_core::command::Animation::Marquee, honeyamp_core::command::FrameRate::VsyncDivided(2));
        set.ui.fps.set(honeyamp_core::command::Animation::Gap, honeyamp_core::command::FrameRate::Fps(5));
        assert_eq!(
            text(Topic::Fps.message(&set)).as_deref(),
            Some("Frame rates spectrum vsync · visual 60 · marquee vsync/2 · markers 30 · gap 5")
        );
        assert_eq!(says(Topic::Network).as_deref(), Some("Network access on"));
        set.ui.network = false;
        assert_eq!(text(Topic::Network.message(&set)).as_deref(), Some("Network access off"));
        assert_eq!(says(Topic::MusicbrainzWarnings).as_deref(), Some("MusicBrainz ID notes hidden"));
        set.ui.musicbrainz_warnings = true;
        assert_eq!(text(Topic::MusicbrainzWarnings.message(&set)).as_deref(), Some("MusicBrainz ID notes shown"));
        assert_eq!(says(Topic::ArtistPictures).as_deref(), Some("Artist pictures on"));
        assert_eq!(says(Topic::LyricsOffset).as_deref(), Some("Lyrics offset −1.25 s"));
        assert_eq!(says(Topic::RandomAlbum).as_deref(), Some("Queued Loveless — My Bloody Valentine"));
        assert_eq!(says(Topic::QueueClear).as_deref(), Some("Queue cleared"));
        let no_lyrics = Watched { lyrics_offset: None, ..state.clone() };
        assert_eq!(text(Topic::LyricsOffset.message(&no_lyrics)).as_deref(), Some("No lyrics to shift"));
    }

    #[test]
    fn the_output_delay_says_where_it_comes_from() {
        let auto = |reported: Option<u64>, correction_ms| OutputDelayInfo {
            device: None,
            reported: reported.map(Duration::from_millis),
            correction_ms,
            setting: OutputDelaySetting::Auto,
            delay: Duration::ZERO,
        };
        assert_eq!(output_delay(&auto(Some(182), 0), true), "182 ms");
        assert_eq!(output_delay(&auto(Some(182), -20), true), "182 − 20 ms");
        assert_eq!(output_delay(&auto(None, 0), true), "not reported yet");
        assert_eq!(output_delay(&auto(None, 40), true), "not reported yet + 40 ms");
        let fixed = OutputDelayInfo { setting: OutputDelaySetting::Fixed(250), ..auto(Some(182), 40) };
        assert_eq!(output_delay(&fixed, false), "250 ms, fixed in the config; the +40 ms correction waits");
        let device = OutputDelayInfo { device: Some("Speakers".into()), ..auto(Some(12), 0) };
        assert_eq!(output_delay(&device, true), "12 ms (Speakers)");
        assert_eq!(output_delay(&device, false), "12 ms");
    }

    #[test]
    fn offsets_read_as_seconds() {
        assert_eq!(seconds(0), "0 s");
        assert_eq!(seconds(300), "+0.3 s");
        assert_eq!(seconds(-100), "−0.1 s");
        assert_eq!(seconds(2000), "+2 s");
        assert_eq!(seconds(-1250), "−1.25 s");
    }

    #[test]
    fn queueing_and_scanning_say_what_happened() {
        assert_eq!(
            text(Some(queued(Placement::Next, Some("Ok Computer — Radiohead".into())))).as_deref(),
            Some("Plays next Ok Computer — Radiohead")
        );
        assert_eq!(text(Some(queued(Placement::End, Some("Airbag".into())))).as_deref(), Some("Queued Airbag"));
        assert_eq!(text(Some(queued(Placement::End, None))).as_deref(), Some("Added to the queue"));
        assert_eq!(text(Some(scanned(0, 0, 0))).as_deref(), Some("Library scanned no changes"));
        assert_eq!(text(Some(scanned(1, 0, 0))).as_deref(), Some("Library scanned 1 album added"));
        assert_eq!(text(Some(scanned(2, 1, 0))).as_deref(), Some("Library scanned 2 albums added · 1 changed"));
        assert_eq!(text(Some(scanned(0, 0, 3))).as_deref(), Some("Library scanned 3 albums removed"));
    }
}
