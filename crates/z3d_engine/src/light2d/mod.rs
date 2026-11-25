//! 2D lighting: lights with soft shadows from the shapes in the way, glowing sprites and
//! normal-mapped sprites, for 2D cameras with [`Lighting2d`].
//!
//! - [`Lighting2d`] on a `Camera2d`: lights its picture; `ambient` is the light everywhere (dark
//!   for a night level).
//! - [`Light2d`]: a light (all round, or a cone with `cone` degrees wide along the entity's
//!   rotation and `angle`). It flickers or pulses with a [`crate::animation::Tween`] on its
//!   `intensity`.
//! - Shadows: every 2D collider casts them (`NoShadow2d` to leave one out); [`Occluder2d`] for
//!   shapes without a collider.
//! - [`Glow2d`]: a sprite that shines at its own colours, in the dark too.
//! - [`NormalMap2d`]: a sprite's normal map (laid out like its image or sheet): light catches its
//!   bumps and edges.
//! - [`light_at`]: how lit a point is (for stealth: seen when it's bright).
//!
//! The light map is drawn at `light_2d.resolution` of the picture (the render budget), with up
//! to `light_2d.max_lights` lights: the brightest near the camera.

mod render;

use bevy::camera::visibility::RenderLayers;
use bevy::camera::RenderTarget;
use bevy::prelude::*;
use bevy::render::extract_component::ExtractComponent;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::render_resource::{Extent3d, ShaderType, TextureFormat};
use bevy::render::RenderApp;
use bevy::transform::TransformSystems;
use z3d_physics::Collider;

/// Lights a 2D camera's picture.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct Lighting2d {
    /// The light everywhere: black for darkness, white for none of it.
    pub ambient: Color,
    /// Draws the light map alone (for looking at the lighting).
    pub show_light_map: bool,
}

impl Default for Lighting2d {
    fn default() -> Self {
        Lighting2d { ambient: Color::srgb(0.15, 0.15, 0.2), show_light_map: false }
    }
}

/// A 2D light.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
#[require(Transform, Visibility)]
pub struct Light2d {
    pub color: Color,
    /// Brightness: 1 lights to the colour itself; more is brighter.
    pub intensity: f32,
    /// How far it reaches, in length units.
    pub radius: f32,
    /// How it fades towards the edge: 1 evenly, 2 (the default) softly, more: a brighter middle.
    pub falloff: f32,
    /// The cone's width in degrees: 360 lights all round.
    pub cone: f32,
    /// Where the cone points, in degrees from the entity's X axis (turning with the entity).
    pub angle: f32,
    pub shadows: bool,
    /// Shadow edges: 0 sharp, 1 soft.
    pub softness: f32,
    /// How high above the picture it is, for normal maps (0: a fifth of its radius).
    pub height: f32,
}

impl Default for Light2d {
    fn default() -> Self {
        Light2d { color: Color::WHITE, intensity: 1.0, radius: 200.0, falloff: 2.0, cone: 360.0, angle: 0.0, shadows: true, softness: 0.5, height: 0.0 }
    }
}

/// A shape that casts shadows, for entities with no 2D collider.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub enum Occluder2d {
    Rectangle { half_size: Vec2 },
    Circle { radius: f32 },
    /// A line with rounded ends from the entity's position to `to` (in its own space).
    Capsule { to: Vec2, radius: f32 },
}

impl Default for Occluder2d {
    fn default() -> Self {
        Occluder2d::Rectangle { half_size: Vec2::splat(16.0) }
    }
}

/// This collider casts no shadow.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default)]
pub struct NoShadow2d;

/// A sprite that shines at its own colours times `intensity`, however dark it is. Sprites and
/// 2D shapes in front of it hide its glow where they cover it.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct Glow2d {
    pub intensity: f32,
}

impl Default for Glow2d {
    fn default() -> Self {
        Glow2d { intensity: 1.0 }
    }
}

