//! Drawing the game at another resolution than the window's: the game's cameras draw into an
//! image (the canvas), and a camera of z3d's own shows it on the window.
//!
//! - **Pixel canvas** (`canvas = "pixel"`, the pixel look's): a small image (`pixel.width` × `pixel.height`), scaled up by the largest
//!   whole number that fits, with nearest-pixel sampling: every game pixel a sharp square.
//! - **Render scale below 1:** an image a share of the window's size, stretched over it with
//!   smooth sampling (and sharpening), so the 3D scene costs less to draw.
//!
//! At full scale there's no canvas: the cameras draw to the window themselves. The game's
//! interface draws on z3d's camera, at the window's own resolution.

use bevy::anti_alias::contrast_adaptive_sharpening::ContrastAdaptiveSharpening;
use bevy::camera::{CameraUpdateSystems, RenderTarget};
use bevy::camera::visibility::RenderLayers;
use bevy::image::{Image, ImageSampler};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureFormat};
use bevy::window::{PrimaryWindow, WindowRef};

use super::{PresetsOwnCamera, RenderPresets};

/// The layer only the canvas is on, so the game's cameras never see it.
const CANVAS_LAYER: usize = 31;

/// How the game is drawn: at which size, and shown how.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    /// Pixel art: this size, scaled by whole numbers.
    Pixel(UVec2),
    /// This share of the window's size, stretched over it.
    Scaled(f32),
}

/// The canvas, while there is one.
#[derive(Resource)]
struct Canvas {
    image: Handle<Image>,
    sprite: Entity,
    camera: Entity,
    size: UVec2,
    mode: Mode,
}

/// The share of the window's resolution the 3D scene is drawn at now: set by the runtime
/// adjustment (or the render_scale setting), read by the canvas.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct RenderScale(pub f32);

impl Default for RenderScale {
    fn default() -> Self {
        RenderScale(1.0)
    }
}

pub struct CanvasPlugin;

impl Plugin for CanvasPlugin {
    fn build(&self, app: &mut App) {
        // Before Bevy works out the cameras' target sizes, so a camera pointed at another
        // target this frame gets its size this frame.
        app.init_resource::<RenderScale>()
            .add_systems(PostUpdate, (keep_canvas.before(CameraUpdateSystems), fit_canvas.after(CameraUpdateSystems)));
    }
}

fn wanted_mode(presets: &RenderPresets, scale: f32) -> Option<Mode> {
    if presets.settings().canvas == z3d_presets::Canvas::Pixel {
        let pixel = &presets.settings().pixel;
        return Some(Mode::Pixel(UVec2::new(pixel.width, pixel.height)));
    }
    (presets.dimensions() == 3 && scale < 0.999).then_some(Mode::Scaled(scale))
}

/// The canvas's size: the pixel look's own, or a share of what it's shown on (in pixels).
fn size_of(mode: Mode, shown_on: UVec2) -> UVec2 {
    match mode {
        Mode::Pixel(size) => size,
        Mode::Scaled(scale) => (shown_on.as_vec2() * scale).round().as_uvec2().max(UVec2::ONE),
    }
}

