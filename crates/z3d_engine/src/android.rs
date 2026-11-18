//! Android specifics: where a game's output goes, ending a game started by `z3d run`, and
//! the screen's safe area.

use std::ffi::{CString, c_char, c_int};
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;
use std::sync::Once;

use bevy::prelude::*;

/// Tag the game's own output carries in Android's log.
const LOG_TAG: &str = "game";

/// System property `z3d run` sets while it runs a game. Android passes no environment
/// variables to apps, but the shell may set `debug.*` properties and apps can read them.
const RUN_BY_Z3D_PROPERTY: &str = "debug.z3d.run";

const ANDROID_LOG_INFO: c_int = 4;
const ANDROID_LOG_ERROR: c_int = 6;

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

fn log(priority: c_int, text: &str) {
    let (Ok(tag), Ok(text)) = (CString::new(LOG_TAG), CString::new(text.replace('\0', ""))) else {
        return;
    };
    // SAFETY: both strings are valid and NUL-terminated for the duration of the call.
    unsafe {
        __android_log_write(priority, tag.as_ptr(), text.as_ptr());
    }
}

/// Android sends a native program's printed output nowhere. This sends it to Android's
/// log instead, line by line, where `z3d run` and `adb logcat` show it. Panics are written
/// there at once, before the game stops.
pub(crate) fn route_output_to_log() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut fds = [0 as c_int; 2];
        // SAFETY: `fds` has room for the two descriptors pipe() writes.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return;
        }
        let [read_end, write_end] = fds;
        // SAFETY: replacing stdout and stderr with the pipe's write end.
        unsafe {
            libc::dup2(write_end, libc::STDOUT_FILENO);
            libc::dup2(write_end, libc::STDERR_FILENO);
            libc::close(write_end);
        }
        // SAFETY: `read_end` was just created by pipe() and is owned only by this file.
        let reader = unsafe { std::fs::File::from_raw_fd(read_end) };
        let _ = std::thread::Builder::new().name("game output".into()).spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                log(ANDROID_LOG_INFO, &line);
            }
        });

        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            log(ANDROID_LOG_ERROR, &info.to_string());
            previous(info);
        }));
    });
}

/// Bevy's log as plain text (Android's log has no colours) in the game's output, which
/// goes to Android's log under the game's tag. winit's notes about Android events it
/// doesn't handle yet are left out.
pub(crate) fn plain_log_layer(_app: &mut App) -> Option<bevy::log::BoxedFmtLayer> {
    use bevy::log::tracing_subscriber::{Layer, filter::LevelFilter, filter::Targets, fmt};
    let quiet = Targets::new()
        .with_default(LevelFilter::TRACE)
        .with_target("winit::platform_impl::android", LevelFilter::ERROR);
    Some(Box::new(fmt::Layer::default().with_ansi(false).with_writer(std::io::stderr).with_filter(quiet)))
}

/// Whether `z3d run` started this game.
pub(crate) fn run_by_z3d() -> bool {
    let Ok(name) = CString::new(RUN_BY_Z3D_PROPERTY) else { return false };
    let mut value = [0 as c_char; 92];
    // SAFETY: Android's property values are at most 92 bytes including the NUL.
    let length = unsafe { libc::__system_property_get(name.as_ptr(), value.as_mut_ptr()) };
    length > 0 && value[0] == b'1' as c_char
}

/// Ends the game when it sends [`AppExit`], with its exit code, when `z3d run` started
/// it. Android would otherwise keep the app open on a black screen.
pub(crate) struct ExitWhenRunByZ3d;

impl Plugin for ExitWhenRunByZ3d {
    fn build(&self, app: &mut App) {
        app.add_systems(Last, exit_on_app_exit);
    }
}

fn exit_on_app_exit(mut exits: MessageReader<AppExit>) {
    if let Some(exit) = exits.read().last() {
        let code = match exit {
            AppExit::Success => 0,
            AppExit::Error(code) => i32::from(code.get()),
        };
        // Written straight to the log, so it can't be lost when the process ends.
        log(ANDROID_LOG_INFO, &format!("{}{code}", crate::EXIT_CODE_MARKER));
        std::process::exit(code);
    }
}

/// The screen's safe area insets in physical pixels (left, top, right, bottom), asked from
/// the game's activity, which z3d generates with a `z3dSafeInset(edge)` method.
pub(crate) fn safe_insets() -> Option<[i32; 4]> {
    use jni::objects::{JObject, JValue};
    use jni::{JavaVM, jni_sig, jni_str};

    let app = bevy::android::ANDROID_APP.get()?;
    // SAFETY: the pointers come from Android for the life of the app.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| -> jni::errors::Result<[i32; 4]> {
        // SAFETY: the activity reference is valid for the life of the app.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let mut insets = [0; 4];
        for (edge, inset) in insets.iter_mut().enumerate() {
            *inset = env
                .call_method(&activity, jni_str!("z3dSafeInset"), jni_sig!("(I)I"), &[JValue::Int(edge as i32)])?
                .i()?;
        }
        Ok(insets)
    })
    .ok()
}
