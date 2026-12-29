//! The media keys and the Now Playing widget of macOS.
//!
//! The MediaPlayer framework routes the media keys, headphone buttons and the Now
//! Playing widget of Control Center to the app that last told it what plays. The
//! player tells it with [`NowPlaying::update`]: the track, its length and position,
//! whether it plays and the cover; the system moves the position on by itself while
//! the rate is 1. What the user asks for comes back as [`RemoteCommand`]s.
//!
//! Everything here runs on the main thread, where the framework also calls the
//! command handlers.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::NSImage;
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSMutableDictionary, NSNumber, NSString};
use objc2_media_player::{
    MPChangePlaybackPositionCommandEvent, MPMediaItemArtwork, MPMediaItemPropertyAlbumArtist,
    MPMediaItemPropertyAlbumTitle, MPMediaItemPropertyAlbumTrackNumber, MPMediaItemPropertyArtist,
    MPMediaItemPropertyArtwork, MPMediaItemPropertyPlaybackDuration, MPMediaItemPropertyTitle, MPNowPlayingInfoCenter,
    MPNowPlayingInfoMediaType, MPNowPlayingInfoPropertyDefaultPlaybackRate,
    MPNowPlayingInfoPropertyElapsedPlaybackTime, MPNowPlayingInfoPropertyMediaType,
    MPNowPlayingInfoPropertyPlaybackRate, MPNowPlayingPlaybackState, MPRemoteCommand, MPRemoteCommandEvent,
    MPRemoteCommandHandlerStatus,
};

use crate::platform::remote::{RemoteCommand, Snapshot, Status};

/// The player's entry in the system's media controls; dropping it leaves them.
pub(crate) struct NowPlaying {
    /// The commands handled, with the targets the framework handed back for them.
    targets: Vec<(Retained<MPRemoteCommand>, Retained<AnyObject>)>,
    /// The cover shown, by the file it was read from; `None` beside a path for a
    /// file that could not be read, so that it is not tried on every update.
    artwork: RefCell<Option<(PathBuf, Option<Retained<MPMediaItemArtwork>>)>>,
}