/// A sprite's normal map: an image laid out like the sprite's (frame for frame on a sheet).
#[derive(Component, Reflect, Debug, Clone, PartialEq, Default)]
#[reflect(Component, Default)]
pub struct NormalMap2d {
    pub image: Handle<Image>,
    /// How much it shapes the light: 0 not at all, 1 fully.
    pub strength: f32,
}

/// Layers only the glow and normal cameras see.
const GLOW_LAYER: usize = 29;
const NORMAL_LAYER: usize = 28;

#[derive(ShaderType, Clone, Copy, Default, Debug)]
pub(crate) struct LightUniform {
    pub position: Vec4,
    pub color: Vec4,
    pub cone: Vec4,
    pub flags: Vec4,
}

#[derive(ShaderType, Clone, Copy, Default, Debug)]
pub(crate) struct OccluderUniform {
    pub a: Vec4,
    pub b: Vec4,
}

/// The lights and shapes this frame (to the render world).
#[derive(Resource, ExtractResource, Clone, Default)]
#[extract_app(RenderApp)]
pub(crate) struct Scene2d {
    pub lights: Vec<(LightUniform, Vec2, f32)>,
    pub occluders: Vec<OccluderUniform>,
}

/// How many shapes cast shadows this frame (for `z3d light`).
#[derive(Resource, Default)]
pub struct Scene2dInfo {
    pub occluders: usize,
    pub lights: usize,
}

/// A lit camera's settings and the images its helper cameras draw (to the render world).
#[derive(Component, ExtractComponent, Clone)]
#[extract_app(RenderApp)]
pub(crate) struct LitView {
    pub ambient: Vec4,
    pub show_light_map: bool,
    pub resolution: f32,
    pub max_lights: u32,
    pub glow: Option<Handle<Image>>,
    pub normals: Option<Handle<Image>>,
}

/// A lit camera's helper cameras: one draws glowing sprites, one normal maps.
#[derive(Component)]
struct Helpers {
    glow: Entity,
    normals: Entity,
    glow_image: Handle<Image>,
    normal_image: Handle<Image>,
    size: UVec2,
}

/// A sprite's copies, drawn by the helper cameras.
#[derive(Component)]
struct Twins {
    glow: Option<Entity>,
    normals: Option<Entity>,
}

#[derive(Component)]
struct Twin;

pub struct Lighting2dPlugin;

impl Plugin for Lighting2dPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<(Lighting2d, Light2d, Occluder2d, NoShadow2d, Glow2d, NormalMap2d)>()
            .init_resource::<Scene2d>()
            .init_resource::<Scene2dInfo>()
            .add_systems(PostUpdate, (gather, (helper_cameras, twins).chain()).after(TransformSystems::Propagate));
        render::build(app);
    }

    fn finish(&self, app: &mut App) {
        render::finish(app);
    }
}