#[allow(clippy::too_many_arguments)]
fn keep_canvas(
    mut commands: Commands,
    presets: Res<RenderPresets>,
    scale: Res<RenderScale>,
    canvas: Option<ResMut<Canvas>>,
    mut images: ResMut<Assets<Image>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cameras: Query<(Entity, Option<&RenderTarget>, &mut Projection), super::GameCamera>,
    own: Query<&Camera, With<PresetsOwnCamera>>,
) {
    // Bevy works out a camera's target size again only when the camera, its projection or
    // its target image changes, not when it's pointed at another target: marking the
    // projection changed makes it (keep_canvas runs before it does, below).

    // What the canvas is shown on: z3d's camera's target (the window, or a picture being
    // taken), else the window.
    let shown_on = canvas
        .as_ref()
        .and_then(|c| own.get(c.camera).ok())
        .and_then(Camera::physical_target_size)
        .or_else(|| windows.single().ok().map(|w| UVec2::new(w.physical_width(), w.physical_height())))
        .unwrap_or(UVec2::new(1280, 720));
    let wanted = wanted_mode(&presets, scale.0);
    let shows_window = |target: Option<&RenderTarget>| matches!(target, None | Some(RenderTarget::Window(WindowRef::Primary)));
    let Some(mode) = wanted else {
        // No canvas: the cameras draw to the window again.
        if let Some(canvas) = canvas {
            for (entity, target, mut projection) in &mut cameras {
                if matches!(target, Some(RenderTarget::Image(image)) if image.handle == canvas.image) {
                    commands.entity(entity).insert(RenderTarget::Window(WindowRef::Primary));
                    projection.set_changed();
                }
            }
            commands.entity(canvas.sprite).despawn();
            commands.entity(canvas.camera).despawn();
            commands.remove_resource::<Canvas>();
        }
        return;
    };
    let size = size_of(mode, shown_on);
    let sampler = || match mode {
        Mode::Pixel(_) => ImageSampler::nearest(),
        Mode::Scaled(_) => ImageSampler::linear(),
    };
    let Some(mut canvas) = canvas else {
        let mut image = Image::new_target_texture(size.x, size.y, TextureFormat::Rgba8UnormSrgb, None);
        image.sampler = sampler();
        let image = images.add(image);
        let sprite = commands.spawn((Sprite::from_image(image.clone()), RenderLayers::layer(CANVAS_LAYER), Name::new("z3d: canvas"))).id();
        let mut camera = commands.spawn((
            Camera2d,
            Camera { order: 1000, clear_color: ClearColorConfig::Custom(Color::BLACK), ..default() },
            Msaa::Off,
            RenderLayers::layer(CANVAS_LAYER),
            PresetsOwnCamera,
            IsDefaultUiCamera,
            Name::new("z3d: canvas camera"),
        ));
        if matches!(mode, Mode::Scaled(_)) {
            camera.insert(ContrastAdaptiveSharpening { enabled: true, sharpening_strength: 0.4, ..default() });
        }
        let camera = camera.id();
        for (entity, target, mut projection) in &mut cameras {
            if shows_window(target) {
                commands.entity(entity).insert(RenderTarget::Image(image.clone().into()));
                projection.set_changed();
            }
        }
        commands.insert_resource(Canvas { image, sprite, camera, size, mode });
        return;
    };
    if canvas.size != size || std::mem::discriminant(&canvas.mode) != std::mem::discriminant(&mode) {
        if let Some(mut image) = images.get_mut(&canvas.image) {
            image.resize(Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 });
            image.sampler = sampler();
        }
        canvas.size = size;
    }
    canvas.mode = mode;
    // New game cameras draw into the canvas too.
    for (entity, target, mut projection) in &mut cameras {
        if shows_window(target) {
            commands.entity(entity).insert(RenderTarget::Image(canvas.image.clone().into()));
            projection.set_changed();
        }
    }
}

/// Places the canvas over what it's shown on: whole-number scaling for pixel art, stretched
/// to fill otherwise.
fn fit_canvas(canvas: Option<Res<Canvas>>, own: Query<&Camera, With<PresetsOwnCamera>>, mut sprites: Query<(&mut Transform, &mut Sprite)>) {
    let Some(canvas) = canvas else { return };
    let Some(shown_on) = own.get(canvas.camera).ok().and_then(Camera::logical_target_size) else { return };
    let Ok((mut transform, mut sprite)) = sprites.get_mut(canvas.sprite) else { return };
    let (scale, size) = match canvas.mode {
        Mode::Pixel(size) => {
            let fit = (shown_on.x / size.x as f32).min(shown_on.y / size.y as f32);
            (fit.floor().max(1.0), None)
        }
        Mode::Scaled(_) => (1.0, Some(shown_on)),
    };
    if transform.scale.x != scale {
        transform.scale = Vec3::new(scale, scale, 1.0);
    }
    if sprite.custom_size != size {
        sprite.custom_size = size;
    }
}
