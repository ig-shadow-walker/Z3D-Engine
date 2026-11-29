//! A sky that lights the scene: [`SkyLight`]. Its colours (overhead, at the horizon, the ground
//! below) light every 3D camera's view from all round. Sides facing up get the sky's blue,
//! sides facing down the ground's bounce, and shiny surfaces reflect it. With `show`, the
//! cameras also draw it as the background in place of a flat colour.
//!
//! In a scene file, beside the sun:
//!
//! ```text
//! #Sky
//! SkyLight { sky: Color::srgb(0.5, 0.64, 0.86), horizon: Color::srgb(0.66, 0.76, 0.88), ground: Color::srgb(0.29, 0.27, 0.21), brightness: 1200.0 }
//! ```
//!
//! The light is Bevy's environment map light, filtered on the GPU from a small cubemap z3d
//! paints from the colours. GPUs without compute shaders (WebGL2) get an even ambient light of
//! the colours' average instead.

use bevy::asset::RenderAssetUsages;
use bevy::camera::Exposure;
use bevy::light::{EnvironmentMapLight, GeneratedEnvironmentMapLight, GlobalAmbientLight, Skybox};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension};
use bevy::render::renderer::RenderDevice;

use super::PresetsOwnCamera;

/// The sky's light. One per scene: with several, the first found lights the cameras.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct SkyLight {
    /// Overhead.
    pub sky: Color,
    /// At the horizon (match the distance fog's colour to blend the two).
    pub horizon: Color,
    /// Below the horizon: the light bouncing off the ground.
    pub ground: Color,
    /// How bright the sky's light is, in candela per square metre. About 1200 suits a sun of
    /// 5000-10000 lux with the default camera exposure: brighter fills shadows more (and tints
    /// them with the sky's colour), 0 is no light.
    pub brightness: f32,
    /// Also draw the sky as the cameras' background.
    pub show: bool,
}

impl Default for SkyLight {
    fn default() -> Self {
        SkyLight {
            sky: Color::srgb(0.5, 0.64, 0.86),
            horizon: Color::srgb(0.66, 0.76, 0.88),
            ground: Color::srgb(0.29, 0.27, 0.21),
            brightness: 1200.0,
            show: true,
        }
    }
}

impl SkyLight {
    /// The colour seen looking along `direction` (linear RGB).
    pub fn colour_towards(&self, direction: Vec3) -> Vec3 {
        let up = direction.normalize_or(Vec3::Y).y;
        let sky = linear(self.sky);
        let horizon = linear(self.horizon);
        let ground = linear(self.ground);
        if up >= 0.0 {
            // The sky deepens quickly above the horizon, as a real one does.
            horizon.lerp(sky, smoothstep(0.0, 0.45, up).sqrt())
        } else {
            horizon.lerp(ground, smoothstep(0.0, 0.12, -up))
        }
    }

    /// The light's average colour (linear), for the ambient light where there's no compute.
    fn average(&self) -> Vec3 {
        (linear(self.sky) * 0.45 + linear(self.horizon) * 0.3 + linear(self.ground) * 0.25).max(Vec3::splat(0.0))
    }
}

fn linear(c: Color) -> Vec3 {
    let l = c.to_linear();
    Vec3::new(l.red, l.green, l.blue)
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The cubemap's side, in pixels (a power of two, as the filter needs).
const SIDE: u32 = 64;

/// Paints the sky into a cubemap (faces +X, -X, +Y, -Y, +Z, -Z, as wgpu orders them).
pub fn sky_cubemap(sky: &SkyLight) -> Image {
    let mut data = Vec::with_capacity((SIDE * SIDE * 6 * 8) as usize);
    for face in 0..6 {
        for y in 0..SIDE {
            for x in 0..SIDE {
                let u = (x as f32 + 0.5) / SIDE as f32 * 2.0 - 1.0;
                let v = (y as f32 + 0.5) / SIDE as f32 * 2.0 - 1.0;
                let direction = match face {
                    0 => Vec3::new(1.0, -v, -u),
                    1 => Vec3::new(-1.0, -v, u),
                    2 => Vec3::new(u, 1.0, v),
                    3 => Vec3::new(u, -1.0, -v),
                    4 => Vec3::new(u, -v, 1.0),
                    _ => Vec3::new(-u, -v, -1.0),
                };
                let c = sky.colour_towards(direction);
                for value in [c.x, c.y, c.z, 1.0] {
                    data.extend_from_slice(&f16_bits(value).to_le_bytes());
                }
            }
        }
    }
    let mut image = Image::new(
        Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: 6 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::Cube), ..default() });
    image
}

/// An f32 as a half float's bits (finite, non-negative values; small ones flush to 0).
fn f16_bits(value: f32) -> u16 {
    let bits = value.max(0.0).to_bits();
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    if exponent <= 0 {
        return 0;
    }
    if exponent >= 31 {
        return 0x7bff;
    }
    // Round the mantissa to nearest.
    let mantissa = (bits & 0x7f_ffff) + 0x1000;
    let (exponent, mantissa) = if mantissa & 0x80_0000 != 0 { (exponent + 1, 0) } else { (exponent, mantissa >> 13) };
    if exponent >= 31 { 0x7bff } else { ((exponent as u16) << 10) | mantissa as u16 }
}

pub(super) struct SkyPlugin;

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<SkyLight>().init_resource::<SkyState>().add_systems(PostUpdate, light_cameras);
    }
}

/// What the sky put on the cameras, to take it off again.
#[derive(Component)]
struct SkyLit;

