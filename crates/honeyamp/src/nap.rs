//! Keeping macOS from putting the player to sleep while it plays.
//!
//! macOS throttles applications it considers idle (App Nap): their timers are
//! coalesced and their threads run at a lower priority, which a player that decodes
//! ahead and draws a moving seek bar notices as late audio and stuttering animations.
//! While music plays, the player declares a user-initiated activity, which exempts
//! it; when playback stops it ends the activity, and an idle player may nap again.
//! Elsewhere this does nothing.

/// Declares that music plays (`true`) or not. Repeating the same state changes
/// nothing.
pub(crate) fn set_playing(playing: bool) {
    imp::set_playing(playing);
}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2::runtime::{NSObjectProtocol, ProtocolObject};
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

    thread_local! {
        /// The activity while music plays. Only the main thread touches it.
        static ACTIVITY: RefCell<Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>> =
            const { RefCell::new(None) };
    }

    pub(super) fn set_playing(playing: bool) {
        ACTIVITY.with_borrow_mut(|activity| match (playing, activity.take()) {
            (true, Some(running)) => *activity = Some(running),
            (true, None) => {
                let reason = NSString::from_str("Playing music");
                let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep;
                *activity = Some(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &reason));
            }
            (false, Some(running)) => {
                // SAFETY: `running` is the token `beginActivityWithOptions:reason:`
                // returned, which is what `endActivity:` takes.
                unsafe { NSProcessInfo::processInfo().endActivity(&running) };
            }
            (false, None) => {}
        });
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub(super) fn set_playing(_: bool) {}
}
