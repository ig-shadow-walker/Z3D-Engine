//! The frame rate (`target_fps`, `vsync`): knowing the screen's refresh rate, waiting out the
//! rest of each frame for a capped rate, and asking Android for its screen's high rates (iOS
//! gets them from the app's Info.plist).

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::window::{Monitor, PrimaryMonitor, PrimaryWindow, WindowPosition};
use z3d_presets::{FrameRate, RenderSettings};

use super::RenderPresets;

/// The screen's refresh rate in frames a second, when it's known (not without a window).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct DisplayRate(pub Option<f32>);

/// The frame rate the game keeps to (for the runtime adjustment): the screen's, or the cap
/// (no more than the screen's while waiting for it). `None` when it's unlimited (`"max"`).
pub fn goal(settings: &RenderSettings, display: DisplayRate) -> Option<f32> {
    let screen = display.0.unwrap_or(60.0);
    match settings.target_fps {
        FrameRate::Max => None,
        FrameRate::Display => Some(screen),
        FrameRate::Fps(fps) if settings.vsync => Some((fps as f32).min(screen)),
        FrameRate::Fps(fps) => Some(fps as f32),
    }
}

pub struct PacePlugin;

impl Plugin for PacePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DisplayRate>().add_systems(PreUpdate, read_display_rate);
        // Last of all, so the wait covers the whole frame. (A browser paces a web game's
        // frames itself, and can't wait inside one.)
        #[cfg(not(target_arch = "wasm32"))]
        app.add_systems(Last, wait_out_the_frame);
        #[cfg(target_os = "android")]
        app.add_systems(PostUpdate, android::ask_for_frame_rate);
    }
}

/// The refresh rate of the screen the window is on (its middle), else the main screen's.
fn read_display_rate(monitors: Query<(&Monitor, Has<PrimaryMonitor>)>, windows: Query<&Window, With<PrimaryWindow>>, mut rate: ResMut<DisplayRate>) {
    let middle = windows.single().ok().and_then(|window| match window.position {
        WindowPosition::At(corner) => Some(corner + (window.resolution.physical_size() / 2).as_ivec2()),
        _ => None,
    });
    let showing = |monitor: &Monitor| {
        middle.is_some_and(|point| {
            let size = UVec2::new(monitor.physical_width, monitor.physical_height).as_ivec2();
            point.cmpge(monitor.physical_position).all() && point.cmplt(monitor.physical_position + size).all()
        })
    };
    let monitor = monitors.iter().find(|(m, _)| showing(m)).or_else(|| monitors.iter().find(|(_, primary)| *primary));
    let now = DisplayRate(monitor.and_then(|(m, _)| m.refresh_rate_millihertz).map(|mhz| mhz as f32 / 1000.0));
    rate.set_if_neq(now);
}

/// For a capped frame rate the screen doesn't pace (vsync off, or a cap below the screen's
/// rate), waits until the next frame is due. Sleeps for most of the wait and spins for the
/// last millisecond, as sleeping alone is too coarse to hit a rate like 144 evenly.
#[cfg(not(target_arch = "wasm32"))]
fn wait_out_the_frame(presets: Res<RenderPresets>, display: Res<DisplayRate>, mut next: Local<Option<Instant>>) {
    let settings = presets.settings();
    let FrameRate::Fps(cap) = settings.target_fps else {
        *next = None;
        return;
    };
    let cap = cap as f32;
    if settings.vsync && display.0.is_some_and(|screen| cap >= screen - 0.5) {
        // The screen paces it.
        *next = None;
        return;
    }
    let period = Duration::from_secs_f32(1.0 / cap);
    let now = Instant::now();
    let due = match *next {
        Some(due) if due > now => {
            let left = due - now;
            if left > Duration::from_millis(2) {
                std::thread::sleep(left - Duration::from_millis(1));
            }
            while Instant::now() < due {
                std::hint::spin_loop();
            }
            due
        }
        // Late (or the first frame): start again from now rather than rushing to catch up.
        _ => now,
    };
    *next = Some(due + period);
}

#[cfg(target_os = "android")]
mod android {
    //! Android shows a game at 60 Hz unless it asks for more, even on 120 Hz screens: z3d
    //! asks (ANativeWindow_setFrameRate, Android 11 and later) for the rate `target_fps` wants.

    use std::ffi::c_void;

    use bevy::prelude::*;
    use bevy::window::{PrimaryWindow, RawHandleWrapper};
    use raw_window_handle::RawWindowHandle;
    use z3d_presets::FrameRate;

    use super::DisplayRate;
    use crate::render::RenderPresets;

    type SetFrameRate = unsafe extern "C" fn(window: *mut c_void, rate: f32, compatibility: i8) -> i32;

    /// Asks for the frame rate again whenever the window or the wanted rate changes.
    pub fn ask_for_frame_rate(
        windows: Query<&RawHandleWrapper, With<PrimaryWindow>>,
        presets: Res<RenderPresets>,
        display: Res<DisplayRate>,
        mut asked: Local<Option<(usize, u32)>>,
    ) {
        let Some(handle) = windows.iter().next() else { return };
        let RawWindowHandle::AndroidNdk(window) = handle.get_window_handle() else { return };
        let rate = match presets.settings().target_fps {
            // The screen's highest: at least 120, the most common high rate.
            FrameRate::Display | FrameRate::Max => display.0.unwrap_or(0.0).max(120.0),
            FrameRate::Fps(fps) => fps as f32,
        };
        let key = (window.a_native_window.as_ptr() as usize, rate.to_bits());
        if *asked == Some(key) {
            return;
        }
        *asked = Some(key);
        // SAFETY: the window pointer is the live ANativeWindow the game draws to; the
        // function is looked up by name and only called when this Android has it.
        let done = unsafe {
            let library = libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW);
            let function = if library.is_null() { std::ptr::null_mut() } else { libc::dlsym(library, c"ANativeWindow_setFrameRate".as_ptr()) };
            !function.is_null() && std::mem::transmute::<*mut c_void, SetFrameRate>(function)(window.a_native_window.as_ptr(), rate, 0) == 0
        };
        if !done {
            info!("This Android can't be asked for a frame rate (it's Android 11 and later); it shows the game at its default rate.");
        }
    }
}