/// Every light and shadow shape this frame, in world space.
#[allow(clippy::type_complexity)]
fn gather(
    mut scene: ResMut<Scene2d>,
    mut info: ResMut<Scene2dInfo>,
    presets: Option<Res<crate::render::RenderPresets>>,
    lights: Query<(&Light2d, &GlobalTransform, Option<&InheritedVisibility>)>,
    colliders: Query<(&Collider, &GlobalTransform), Without<NoShadow2d>>,
    occluders: Query<(&Occluder2d, &GlobalTransform)>,
    lit_cameras: Query<(), With<Lighting2d>>,
) {
    // Without a lit camera nothing draws 2D light: skip the work (a 3D game can have
    // thousands of colliders).
    if lit_cameras.is_empty() {
        if !scene.lights.is_empty() || !scene.occluders.is_empty() {
            scene.lights.clear();
            scene.occluders.clear();
            info.lights = 0;
            info.occluders = 0;
        }
        return;
    }
    let max = presets.map_or(48, |p| p.settings().light_2d.max_lights) as usize;
    scene.lights.clear();
    for (light, transform, visible) in &lights {
        if visible.is_some_and(|v| !v.get()) || light.intensity <= 0.0 || light.radius <= 0.0 {
            continue;
        }
        let at = transform.translation().truncate();
        let (_, rotation, _) = transform.to_scale_rotation_translation();
        let turn = rotation.to_euler(EulerRot::ZYX).0 + light.angle.to_radians();
        let half = (light.cone.clamp(0.0, 360.0) / 2.0).to_radians();
        let all_round = light.cone >= 359.9;
        let soft_edge = (half * 0.15).max(0.02);
        let color = light.color.to_linear();
        let height = if light.height > 0.0 { light.height } else { light.radius * 0.2 };
        let uniform = LightUniform {
            position: Vec4::new(at.x, at.y, height, light.radius),
            color: Vec4::new(color.red * light.intensity, color.green * light.intensity, color.blue * light.intensity, light.falloff.max(0.1)),
            cone: if all_round { Vec4::new(1.0, 0.0, 1.0, -2.0) } else { Vec4::new(turn.cos(), turn.sin(), (half - soft_edge).max(0.0).cos(), half.cos()) },
            flags: Vec4::new(if light.shadows { 1.0 } else { 0.0 }, light.softness, 0.0, 0.0),
        };
        scene.lights.push((uniform, at, light.intensity * light.radius));
    }
    // The brightest first; the map takes the first `max` near each camera (see render).
    scene.lights.sort_by(|a, b| b.2.total_cmp(&a.2));
    scene.lights.truncate(max.min(64) * 4);

    scene.occluders.clear();
    let push = |o: OccluderUniform, out: &mut Vec<OccluderUniform>| {
        if out.len() < 256 {
            out.push(o);
        }
    };
    for (shape, transform) in &colliders {
        let (scale, rotation, at) = transform.to_scale_rotation_translation();
        let angle = rotation.to_euler(EulerRot::ZYX).0;
        let s = scale.truncate();
        let at = at.truncate();
        let o = match shape {
            Collider::Rectangle { half_size } => OccluderUniform { a: Vec4::new(0.0, at.x, at.y, angle), b: (*half_size * s).extend(0.0).extend(0.0) },
            Collider::Circle { radius } => OccluderUniform { a: Vec4::new(1.0, at.x, at.y, 0.0), b: Vec4::new(radius * s.x.max(s.y), 0.0, 0.0, 0.0) },
            Collider::Capsule2d { radius, half_length } => {
                let up = Vec2::from_angle(angle).perp() * half_length * s.y;
                OccluderUniform { a: Vec4::new(2.0, at.x - up.x, at.y - up.y, 0.0), b: Vec4::new(at.x + up.x, at.y + up.y, radius * s.x, 0.0) }
            }
            Collider::ConvexPolygon { points } => {
                // Its box (in its own space).
                let (lo, hi) = points.iter().fold((Vec2::splat(f32::MAX), Vec2::splat(f32::MIN)), |(a, b), p| (a.min(*p), b.max(*p)));
                let center = transform.transform_point(((lo + hi) / 2.0).extend(0.0)).truncate();
                OccluderUniform { a: Vec4::new(0.0, center.x, center.y, angle), b: ((hi - lo) / 2.0 * s).extend(0.0).extend(0.0) }
            }
            Collider::Polyline { points } => {
                for w in points.windows(2) {
                    let (p, q) = (transform.transform_point(w[0].extend(0.0)).truncate(), transform.transform_point(w[1].extend(0.0)).truncate());
                    push(OccluderUniform { a: Vec4::new(2.0, p.x, p.y, 0.0), b: Vec4::new(q.x, q.y, 1.0, 0.0) }, &mut scene.occluders);
                }
                continue;
            }
            _ => continue,
        };
        push(o, &mut scene.occluders);
    }
    for (shape, transform) in &occluders {
        let (scale, rotation, at) = transform.to_scale_rotation_translation();
        let angle = rotation.to_euler(EulerRot::ZYX).0;
        let s = scale.truncate();
        let at = at.truncate();
        let o = match shape {
            Occluder2d::Rectangle { half_size } => OccluderUniform { a: Vec4::new(0.0, at.x, at.y, angle), b: (*half_size * s).extend(0.0).extend(0.0) },
            Occluder2d::Circle { radius } => OccluderUniform { a: Vec4::new(1.0, at.x, at.y, 0.0), b: Vec4::new(radius * s.x.max(s.y), 0.0, 0.0, 0.0) },
            Occluder2d::Capsule { to, radius } => {
                let end = transform.transform_point(to.extend(0.0)).truncate();
                OccluderUniform { a: Vec4::new(2.0, at.x, at.y, 0.0), b: Vec4::new(end.x, end.y, radius * s.x, 0.0) }
            }
        };
        push(o, &mut scene.occluders);
    }
    info.occluders = scene.occluders.len();
    info.lights = scene.lights.len();
}

