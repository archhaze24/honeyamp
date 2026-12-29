//! MPRIS: the player on the session bus, for the media keys, the desktop's media
//! widgets and tools such as `playerctl`.
//!
//! The player takes the bus name `org.mpris.MediaPlayer2.honeyamp` (with the full
//! app ID instead of the short name inside Flatpak) and offers the
//! root and the player interfaces: play, pause, stop, next, previous, seek and set
//! position, with the track's metadata (`xesam:` fields, the length and the cover as
//! a `file://` URL) and the playback status. The service runs on the main thread's
//! executor; the bus connection does its I/O on a thread of its own.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gpui::App;
use mpris_server::{Metadata, PlaybackStatus, Player, Time, TrackId};

use crate::app::APP_ID;
use crate::log;
use crate::platform::remote::{RemoteCommand, Snapshot, Status, Track};

/// Flatpak's session bus proxy allows MPRIS ownership under the application ID.
/// Keep the native name stable for existing media controllers and scripts.
fn bus_name_suffix(flatpak_id: Option<&str>) -> &'static str {
    if flatpak_id == Some(APP_ID) { APP_ID } else { "honeyamp" }
}

/// The object path under which tracks are named; the queue entry follows.
const TRACK_PATH: &str = "/io/github/archhaze24/honeyamp/track";

/// The player on the bus. Clones share it.
#[derive(Clone)]
pub(crate) struct Mpris {
    shared: Rc<RefCell<Shared>>,
}

struct Shared {
    /// The service, once it is on the bus.
    player: Option<Rc<Player>>,
    /// What to show; kept while the service is starting, and shown once it runs.
    latest: Snapshot,
}

impl Mpris {
    /// Puts the player on the session bus in the background; the commands of its
    /// clients go to `handler`. A desktop without a session bus has no MPRIS: that
    /// is logged, and the app runs without it.
    pub(crate) fn start(handler: Rc<dyn Fn(RemoteCommand)>, cx: &mut App) -> Mpris {
        let mpris = Mpris { shared: Rc::new(RefCell::new(Shared { player: None, latest: Snapshot::default() })) };
        let shared = mpris.shared.clone();
        cx.spawn(async move |cx| {
            let name = bus_name_suffix(std::env::var("FLATPAK_ID").ok().as_deref());
            let built = Player::builder(name)
                .identity("honeyamp")
                .desktop_entry(APP_ID)
                .can_quit(true)
                .can_raise(true)
                .can_play(true)
                .can_pause(true)
                .can_go_next(true)
                .can_go_previous(true)
                .can_seek(true)
                .can_control(true)
                .build()
                .await;
            let player = match built {
                Ok(player) => Rc::new(player),
                Err(error) => {
                    log::warn(format_args!("no media controls over MPRIS: {error}"));
                    return;
                }
            };
            connect(&player, handler);
            let serve = player.run();
            shared.borrow_mut().player = Some(player.clone());
            let latest = shared.borrow().latest.clone();
            cx.update(|cx| apply(player, latest, false, cx));
            // Serves the clients' calls until the app ends.
            serve.await;
        })
        .detach();
        mpris
    }

    /// Shows a new state. `seeked` says that the position jumped, which clients
    /// are told with the `Seeked` signal.
    pub(crate) fn update(&self, snapshot: &Snapshot, seeked: bool, cx: &mut App) {
        let player = {
            let mut shared = self.shared.borrow_mut();
            shared.latest = snapshot.clone();
            shared.player.clone()
        };
        if let Some(player) = player {
            apply(player, snapshot.clone(), seeked, cx);
        }
    }

    /// Notes the position that clients read; it moves too often for a signal, and
    /// clients that show it move it on by themselves while the status is `Playing`.
    pub(crate) fn set_position(&self, position: Duration) {
        let mut shared = self.shared.borrow_mut();
        shared.latest.position = position;
        if let Some(player) = &shared.player {
            player.set_position(time(position));
        }
    }
}

/// Hands the clients' calls to `handler`.
fn connect(player: &Player, handler: Rc<dyn Fn(RemoteCommand)>) {
    let on = |command: RemoteCommand| {
        let handler = handler.clone();
        move |_: &Player| handler(command)
    };
    player.connect_play(on(RemoteCommand::Play));
    player.connect_pause(on(RemoteCommand::Pause));
    player.connect_play_pause(on(RemoteCommand::PlayPause));
    player.connect_stop(on(RemoteCommand::Stop));
    player.connect_next(on(RemoteCommand::Next));
    player.connect_previous(on(RemoteCommand::Previous));
    player.connect_raise(on(RemoteCommand::Raise));
    player.connect_quit(on(RemoteCommand::Quit));
    let on_seek = handler.clone();
    player.connect_seek(move |_, offset| on_seek(RemoteCommand::SeekBy(offset.as_millis())));
    player.connect_set_position(move |player, track, position| {
        // A position for a track that is no longer current is ignored, as the
        // specification asks; so is one before the start.
        let current = player.metadata().trackid();
        if current.as_ref() == Some(track)
            && let Ok(micros) = u64::try_from(position.as_micros())
        {
            handler(RemoteCommand::SeekTo(Duration::from_micros(micros)));
        }
    });
}

