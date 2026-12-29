//! The system media transport controls of Windows: the media overlay that shows with
//! the volume and in the quick settings, with the track, its cover, play/pause,
//! previous, next and a seek bar.
//!
//! The controls belong to a window: a hidden one of their own, so that they stay
//! while the main window is closed and the player runs from the tray. What they are
//! asked for arrives on a thread of the system's and goes to the handler from there.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs, SystemMediaTransportControls,
    SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::StorageFile;
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, Ref, Result, factory};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::platform::remote::{RemoteCommand, Snapshot, Status};

/// How often the seek bar is told the position while playing: the system does not
/// move it on by itself.
const TIMELINE_EVERY: Duration = Duration::from_secs(5);

/// The controls, while the app runs.
pub(crate) struct Smtc {
    controls: SystemMediaTransportControls,
    /// The cover shown, so that the same one is not loaded again.
    artwork: RefCell<Option<PathBuf>>,
    /// The length of the current track, for the seek bar.
    duration: Cell<Option<Duration>>,
    /// When the seek bar was last told the position.
    timeline_at: Cell<Option<Instant>>,
    /// The window the controls belong to; dropped after them.
    _window: HiddenWindow,
}

impl Smtc {
    /// Takes the controls; what the user asks of them goes to `handler`, called on a
    /// thread of the system's.
    pub(crate) fn start(handler: impl Fn(RemoteCommand) + Send + Sync + 'static) -> Result<Self> {
        let window = HiddenWindow::create()?;
        let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: a window of this thread, which lives as long as the controls.
        let controls: SystemMediaTransportControls =
            unsafe { interop.GetForWindow(windows::Win32::Foundation::HWND(window.0))? };
        controls.SetIsEnabled(true)?;
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsStopEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.SetIsPreviousEnabled(true)?;
        controls.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;

        let handler = Arc::new(handler);
        let buttons = handler.clone();
        controls.ButtonPressed(&TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(
            move |_, args: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                let command = match args.ok()?.Button()? {
                    SystemMediaTransportControlsButton::Play => RemoteCommand::Play,
                    SystemMediaTransportControlsButton::Pause => RemoteCommand::Pause,
                    SystemMediaTransportControlsButton::Stop => RemoteCommand::Stop,
                    SystemMediaTransportControlsButton::Next => RemoteCommand::Next,
                    SystemMediaTransportControlsButton::Previous => RemoteCommand::Previous,
                    _ => return Ok(()),
                };
                buttons(command);
                Ok(())
            },
        ))?;
        controls.PlaybackPositionChangeRequested(&TypedEventHandler::<
            SystemMediaTransportControls,
            PlaybackPositionChangeRequestedEventArgs,
        >::new(
            move |_, args: Ref<PlaybackPositionChangeRequestedEventArgs>| {
                let position = args.ok()?.RequestedPlaybackPosition()?;
                handler(RemoteCommand::SeekTo(from_time_span(position)));
                Ok(())
            },
        ))?;

        Ok(Self {
            controls,
            artwork: RefCell::new(None),
            duration: Cell::new(None),
            timeline_at: Cell::new(None),
            _window: window,
        })
    }

    /// Shows what plays.
    pub(crate) fn update(&self, snapshot: &Snapshot) {
        if let Err(error) = self.show(snapshot) {
            crate::log::warn(format_args!("the media overlay of Windows was not updated: {error}"));
        }
    }

    /// The player is at `position`: the seek bar is told now and then.
    pub(crate) fn set_position(&self, position: Duration) {
        if self.timeline_at.get().is_none_or(|at| at.elapsed() >= TIMELINE_EVERY) {
            let _ = self.timeline(position);
        }
    }

    fn show(&self, snapshot: &Snapshot) -> Result<()> {
        self.controls.SetPlaybackStatus(match (snapshot.status, &snapshot.track) {
            (_, None) => MediaPlaybackStatus::Closed,
            (Status::Playing, _) => MediaPlaybackStatus::Playing,
            (Status::Paused, _) => MediaPlaybackStatus::Paused,
            (Status::Stopped, _) => MediaPlaybackStatus::Stopped,
        })?;
        let updater = self.controls.DisplayUpdater()?;
        let new_artwork = *self.artwork.borrow() != snapshot.artwork;
        if new_artwork || snapshot.track.is_none() {
            // The only way to take a cover away: everything goes and is set again.
            updater.ClearAll()?;
            *self.artwork.borrow_mut() = None;
        }
        self.duration.set(snapshot.track.as_ref().filter(|track| !track.sequential).and_then(|track| track.duration));
        if let Some(track) = &snapshot.track {
            updater.SetType(MediaPlaybackType::Music)?;
            let music = updater.MusicProperties()?;
            music.SetTitle(&HSTRING::from(track.title.as_str()))?;
            music.SetArtist(&HSTRING::from(track.artist.as_str()))?;
            music.SetAlbumTitle(&HSTRING::from(track.album.as_str()))?;
            music.SetAlbumArtist(&HSTRING::from(track.album_artist.as_str()))?;
            music.SetTrackNumber(track.number.map_or(0, u32::from))?;
            if new_artwork && let Some(path) = &snapshot.artwork {
                // A small image file of the app's cache, on a local disk.
                let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
                updater.SetThumbnail(&RandomAccessStreamReference::CreateFromFile(&file)?)?;
                *self.artwork.borrow_mut() = Some(path.clone());
            }
        }
        updater.Update()?;
        self.timeline(snapshot.position)?;
        self.controls.SetPlaybackRate(snapshot.tempo())
    }

    /// Tells the seek bar the length of the track and the position.
    fn timeline(&self, position: Duration) -> Result<()> {
        let end = self.duration.get().unwrap_or_default();
        let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
        timeline.SetStartTime(time_span(Duration::ZERO))?;
        timeline.SetMinSeekTime(time_span(Duration::ZERO))?;
        timeline.SetEndTime(time_span(end))?;
        timeline.SetMaxSeekTime(time_span(end))?;
        timeline.SetPosition(time_span(position.min(end)))?;
        self.controls.UpdateTimelineProperties(&timeline)?;
        self.timeline_at.set(Some(Instant::now()));
        Ok(())
    }
}

/// A duration as Windows counts time: in ticks of 100 ns.
fn time_span(duration: Duration) -> TimeSpan {
    TimeSpan { Duration: i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX) }
}

/// A time of Windows as a duration; a negative one is zero.
fn from_time_span(span: TimeSpan) -> Duration {
    Duration::from_nanos(u64::try_from(span.Duration).unwrap_or(0).saturating_mul(100))
}

/// A window that is never shown, for the controls to belong to.
struct HiddenWindow(HWND);

impl HiddenWindow {
    fn create() -> Result<Self> {
        let class: Vec<u16> = "honeyamp media controls\0".encode_utf16().collect();
        // SAFETY: plain Win32 calls; the class name outlives them, and a class that is
        // already registered (a second start in this process) is used as it is.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class_info = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(DefWindowProcW),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&class_info);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            Ok(Self(hwnd))
        }
    }
}

impl Drop for HiddenWindow {
    fn drop(&mut self) {
        // SAFETY: the window was created on this thread and is destroyed once.
        unsafe { DestroyWindow(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_go_to_windows_and_back() {
        let duration = Duration::from_millis(215_500);
        assert_eq!(time_span(duration).Duration, 2_155_000_000);
        assert_eq!(from_time_span(time_span(duration)), duration);
        assert_eq!(from_time_span(TimeSpan { Duration: -5 }), Duration::ZERO);
    }
}
