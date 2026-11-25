//! iPhone and iPad: the app's audio session decides whether the ring/silent switch quiets
//! the game, and whether the player's own music keeps playing underneath.

use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject};

use super::SilentSwitch;

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVAudioSessionCategoryAmbient: *const AnyObject;
    static AVAudioSessionCategoryPlayback: *const AnyObject;
}

/// Obey: the "ambient" category (quiet on silent, mixes with the player's music). Ignore:
/// "playback" (plays on silent).
pub(super) fn set_session(switch: SilentSwitch) {
    let Some(class) = AnyClass::get(c"AVAudioSession") else { return };
    // SAFETY: AVAudioSession's documented class method and setters, with its own category
    // constants; errors are ignored (the default session still plays).
    unsafe {
        let session: *mut AnyObject = msg_send![class, sharedInstance];
        if session.is_null() {
            return;
        }
        let category = match switch {
            SilentSwitch::Obey => AVAudioSessionCategoryAmbient,
            SilentSwitch::Ignore => AVAudioSessionCategoryPlayback,
        };
        let _: bool = msg_send![session, setCategory: category, error: std::ptr::null_mut::<*mut AnyObject>()];
        let _: bool = msg_send![session, setActive: true, error: std::ptr::null_mut::<*mut AnyObject>()];
    }
}