/// Lit cameras get helper cameras (for glow and normal maps) when the game has such sprites;
/// their images follow the camera's size and their projection follows its own.
#[allow(clippy::type_complexity)]
fn helper_cameras(
    mut commands: Commands,
    presets: Option<Res<crate::render::RenderPresets>>,
    mut images: ResMut<Assets<Image>>,
    mut lit: Query<(Entity, &Lighting2d, &Camera, &Projection, Option<&mut Helpers>), Without<Twin>>,
    mut helpers: Query<&mut Projection, With<Twin>>,
    glowing: Query<(), Or<(With<Glow2d>, With<NormalMap2d>)>>,
) {
    let (resolution, max_lights) = presets.map_or((0.5, 48), |p| {
        let l = p.settings().light_2d;
        (l.resolution, l.max_lights)
    });
    let wanted = !glowing.is_empty();
    for (entity, lighting, camera, projection, helper) in &mut lit {
        let size = camera.physical_target_size().unwrap_or(UVec2::new(1280, 720)).max(UVec2::ONE);
        let mut view = LitView {
            ambient: lighting.ambient.to_linear().to_vec4(),
            show_light_map: lighting.show_light_map,
            resolution,
            max_lights,
            glow: None,
            normals: None,
        };
        match helper {
            Some(mut h) if wanted => {
                if h.size != size {
                    for handle in [&h.glow_image, &h.normal_image] {
                        if let Some(mut image) = images.get_mut(handle) {
                            image.resize(Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 });
                        }
                    }
                    h.size = size;
                }
                for e in [h.glow, h.normals] {
                    if let Ok(mut p) = helpers.get_mut(e) {
                        *p = projection.clone();
                    }
                }
                view.glow = Some(h.glow_image.clone());
                view.normals = Some(h.normal_image.clone());
            }
            Some(h) => {
                commands.entity(h.glow).despawn();
                commands.entity(h.normals).despawn();
                commands.entity(entity).remove::<Helpers>();
            }
            None if wanted => {
                let make = |images: &mut Assets<Image>| images.add(Image::new_target_texture(size.x, size.y, TextureFormat::Rgba16Float, None));
                let glow_image = make(&mut images);
                let normal_image = make(&mut images);
                let helper = |image: &Handle<Image>, layer: usize, order: isize| {
                    (
                        Camera2d,
                        Camera { order, clear_color: ClearColorConfig::Custom(Color::NONE), ..default() },
                        RenderTarget::Image(image.clone().into()),
                        projection.clone(),
                        bevy::core_pipeline::tonemapping::Tonemapping::None,
                        RenderLayers::layer(layer),
                        Msaa::Off,
                        crate::render::PresetsOwnCamera,
                        Twin,
                        ChildOf(entity),
                    )
                };
                let glow = commands.spawn((helper(&glow_image, GLOW_LAYER, camera.order - 2), Name::new("z3d: glow camera"))).id();
                let normals = commands.spawn((helper(&normal_image, NORMAL_LAYER, camera.order - 1), Name::new("z3d: normal map camera"))).id();
                commands.entity(entity).insert(Helpers { glow, normals, glow_image: glow_image.clone(), normal_image: normal_image.clone(), size });
                view.glow = Some(glow_image);
                view.normals = Some(normal_image);
            }
            None => {}
        }
        commands.entity(entity).insert(view);
    }
}