/// Sends a state to the bus.
fn apply(player: Rc<Player>, snapshot: Snapshot, seeked: bool, cx: &mut App) {
    player.set_position(time(snapshot.position));
    cx.spawn(async move |_| {
        let status = match snapshot.status {
            Status::Playing => PlaybackStatus::Playing,
            Status::Paused => PlaybackStatus::Paused,
            Status::Stopped => PlaybackStatus::Stopped,
        };
        // Metadata first: a client that sees `Playing` reads the track at once.
        let sent = async {
            player.set_metadata(metadata(&snapshot)).await?;
            player.set_can_seek(snapshot.track.as_ref().is_some_and(|track| !track.sequential)).await?;
            // Keep Rate inside the advertised bounds even while switching devices.
            if let Some(tempo) = snapshot.local_tempo {
                player.set_minimum_rate(0.5).await?;
                player.set_maximum_rate(2.0).await?;
                player.set_rate(tempo).await?;
            } else {
                player.set_rate(1.0).await?;
                player.set_minimum_rate(1.0).await?;
                player.set_maximum_rate(1.0).await?;
            }
            player.set_playback_status(status).await?;
            if seeked {
                player.seeked(time(snapshot.position)).await?;
            }
            Ok::<_, mpris_server::zbus::Error>(())
        };
        if let Err(error) = sent.await {
            log::info(format_args!("MPRIS clients were not told of a change: {error}"));
        }
    })
    .detach();
}

/// The metadata of the current track, or none.
fn metadata(snapshot: &Snapshot) -> Metadata {
    let Some(track) = &snapshot.track else { return Metadata::new() };
    let mut metadata = Metadata::builder().trackid(track_id(track));
    if !track.title.is_empty() {
        metadata = metadata.title(track.title.clone());
    }
    if !track.artist.is_empty() {
        metadata = metadata.artist([track.artist.clone()]);
    }
    if !track.album.is_empty() {
        metadata = metadata.album(track.album.clone());
    }
    if !track.album_artist.is_empty() {
        metadata = metadata.album_artist([track.album_artist.clone()]);
    }
    if let Some(number) = track.number {
        metadata = metadata.track_number(i32::from(number));
    }
    if let Some(duration) = track.duration {
        metadata = metadata.length(time(duration));
    }
    if let Some(url) = snapshot.artwork.as_deref().and_then(file_url) {
        metadata = metadata.art_url(url);
    }
    metadata.build()
}

/// The object path that names a play of a track.
fn track_id(track: &Track) -> TrackId {
    // Digits after a fixed prefix always make a valid object path.
    TrackId::try_from(format!("{TRACK_PATH}/{}", track.id)).unwrap_or(TrackId::NO_TRACK)
}

/// A duration in the bus's microseconds, saturating.
fn time(duration: Duration) -> Time {
    Time::from_micros(i64::try_from(duration.as_micros()).unwrap_or(i64::MAX))
}

/// A `file://` URL for an absolute path, with the bytes outside the unreserved set
/// percent-encoded; `None` for a relative path.
fn file_url(path: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt as _;

    if !path.is_absolute() {
        return None;
    }
    let mut url = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_flatpak_uses_the_app_id_on_the_bus() {
        assert_eq!(bus_name_suffix(Some(APP_ID)), APP_ID);
        assert_eq!(bus_name_suffix(None), "honeyamp");
        assert_eq!(bus_name_suffix(Some("org.example.Other")), "honeyamp");
    }

    #[test]
    fn cover_paths_become_file_urls() {
        assert_eq!(
            file_url(Path::new("/home/me/.cache/x/ab-l600.jpg")).as_deref(),
            Some("file:///home/me/.cache/x/ab-l600.jpg")
        );
        assert_eq!(
            file_url(Path::new("/tmp/Ёж & co/a b.jpg")).as_deref(),
            Some("file:///tmp/%D0%81%D0%B6%20%26%20co/a%20b.jpg")
        );
        assert_eq!(file_url(Path::new("relative.jpg")), None);
    }

    #[test]
    fn metadata_names_the_track_and_leaves_out_what_is_unknown() {
        let snapshot = Snapshot {
            status: Status::Playing,
            track: Some(Track {
                sequential: false,
                buffered: false,
                id: 42,
                title: "Song".into(),
                artist: "Artist".into(),
                album: String::new(),
                album_artist: String::new(),
                number: Some(3),
                duration: Some(Duration::from_secs(200)),
            }),
            position: Duration::from_secs(5),
            local_tempo: Some(1.25),
            artwork: None,
        };
        let metadata = metadata(&snapshot);
        assert_eq!(
            metadata.trackid().map(|id| id.to_string()).as_deref(),
            Some("/io/github/archhaze24/honeyamp/track/42")
        );
        assert_eq!(metadata.title(), Some("Song"));
        assert_eq!(metadata.artist(), Some(vec!["Artist".to_string()]));
        assert_eq!(metadata.album(), None);
        assert_eq!(metadata.length(), Some(Time::from_secs(200)));
        assert_eq!(metadata.track_number(), Some(3));
        assert_eq!(super::metadata(&Snapshot::default()), Metadata::new());
    }
}