#[derive(Resource, Default)]
struct SkyState {
    /// The sky painted last, and its cubemap.
    painted: Option<(SkyLight, Handle<Image>)>,
    /// The ambient light before the sky replaced it (where there's no compute).
    ambient_before: Option<GlobalAmbientLight>,
}

/// Whether this GPU filters environment maps (Bevy's test: compute shaders with storage textures).
fn filters_environment_maps(device: Option<&RenderDevice>) -> bool {
    device.is_none_or(|d| {
        let limits = d.limits();
        limits.max_storage_textures_per_shader_stage >= 6 && limits.max_compute_workgroup_storage_size != 0 && limits.max_compute_workgroup_size_x != 0
    })
}

/// A 3D camera: its exposure, whether the sky lit it, and whether it has its own environment light.
type SkyCamera = (Entity, Option<&'static Exposure>, Has<SkyLit>, Has<EnvironmentMapLight>, Has<GeneratedEnvironmentMapLight>);

#[allow(clippy::too_many_arguments)]
fn light_cameras(
    mut commands: Commands,
    skies: Query<&SkyLight>,
    cameras: Query<SkyCamera, (With<Camera3d>, Without<PresetsOwnCamera>)>,
    new_cameras: Query<(), (Added<Camera3d>, Without<PresetsOwnCamera>)>,
    mut images: ResMut<Assets<Image>>,
    mut state: ResMut<SkyState>,
    mut ambient: ResMut<GlobalAmbientLight>,
    device: Option<Res<RenderDevice>>,
    mut exposures: Local<Vec<(Entity, f32)>>,
) {
    let sky = skies.iter().next();
    let changed = match (&state.painted, sky) {
        (Some((painted, _)), Some(sky)) => painted != sky,
        (None, None) => false,
        _ => true,
    };
    // A camera's exposure sets how bright the background must be to show the sky's colours.
    let now: Vec<(Entity, f32)> = cameras.iter().map(|(e, exposure, ..)| (e, exposure.copied().unwrap_or_default().exposure())).collect();
    let exposure_changed = now != *exposures;
    if !changed && new_cameras.is_empty() && !exposure_changed {
        return;
    }
    *exposures = now;
    let compute = filters_environment_maps(device.as_deref());
    let Some(sky) = sky else {
        // The sky went: take its light off.
        for (entity, _, lit, ..) in &cameras {
            if lit {
                commands.entity(entity).remove::<(SkyLit, GeneratedEnvironmentMapLight, Skybox)>();
            }
        }
        if let Some(before) = state.ambient_before.take() {
            *ambient = before;
        }
        state.painted = None;
        return;
    };
    let handle = match &state.painted {
        Some((painted, handle)) if painted == sky => handle.clone(),
        _ => {
            let handle = images.add(sky_cubemap(sky));
            state.painted = Some((sky.clone(), handle.clone()));
            handle
        }
    };
    if !compute {
        if state.ambient_before.is_none() {
            state.ambient_before = Some(ambient.clone());
        }
        let c = sky.average();
        *ambient = GlobalAmbientLight { color: Color::linear_rgb(c.x, c.y, c.z), brightness: sky.brightness, ..ambient.clone() };
    }
    for (entity, exposure, lit, own_map, own_generated) in &cameras {
        // A camera with its own environment light keeps it.
        if own_map || (own_generated && !lit) {
            continue;
        }
        let mut camera = commands.entity(entity);
        camera.insert(SkyLit);
        if compute {
            camera.insert(GeneratedEnvironmentMapLight { environment_map: handle.clone(), intensity: sky.brightness, ..default() });
        }
        if sky.show {
            // Shown at the colours given: the exposure undone.
            let brightness = 1.0 / exposure.copied().unwrap_or_default().exposure();
            camera.insert(Skybox { image: Some(handle.clone()), brightness, ..default() });
        } else {
            camera.remove::<Skybox>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_by_direction() {
        let sky = SkyLight::default();
        let close = |a: Vec3, b: Vec3| (a - b).abs().max_element() < 1e-3;
        assert!(close(sky.colour_towards(Vec3::Y), linear(sky.sky)));
        assert!(close(sky.colour_towards(Vec3::X), linear(sky.horizon)));
        assert!(close(sky.colour_towards(-Vec3::Y), linear(sky.ground)));
    }

    #[test]
    fn half_floats() {
        assert_eq!(f16_bits(0.0), 0);
        assert_eq!(f16_bits(1.0), 0x3c00);
        assert_eq!(f16_bits(0.5), 0x3800);
        assert_eq!(f16_bits(2.0), 0x4000);
        assert_eq!(f16_bits(65504.0), 0x7bff);
        assert_eq!(f16_bits(1e9), 0x7bff);
    }

    #[test]
    fn cubemap_faces() {
        let sky = SkyLight::default();
        let image = sky_cubemap(&sky);
        assert_eq!(image.texture_descriptor.size.depth_or_array_layers, 6);
        let data = image.data.as_ref().unwrap();
        let pixel = |face: u32, x: u32, y: u32| {
            let at = (((face * SIDE + y) * SIDE + x) * 8) as usize;
            u16::from_le_bytes([data[at], data[at + 1]])
        };
        // +Y is the sky's colour and -Y the ground's; a side face is sky at the top, ground at the bottom.
        let red = |c: Color| f16_bits(c.to_linear().red);
        assert_eq!(pixel(2, SIDE / 2, SIDE / 2), red(sky.sky));
        assert_eq!(pixel(3, SIDE / 2, SIDE / 2), red(sky.ground));
        assert_eq!(pixel(4, SIDE / 2, SIDE - 1), red(sky.ground));
        assert!(pixel(4, SIDE / 2, 0) != pixel(4, SIDE / 2, SIDE - 1));
    }
}