/// Glowing and normal-mapped sprites get copies on the helper cameras' layers, kept like them.
/// While anything glows, every other sprite gets a black copy on the glow layer too, at its own
/// depth: a sprite in front of a glowing one hides its glow where it covers it.
#[allow(clippy::type_complexity)]
fn twins(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    sprites: Query<(Entity, Ref<Sprite>, Option<Ref<Glow2d>>, Option<Ref<NormalMap2d>>, Option<&Twins>), Without<Twin>>,
    glowing: Query<(), With<Glow2d>>,
    mut copies: Query<&mut Sprite, With<Twin>>,
    orphans: Query<(Entity, &Twins), (Without<Sprite>, Without<Mesh2d>)>,
    meshes: Query<(Entity, Ref<Mesh2d>, Option<&Twins>), (Without<Sprite>, Without<Twin>, Without<crate::particles::ParticleDrawing>)>,
    mut mesh_copies: Query<&mut Mesh2d, With<Twin>>,
    materials: Option<ResMut<Assets<ColorMaterial>>>,
    mut black: Local<Option<Handle<ColorMaterial>>>,
    mut glowed: Local<bool>,
) {
    let any_glow = !glowing.is_empty();
    let all = any_glow != *glowed;
    *glowed = any_glow;
    for (entity, sprite, glow, normal, twins) in &sprites {
        let has_twins = twins.is_some_and(|t| t.glow.is_some() || t.normals.is_some());
        let wants_twins = glow.is_some() || normal.is_some() || any_glow;
        let changed = sprite.is_changed() || glow.as_ref().is_some_and(Ref::is_changed) || normal.as_ref().is_some_and(Ref::is_changed);
        if !(all || changed || has_twins != wants_twins) {
            continue;
        }
        // Normal maps are data, not colours: read them as they are, not as sRGB.
        if let Some(n) = &normal
            && images.get(&n.image).is_some_and(|i| i.texture_descriptor.format.is_srgb())
            && let Some(mut image) = images.get_mut(&n.image)
        {
            image.texture_descriptor.format = image.texture_descriptor.format.remove_srgb_suffix();
        }
        let glow_copy = match &glow {
            Some(g) => {
                let mut s = Sprite::clone(&sprite);
                let c = sprite.color.to_linear();
                s.color = Color::LinearRgba(LinearRgba::new(c.red * g.intensity, c.green * g.intensity, c.blue * g.intensity, c.alpha));
                Some(s)
            }
            // Black, where it covers what glows behind it.
            None if any_glow => {
                let mut s = Sprite::clone(&sprite);
                s.color = Color::LinearRgba(LinearRgba::new(0.0, 0.0, 0.0, sprite.color.alpha()));
                Some(s)
            }
            None => None,
        };
        let normal_copy = normal.as_ref().map(|n| {
            let mut s = Sprite::clone(&sprite);
            s.image = n.image.clone();
            s.color = Color::LinearRgba(LinearRgba::new(1.0, 1.0, 1.0, sprite.color.alpha() * n.strength.clamp(0.0, 1.0)));
            s
        });
        let mut keep = |existing: Option<Entity>, wanted: Option<Sprite>, layer: usize| -> Option<Entity> {
            match (existing, wanted) {
                (Some(e), Some(s)) => {
                    if let Ok(mut c) = copies.get_mut(e) {
                        *c = s;
                    }
                    Some(e)
                }
                (None, Some(s)) => Some(commands.spawn((s, RenderLayers::layer(layer), Twin, ChildOf(entity), Transform::IDENTITY, Name::new("z3d: sprite copy"))).id()),
                (Some(e), None) => {
                    commands.entity(e).despawn();
                    None
                }
                (None, None) => None,
            }
        };
        let g = keep(twins.and_then(|t| t.glow), glow_copy, GLOW_LAYER);
        let n = keep(twins.and_then(|t| t.normals), normal_copy, NORMAL_LAYER);
        if g.is_some() || n.is_some() {
            commands.entity(entity).insert(Twins { glow: g, normals: n });
        } else if twins.is_some() {
            commands.entity(entity).remove::<Twins>();
        }
    }
    // 2D meshes (shapes drawn with `Mesh2d`) hide glow behind them too.
    if let Some(mut materials) = materials {
        let black = black.get_or_insert_with(|| materials.add(ColorMaterial::from(Color::BLACK))).clone();
        for (entity, mesh, twins) in &meshes {
            match (twins.and_then(|t| t.glow), any_glow) {
                (None, true) => {
                    let copy = commands.spawn((Mesh2d(mesh.0.clone()), MeshMaterial2d(black.clone()), RenderLayers::layer(GLOW_LAYER), Twin, ChildOf(entity), Transform::IDENTITY, Name::new("z3d: shape copy"))).id();
                    commands.entity(entity).insert(Twins { glow: Some(copy), normals: None });
                }
                (Some(copy), true) if mesh.is_changed() => {
                    if let Ok(mut m) = mesh_copies.get_mut(copy) {
                        m.0 = mesh.0.clone();
                    }
                }
                (Some(copy), false) => {
                    commands.entity(copy).despawn();
                    commands.entity(entity).remove::<Twins>();
                }
                _ => {}
            }
        }
    }
    for (entity, t) in &orphans {
        for e in [t.glow, t.normals].into_iter().flatten() {
            if let Ok(mut c) = commands.get_entity(e) {
                c.despawn();
            }
        }
        commands.entity(entity).remove::<Twins>();
    }
}

