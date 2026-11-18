//! The part of the screen a game can use without being covered: on phones, the notch or
//! camera cut-out, the rounded corners and the home indicator cover parts of the screen.

use bevy::prelude::*;

/// How far each edge of a window is covered, in logical pixels (the same units as
/// [`Window::width`] and UI sizes). Every window has one. It's zero on screens with
/// nothing covering them, and changes when a phone rotates.
///
/// Keep buttons and text inside it, for example by padding a full-screen UI root:
///
/// ```ignore
/// fn pad_ui(safe: Single<&SafeArea, With<PrimaryWindow>>, mut root: Single<&mut Node, With<HudRoot>>) {
///     root.padding = UiRect::new(px(safe.left), px(safe.right), px(safe.top), px(safe.bottom));
/// }
/// ```
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct SafeArea {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

pub(crate) struct SafeAreaPlugin;

impl Plugin for SafeAreaPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<SafeArea>().add_systems(PreUpdate, update_safe_areas);
    }
}

/// Keeps every window's [`SafeArea`] up to date, only writing it when it changes. It's
/// measured when a window changes (a phone rotating resizes it) and twice a second, since
/// the system can report the covered edges a moment after the window appears.
fn update_safe_areas(
    mut commands: Commands,
    mut windows: Query<(Entity, Ref<Window>, Option<&mut SafeArea>)>,
    mut frame: Local<u32>,
    _main_thread: bevy::ecs::system::NonSendMarker,
) {
    *frame = frame.wrapping_add(1);
    for (entity, window, current) in &mut windows {
        if current.is_some() && !window.is_changed() && !frame.is_multiple_of(30) {
            continue;
        }
        let measured = measure(entity, &window).unwrap_or_default();
        match current {
            Some(mut current) => {
                current.set_if_neq(measured);
            }
            None => {
                commands.entity(entity).insert(measured);
            }
        }
    }
}

/// On iPhone and iPad, the window's position and size are the full screen, and winit's
/// "inner" position and size are the safe part of it.
#[cfg(target_os = "ios")]
fn measure(entity: Entity, window: &Window) -> Option<SafeArea> {
    bevy::winit::WINIT_WINDOWS.with_borrow(|winit_windows| {
        let winit_window = winit_windows.get_window(entity)?;
        let outer = winit_window.outer_position().ok()?;
        let inner = winit_window.inner_position().ok()?;
        let full = winit_window.outer_size();
        let safe = winit_window.inner_size();
        let scale = window.scale_factor();
        let left = (inner.x - outer.x).max(0) as f32;
        let top = (inner.y - outer.y).max(0) as f32;
        let right = (full.width as f32 - safe.width as f32 - left).max(0.0);
        let bottom = (full.height as f32 - safe.height as f32 - top).max(0.0);
        Some(SafeArea { top: top / scale, bottom: bottom / scale, left: left / scale, right: right / scale })
    })
}

/// On Android, the game's activity reports the camera cut-out, in physical pixels.
#[cfg(target_os = "android")]
fn measure(_entity: Entity, window: &Window) -> Option<SafeArea> {
    let [left, top, right, bottom] = crate::android::safe_insets()?;
    let scale = window.scale_factor();
    Some(SafeArea {
        top: top as f32 / scale,
        bottom: bottom as f32 / scale,
        left: left as f32 / scale,
        right: right as f32 / scale,
    })
}

/// Desktop windows have nothing covering them.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn measure(_entity: Entity, _window: &Window) -> Option<SafeArea> {
    None
}