impl NowPlaying {
    /// Takes the media keys and the Now Playing widget; their commands go to
    /// `handler`. Nothing shows in the widget before the first [`NowPlaying::update`].
    pub(crate) fn new(handler: impl Fn(RemoteCommand) + 'static) -> Self {
        let handler: Rc<dyn Fn(RemoteCommand)> = Rc::new(handler);
        // SAFETY: the shared command center and its commands are plain objects of the
        // framework, used on the main thread.
        let center = unsafe { objc2_media_player::MPRemoteCommandCenter::sharedCommandCenter() };
        let simple = unsafe {
            [
                (center.playCommand(), RemoteCommand::Play),
                (center.pauseCommand(), RemoteCommand::Pause),
                (center.togglePlayPauseCommand(), RemoteCommand::PlayPause),
                (center.stopCommand(), RemoteCommand::Stop),
                (center.nextTrackCommand(), RemoteCommand::Next),
                (center.previousTrackCommand(), RemoteCommand::Previous),
            ]
        };
        let mut targets = Vec::with_capacity(simple.len() + 1);
        for (command, remote) in simple {
            let handler = handler.clone();
            let block = RcBlock::new(move |_: NonNull<MPRemoteCommandEvent>| {
                handler(remote);
                MPRemoteCommandHandlerStatus::Success
            });
            // SAFETY: the block lives as long as the framework keeps the target.
            let target = unsafe { command.addTargetWithHandler(&block) };
            unsafe { command.setEnabled(true) };
            targets.push((command, target));
        }

        // Dragging the position in the widget.
        let position = unsafe { center.changePlaybackPositionCommand() };
        let block = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
            // SAFETY: the change-position command hands its handlers events of this
            // class, alive for the call.
            let seconds = unsafe { event.cast::<MPChangePlaybackPositionCommandEvent>().as_ref().positionTime() };
            match Duration::try_from_secs_f64(seconds) {
                Ok(position) => {
                    handler(RemoteCommand::SeekTo(position));
                    MPRemoteCommandHandlerStatus::Success
                }
                Err(_) => MPRemoteCommandHandlerStatus::CommandFailed,
            }
        });
        let target = unsafe { position.addTargetWithHandler(&block) };
        unsafe { position.setEnabled(true) };
        targets.push((Retained::into_super(position), target));

        Self { targets, artwork: RefCell::new(None) }
    }

    /// Shows what plays now. Call it when the track, the playback state or the cover
    /// changes and after a seek; while playing, the system moves the position on.
    pub(crate) fn update(&self, snapshot: &Snapshot) {
        // SAFETY: the default center is a plain object of the framework, used on the
        // main thread.
        let center = unsafe { MPNowPlayingInfoCenter::defaultCenter() };
        // SAFETY: this update runs on the main thread, like command registration.
        unsafe {
            objc2_media_player::MPRemoteCommandCenter::sharedCommandCenter()
                .changePlaybackPositionCommand()
                .setEnabled(snapshot.track.as_ref().is_some_and(|track| !track.sequential));
        }
        let Some(track) = &snapshot.track else {
            unsafe {
                center.setNowPlayingInfo(None);
                center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
            }
            return;
        };

        let info = NSMutableDictionary::<NSString, AnyObject>::new();
        let text = |key: &NSString, value: &str| {
            if !value.is_empty() {
                info.insert(key, NSString::from_str(value).as_ref());
            }
        };
        // SAFETY (all keys): the property keys are constant strings of the framework.
        unsafe {
            text(MPMediaItemPropertyTitle, &track.title);
            text(MPMediaItemPropertyArtist, &track.artist);
            text(MPMediaItemPropertyAlbumTitle, &track.album);
            text(MPMediaItemPropertyAlbumArtist, &track.album_artist);
        }
        let number = |key: &NSString, value: Retained<NSNumber>| info.insert(key, value.as_ref());
        let rate = if snapshot.status == Status::Playing { snapshot.tempo() } else { 0.0 };
        unsafe {
            if let Some(number_in_album) = track.number {
                number(MPMediaItemPropertyAlbumTrackNumber, NSNumber::new_u16(number_in_album));
            }
            if let Some(duration) = track.duration {
                number(MPMediaItemPropertyPlaybackDuration, NSNumber::new_f64(duration.as_secs_f64()));
            }
            number(MPNowPlayingInfoPropertyElapsedPlaybackTime, NSNumber::new_f64(snapshot.position.as_secs_f64()));
            number(MPNowPlayingInfoPropertyPlaybackRate, NSNumber::new_f64(rate));
            number(MPNowPlayingInfoPropertyDefaultPlaybackRate, NSNumber::new_f64(snapshot.tempo()));
            number(MPNowPlayingInfoPropertyMediaType, NSNumber::new_usize(MPNowPlayingInfoMediaType::Audio.0));
        }
        if let Some(artwork) = self.artwork(snapshot.artwork.as_deref()) {
            unsafe { info.insert(MPMediaItemPropertyArtwork, artwork.as_ref()) };
        }

        let state = match snapshot.status {
            Status::Playing => MPNowPlayingPlaybackState::Playing,
            Status::Paused => MPNowPlayingPlaybackState::Paused,
            Status::Stopped => MPNowPlayingPlaybackState::Stopped,
        };
        // SAFETY: the dictionary maps the framework's keys to values of their types.
        unsafe {
            center.setNowPlayingInfo(Some(&info));
            center.setPlaybackState(state);
        }
    }

    /// The cover for the widget, read from `path` the first time it is asked for.
    fn artwork(&self, path: Option<&Path>) -> Option<Retained<MPMediaItemArtwork>> {
        let path = path?;
        let mut cached = self.artwork.borrow_mut();
        if let Some((cached_path, artwork)) = cached.as_ref()
            && cached_path == path
        {
            return artwork.clone();
        }
        let artwork = load_artwork(path);
        *cached = Some((path.to_path_buf(), artwork.clone()));
        artwork
    }
}

impl Drop for NowPlaying {
    fn drop(&mut self) {
        // SAFETY: the targets are the ones the framework handed back for these
        // commands; the center is used on the main thread.
        unsafe {
            for (command, target) in &self.targets {
                command.removeTarget(Some(target));
                command.setEnabled(false);
            }
            let center = MPNowPlayingInfoCenter::defaultCenter();
            center.setNowPlayingInfo(None);
            center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
        }
    }
}

/// An artwork object for an image file, or `None` if the file is not an image AppKit
/// can read.
fn load_artwork(path: &Path) -> Option<Retained<MPMediaItemArtwork>> {
    let image = NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path.to_str()?))?;
    let size = image.size();
    if size.width <= 0.0 || size.height <= 0.0 {
        return None;
    }
    // The framework asks for the image at the sizes it draws; it scales it itself.
    let handler = RcBlock::new(move |_: CGSize| NonNull::from(&*image));
    // SAFETY: the handler returns an image the block keeps alive, which is what the
    // framework expects of it.
    Some(unsafe { MPMediaItemArtwork::initWithBoundsSize_requestHandler(MPMediaItemArtwork::alloc(), size, &handler) })
}