/// How lit a point is: the ambient of the first lit camera plus every light's reach, past the
/// shapes in the way (sharp shadows). The same sums the light map does, on the CPU.
pub fn light_at(world: &mut World, point: Vec2) -> LinearRgba {
    let ambient = world.query::<&Lighting2d>().iter(world).next().map_or(LinearRgba::BLACK, |l| l.ambient.to_linear());
    let scene = world.resource::<Scene2d>().clone();
    let distance_to = |o: &OccluderUniform, p: Vec2| -> f32 {
        let c = Vec2::new(o.a.y, o.a.z);
        match o.a.x as i32 {
            0 => {
                let r = Vec2::from_angle(-o.a.w).rotate(p - c);
                let q = r.abs() - o.b.truncate().truncate();
                q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.0)
            }
            1 => (p - c).length() - o.b.x,
            _ => {
                let b = Vec2::new(o.b.x, o.b.y);
                let (pa, ba) = (p - c, b - c);
                let h = (pa.dot(ba) / ba.length_squared().max(1e-6)).clamp(0.0, 1.0);
                (pa - ba * h).length() - o.b.z
            }
        }
    };
    // The shapes the point is inside of (a character's own collider) don't shade it; the
    // others do.
    let shading: Vec<&OccluderUniform> = scene.occluders.iter().filter(|o| distance_to(o, point) >= 0.0).collect();
    let field = |p: Vec2| -> f32 { shading.iter().fold(f32::MAX, |d, o| d.min(distance_to(o, p))) };
    let mut total = Vec3::new(ambient.red, ambient.green, ambient.blue);
    for (l, at, _) in &scene.lights {
        let to = *at - point;
        let distance = to.length();
        let radius = l.position.w;
        if distance >= radius {
            continue;
        }
        let mut amount = (1.0 - distance / radius).powf(l.color.w);
        // (Normal maps aren't counted: the probe is the light on a flat surface.)
        if l.cone.w > -1.5 {
            let along = (-to / distance.max(1e-4)).dot(Vec2::new(l.cone.x, l.cone.y));
            let (inner, outer) = (l.cone.z, l.cone.w);
            let t = ((along - outer) / (inner - outer).max(1e-4)).clamp(0.0, 1.0);
            amount *= t * t * (3.0 - 2.0 * t);
        }
        if l.flags.x > 0.5 && distance > 1e-3 {
            let dir = to / distance;
            let mut t = field(point).max(0.0) + 0.5;
            while t < distance {
                let d = field(point + dir * t);
                if d < 0.05 {
                    amount = 0.0;
                    break;
                }
                t += d.max(0.5);
            }
        }
        total += l.color.truncate() * amount;
    }
    LinearRgba::new(total.x, total.y, total.z, 1.0)
}
