//! Particles: fire, smoke, sparks, rain, magic, ... from effect files ([`def`]), in 2D and 3D.
//!
//! In a scene file: `Particles { file: "fx/torch.fx.toml" }`, or a starter effect: `Particles
//! { file: "preset:fire" }`. From code: `commands.spawn((Particles::new("preset:explosion")
//! .once(), Transform::from_translation(at)))`.
//!
//! Effects run on the CPU (the default: the same every run, every feature, tens of thousands
//! of particles) or on the GPU (`gpu = true`: millions, computed from their birth times; see
//! [`def`] for what they leave out). Together they stay within the render budget's
//! `particles.cpu` and `particles.gpu`: past it, effects emit fewer.

pub mod def;
mod render;
pub mod sim;

use std::sync::Arc;

use bevy::asset::embedded_asset;
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::NoFrustumCulling;
#[cfg(feature = "3d")]
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bevy::sprite_render::{Material2dPlugin, MeshMaterial2d};
use bevy::transform::TransformSystems;

pub use def::{EffectDef, EffectFile, PRESETS};
use def::{EffectFileLoader, Facing, Shape, SubOn, Texture};
use render::ParticleMaterial2d;
#[cfg(feature = "3d")]
use render::ParticleMaterial;
use sim::{Quads, Sim, Surface};

/// Plays a particle effect.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
#[require(ParticleStatus, Transform, Visibility)]
pub struct Particles {
    /// The effect file (`.fx.toml` in assets/), or a starter effect: `preset:fire`.
    pub file: String,
    /// Emitting (particles already out live on when it stops).
    pub playing: bool,
    /// How fast it runs: 1 is normal.
    pub speed: f32,
    /// The entity goes when the effect is done (a one-shot that doesn't loop).
    pub despawn_when_done: bool,
}

impl Default for Particles {
    fn default() -> Self {
        Particles { file: String::new(), playing: true, speed: 1.0, despawn_when_done: false }
    }
}

impl Particles {
    pub fn new(file: impl Into<String>) -> Self {
        Particles { file: file.into(), ..default() }
    }

    /// Goes when done (for one-shots spawned from code: explosions, hits).
    pub fn once(mut self) -> Self {
        self.despawn_when_done = true;
        self
    }
}

/// What an effect is doing (it sets this; changing it does nothing).
#[derive(Component, Reflect, Debug, Clone, PartialEq, Default)]
#[reflect(Component, Default)]
pub struct ParticleStatus {
    pub ready: bool,
    pub error: Option<String>,
    /// Particles alive (GPU effects: about how many).
    pub alive: u32,
    /// The most it holds at once.
    pub capacity: u32,
    /// Seconds it has run.
    pub time: f32,
    pub emitting: bool,
    pub gpu: bool,
    pub two_d: bool,
    /// The budget held it back this frame.
    pub limited: bool,
    /// Collisions so far (CPU effects with [collide]).
    pub collisions: u32,
}

/// Emits `count` particles now (CPU effects).
#[derive(EntityEvent, Debug, Clone)]
pub struct BurstParticles {
    pub entity: Entity,
    pub count: u32,
}

/// Starts an effect again from the beginning.
#[derive(EntityEvent, Debug, Clone)]
pub struct RestartParticles {
    pub entity: Entity,
}

/// The entity drawing an effect's particles.
#[derive(Component)]
pub struct ParticleDrawing;

pub(crate) struct SubRun {
    pub def: Arc<EffectDef>,
    pub on: SubOn,
    pub count: u32,
    pub sim: Sim,
    mesh: Handle<Mesh>,
    drawing: Entity,
}

#[derive(Component, Default)]
pub(crate) struct EffectRun {
    key: String,
    file: Option<Handle<EffectFile>>,
    pub def: Option<Arc<EffectDef>>,
    pub sim: Option<Sim>,
    /// Seconds run (GPU effects; CPU ones keep their own).
    pub time: f32,
    stopped_at: Option<f32>,
    mesh: Handle<Mesh>,
    material: Option<UntypedHandle>,
    drawing: Option<Entity>,
    pub subs: Vec<SubRun>,
    pending_burst: u32,
    seed: u64,
    two_d: bool,
    source_mesh: Option<Handle<Mesh>>,
    shape_mesh: Option<Handle<Mesh>>,
}

pub struct ParticlesPlugin;

impl Plugin for ParticlesPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "particles.wesl");
        #[cfg(feature = "3d")]
        app.add_plugins(MaterialPlugin::<ParticleMaterial>::default());
        app.add_plugins(Material2dPlugin::<ParticleMaterial2d>::default())
            .register_type::<(Particles, ParticleStatus)>()
            .init_asset::<EffectFile>()
            .register_asset_loader(EffectFileLoader)
            .add_systems(PostUpdate, (start_effects, prepare_effects, run_effects).chain().after(TransformSystems::Propagate))
            .add_observer(on_remove)
            .add_observer(on_burst)
            .add_observer(on_restart);
    }
}

fn on_remove(event: On<Remove<Particles>>, mut commands: Commands, runs: Query<&EffectRun>) {
    if let Ok(run) = runs.get(event.entity) {
        despawn_drawings(&mut commands, run);
    }
}

fn despawn_drawings(commands: &mut Commands, run: &EffectRun) {
    for drawing in run.drawing.iter().chain(run.subs.iter().map(|s| &s.drawing)) {
        if let Ok(mut e) = commands.get_entity(*drawing) {
            e.despawn();
        }
    }
}

fn on_burst(event: On<BurstParticles>, mut runs: Query<&mut EffectRun>) {
    if let Ok(mut run) = runs.get_mut(event.entity) {
        if run.def.as_ref().is_some_and(|d| d.gpu) {
            // The effect itself is fine and keeps playing: only this burst can't happen.
            warn!("GPU particle effects can't burst on demand: give the effect [emit] bursts, or make it a CPU effect");
        } else {
            run.pending_burst += event.count;
        }
    }
}

fn on_restart(event: On<RestartParticles>, mut runs: Query<&mut EffectRun>) {
    if let Ok(mut run) = runs.get_mut(event.entity) {
        run.time = 0.0;
        run.stopped_at = None;
        let two_d = run.two_d;
        let seed = run.seed;
        if let Some(sim) = &mut run.sim {
            let surface = sim.surface.take();
            *sim = Sim::new(seed, two_d);
            sim.surface = surface;
        }
    }
}

/// Starts (and restarts, when its file changes) each effect.
fn start_effects(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut changed_files: MessageReader<AssetEvent<EffectFile>>,
    mut effects: Query<(Entity, Ref<Particles>, Option<&mut EffectRun>, &mut ParticleStatus)>,
) {
    // Effect files changed on disk start their effects again.
    let changed: Vec<AssetId<EffectFile>> = changed_files.read().filter_map(|e| if let AssetEvent::Modified { id } = e { Some(*id) } else { None }).collect();
    for (entity, particles, run, mut status) in &mut effects {
        let file_changed = run.as_ref().and_then(|r| r.file.as_ref()).is_some_and(|h| changed.contains(&h.id()));
        if !file_changed && (!particles.is_changed() || run.as_ref().is_some_and(|r| r.key == particles.file)) {
            continue;
        }
        if let Some(run) = &run {
            despawn_drawings(&mut commands, run);
        }
        let mut new = EffectRun { key: particles.file.clone(), ..default() };
        *status = ParticleStatus::default();
        if let Some(name) = particles.file.strip_prefix("preset:") {
            match EffectDef::parse(&format!("preset = \"{name}\"")) {
                Ok(def) => new.def = Some(Arc::new(def)),
                Err(e) => status.error = Some(e),
            }
        } else if particles.file.is_empty() {
            status.error = Some("Particles needs a file (an .fx.toml), or a starter effect: \"preset:fire\"".into());
        } else {
            new.file = Some(assets.load(particles.file.clone()));
        }
        match run {
            Some(mut run) => *run = new,
            None => {
                commands.entity(entity).insert(new);
            }
        }
    }
}

/// Said for a 3D effect in a game built without 3D drawing.
const NO_3D: &str = "this effect is 3D (there's no 2D camera, or dimensions = 3), and the game is built without 3D drawing ([render] 3d = false in z3d.toml)";

/// The materials 3D effects draw with (none in games built without 3D drawing).
#[cfg(feature = "3d")]
#[derive(bevy::ecs::system::SystemParam)]
struct Materials3d<'w> {
    particles: ResMut<'w, Assets<ParticleMaterial>>,
    standard: ResMut<'w, Assets<StandardMaterial>>,
}

#[cfg(feature = "3d")]
impl Materials3d<'_> {
    /// Draws a 3D effect: its particles as camera-facing quads, or as copies of a mesh.
    fn draw(&mut self, drawing: &mut EntityCommands, def: &EffectDef, mesh: &Handle<Mesh>, seed: u64, image: Option<Handle<Image>>) -> Option<UntypedHandle> {
        if def.look.facing == Facing::Mesh {
            let material = self.standard.add(StandardMaterial { base_color: Color::WHITE, alpha_mode: if def.look.additive { AlphaMode::Add } else { AlphaMode::Blend }, ..default() });
            drawing.insert((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone()), NotShadowReceiver));
            Some(material.untyped())
        } else {
            let material = self.particles.add(ParticleMaterial { look: render::look_uniform(def, def.gpu, false), sim: render::sim_uniform(def, 0.0, 1.0, seed), image });
            drawing.insert((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone()), NotShadowCaster, NotShadowReceiver));
            Some(material.untyped())
        }
    }

    fn set_sim(&mut self, material: &UntypedHandle, sim: render::SimUniform) {
        if let Some(mut m) = self.particles.get_mut(&material.clone().typed::<ParticleMaterial>()) {
            m.sim = sim;
        }
    }

    fn draw_sub(&mut self, drawing: &mut EntityCommands, def: &EffectDef, mesh: &Handle<Mesh>) {
        let m = self.particles.add(ParticleMaterial { look: render::look_uniform(def, false, false), sim: render::SimUniform::default(), image: None });
        drawing.insert((Mesh3d(mesh.clone()), MeshMaterial3d(m), NotShadowCaster, NotShadowReceiver));
    }
}

#[cfg(not(feature = "3d"))]
#[derive(bevy::ecs::system::SystemParam)]
struct Materials3d<'w> {
    _none: std::marker::PhantomData<&'w ()>,
}

#[cfg(not(feature = "3d"))]
impl Materials3d<'_> {
    // 3D effects stop with NO_3D before anything draws them.
    fn draw(&mut self, _: &mut EntityCommands, _: &EffectDef, _: &Handle<Mesh>, _: u64, _: Option<Handle<Image>>) -> Option<UntypedHandle> {
        None
    }

    fn set_sim(&mut self, _: &UntypedHandle, _: render::SimUniform) {}

    fn draw_sub(&mut self, _: &mut EntityCommands, _: &EffectDef, _: &Handle<Mesh>) {}
}

/// Sets effects up once their files have loaded: their simulation, mesh, material and the
/// entity that draws them.
#[allow(clippy::too_many_arguments)]
fn prepare_effects(
    mut commands: Commands,
    assets: Res<AssetServer>,
    files: Res<Assets<EffectFile>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials_2d: ResMut<Assets<ParticleMaterial2d>>,
    mut materials_3d: Materials3d,
    cameras: Query<(Has<Camera2d>, Has<Camera3d>), With<Camera>>,
    random: Option<Res<crate::Random>>,
    mut effects: Query<(Entity, &mut EffectRun, &mut ParticleStatus, Option<&Name>)>,
) {
    let has_2d = cameras.iter().any(|(two, _)| two);
    let has_3d = cameras.iter().any(|(_, three)| three);
    for (entity, mut run, mut status, name) in &mut effects {
        if status.ready || status.error.is_some() {
            continue;
        }
        if run.def.is_none()
            && let Some(handle) = &run.file
        {
            if let Some(bevy::asset::LoadState::Failed(error)) = assets.get_load_state(handle) {
                status.error = Some(format!("{} didn't load: {error}", run.key));
                continue;
            }
            match files.get(handle) {
                Some(file) => run.def = Some(Arc::new(file.def.clone())),
                None => continue,
            }
        }
        let Some(def) = run.def.clone() else { continue };
        if def.dimensions.is_none() && !has_2d && !has_3d {
            continue; // no camera yet to tell 2D from 3D
        }
        let two_d = def.dimensions.map_or(has_2d && !has_3d, |d| d == 2);
        if two_d && def.look.facing == Facing::Mesh {
            status.error = Some("facing = \"mesh\" is for 3D effects".into());
            continue;
        }
        if !two_d && !cfg!(feature = "3d") {
            status.error = Some(NO_3D.into());
            continue;
        }
        // Meshes the effect needs: its shape, its particles.
        if let Shape::Mesh { file } = &def.shape {
            let handle = run.shape_mesh.get_or_insert_with(|| assets.load(file.clone())).clone();
            if let Some(bevy::asset::LoadState::Failed(e)) = assets.get_load_state(&handle) {
                status.error = Some(format!("{file} didn't load: {e}"));
                continue;
            }
            if meshes.get(&handle).is_none() {
                continue;
            }
        }
        if let Some(file) = &def.look.mesh
            && def.look.facing == Facing::Mesh
        {
            let handle = run.source_mesh.get_or_insert_with(|| assets.load(file.clone())).clone();
            if let Some(bevy::asset::LoadState::Failed(e)) = assets.get_load_state(&handle) {
                status.error = Some(format!("{file} didn't load: {e}"));
                continue;
            }
            if meshes.get(&handle).is_none() {
                continue;
            }
        }

        let base_seed = random.as_ref().map_or(0, |r| r.seed());
        let named = name.map(|n| n.to_string()).unwrap_or_else(|| run.key.clone());
        let seed = base_seed ^ named.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
        run.seed = seed;
        run.two_d = two_d;
        let image = match &def.look.texture {
            Texture::File(file) => Some(assets.load(file.clone())),
            _ => None,
        };

        // What draws it.
        let mesh = if def.gpu { meshes.add(render::gpu_mesh(render::gpu_slots(&def).2)) } else { meshes.add(render::empty_mesh()) };
        let mut drawing = commands.spawn((Name::new(format!("z3d: particles of {named}")), ParticleDrawing, Transform::IDENTITY, Visibility::default()));
        if two_d {
            let material = materials_2d.add(ParticleMaterial2d { look: render::look_uniform(&def, def.gpu, true), sim: render::sim_uniform(&def, 0.0, 1.0, seed), image: image.clone() });
            drawing.insert((Mesh2d(mesh.clone()), MeshMaterial2d(material.clone())));
            run.material = Some(material.untyped());
        } else {
            run.material = materials_3d.draw(&mut drawing, &def, &mesh, seed, image.clone());
        }
        if def.gpu {
            drawing.insert(NoFrustumCulling);
        }
        // GPU and local effects move with the entity; CPU world ones are drawn where they are.
        if def.gpu || !def.world_space {
            drawing.insert(ChildOf(entity));
        }
        run.drawing = Some(drawing.id());
        run.mesh = mesh;

        if !def.gpu {
            let mut s = Sim::new(seed, two_d);
            if let Some(handle) = &run.shape_mesh {
                s.surface = meshes.get(handle).and_then(Surface::from_mesh);
            }
            run.sim = Some(s);
        }
        // Sub-effects: each its own CPU simulation, drawn in the world.
        let mut subs = Vec::new();
        for (i, sub) in def.subs.iter().enumerate() {
            let Some(sub_def) = sub.def.clone() else { continue };
            let sub_def = Arc::new(*sub_def);
            let sub_mesh = meshes.add(render::empty_mesh());
            let mut e = commands.spawn((Name::new(format!("z3d: particles of {named} ({})", sub.effect)), ParticleDrawing, Transform::IDENTITY, Visibility::default()));
            if two_d {
                let m = materials_2d.add(ParticleMaterial2d { look: render::look_uniform(&sub_def, false, true), sim: render::SimUniform::default(), image: None });
                e.insert((Mesh2d(sub_mesh.clone()), MeshMaterial2d(m)));
            } else {
                materials_3d.draw_sub(&mut e, &sub_def, &sub_mesh);
            }
            let sub_texture = if let Texture::File(f) = &sub_def.look.texture { Some(f.clone()) } else { None };
            if sub_texture.is_some() {
                status.error = Some(format!("[[sub]] {}: a sub-effect's texture is one of the drawn ones (circle, spark, ...)", sub.effect));
            }
            subs.push(SubRun { def: sub_def, on: sub.on, count: sub.count, sim: Sim::new(seed.wrapping_add(i as u64 + 1), two_d), mesh: sub_mesh, drawing: e.id() });
        }
        run.subs = subs;
        status.ready = status.error.is_none();
        status.gpu = def.gpu;
        status.two_d = two_d;
        status.capacity = if def.gpu { render::gpu_slots(&def).2 } else { def.capacity() + run.subs.iter().map(|s| s.def.capacity()).sum::<u32>() };
    }
}

/// Runs every effect for the frame, within the budget.
#[allow(clippy::too_many_arguments)]
fn run_effects(
    mut commands: Commands,
    time: Res<Time>,
    presets: Option<Res<crate::render::RenderPresets>>,
    mut effects: Query<(Entity, &Particles, &mut EffectRun, &mut ParticleStatus, &GlobalTransform)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials_3d: Materials3d,
    mut materials_2d: ResMut<Assets<ParticleMaterial2d>>,
    mut drawings: Query<&mut Transform, With<ParticleDrawing>>,
    physics: z3d_physics::Physics,
) {
    let (cpu_budget, gpu_budget) = presets.map_or((100_000, 2_000_000), |p| {
        let b = p.settings().particles;
        (b.cpu, b.gpu)
    });
    let dt = time.delta_secs();
    // How many there are now, against the budget.
    let mut cpu_alive: u32 = effects.iter().map(|(_, _, r, ..)| r.sim.as_ref().map_or(0, |s| s.particles.len() as u32) + r.subs.iter().map(|s| s.sim.particles.len() as u32).sum::<u32>()).sum();
    let gpu_total: u32 = effects.iter().filter(|(_, _, r, s, _)| s.ready && r.def.as_ref().is_some_and(|d| d.gpu)).map(|(.., s, _)| s.capacity).sum();
    let gpu_share = if gpu_total > gpu_budget { gpu_budget as f32 / gpu_total as f32 } else { 1.0 };
    let filter = z3d_physics::PhysicsFilter::default();

    for (entity, particles, mut run, mut status, transform) in &mut effects {
        if !status.ready {
            continue;
        }
        let run = &mut *run;
        let Some(def) = run.def.clone() else { continue };
        let step = dt * particles.speed.max(0.0);
        if def.gpu {
            run.time += step;
            // Stopping ends its emission where it is; particles out finish their lives.
            match (particles.playing, run.stopped_at) {
                (false, None) => run.stopped_at = Some(run.time),
                (true, Some(_)) => {
                    run.stopped_at = None;
                    run.time = 0.0;
                }
                _ => {}
            }
            let mut live = (*def).clone();
            if let Some(at) = run.stopped_at {
                live.duration = (at - def.delay).max(0.0);
                live.looping = false;
            }
            let uniform = render::sim_uniform(&live, run.time, gpu_share, run.seed);
            if let Some(material) = &run.material {
                if run.two_d {
                    if let Some(mut m) = materials_2d.get_mut(&material.clone().typed::<ParticleMaterial2d>()) {
                        m.sim = uniform;
                    }
                } else {
                    materials_3d.set_sim(material, uniform);
                }
            }
            let emitting_until = if live.duration > 0.0 && !live.looping { live.delay + live.duration } else { f32::MAX };
            status.time = run.time;
            status.emitting = run.time >= def.delay && run.time < emitting_until;
            let lifetime = (def.lifetime.0 + def.lifetime.1) * 0.5;
            let steady = (def.rate * lifetime).min(status.capacity as f32);
            status.alive = if status.emitting || run.time < emitting_until + def.lifetime.1 { (steady * gpu_share) as u32 } else { 0 };
            status.limited = gpu_share < 1.0;
            if particles.despawn_when_done && run.time > emitting_until + def.lifetime.1 {
                commands.entity(entity).despawn();
            }
            continue;
        }

        let Some(sim) = run.sim.as_mut() else { continue };
        let room = cpu_budget.saturating_sub(cpu_alive);
        // Prewarm: as if it had run for its particles' lifetime already.
        if def.prewarm && sim.time == 0.0 {
            let steps = (def.lifetime.1 * 30.0).ceil() as usize;
            for _ in 0..steps {
                sim.step(&def, 1.0 / 30.0, transform, room, particles.playing, &mut |_, _| None);
            }
        }
        let before = sim.particles.len() as u32;
        let mut collide = |from: Vec3, to: Vec3| {
            let d = to - from;
            let length = d.length();
            let dir = Dir3::new(d).ok()?;
            physics.cast_ray(from, dir, length, &filter).map(|h| (h.point, h.normal))
        };
        let (emitted, wanted) = sim.step(&def, step, transform, room, particles.playing, &mut collide);
        if run.pending_burst > 0 {
            let n = run.pending_burst;
            run.pending_burst = 0;
            let room = cpu_budget.saturating_sub(cpu_alive + sim.particles.len() as u32);
            for _ in 0..n.min(room) {
                sim.spawn(&def, transform, Vec3::ZERO);
            }
        }
        cpu_alive = cpu_alive.saturating_sub(before) + sim.particles.len() as u32;
        status.limited = emitted < wanted;
        let happenings = std::mem::take(&mut sim.happenings);
        status.collisions += happenings.iter().filter(|h| h.on == SubOn::Collide).count() as u32;

        // Sub-effects where things happened.
        for sub in &mut run.subs {
            for h in happenings.iter().filter(|h| h.on == sub.on) {
                let room = cpu_budget.saturating_sub(cpu_alive);
                cpu_alive += sub.sim.burst_at(&sub.def, h.at, sub.count, room);
            }
            let before = sub.sim.particles.len() as u32;
            sub.sim.step(&sub.def, step, &GlobalTransform::IDENTITY, 0, false, &mut |_, _| None);
            sub.sim.happenings.clear();
            cpu_alive = cpu_alive.saturating_sub(before) + sub.sim.particles.len() as u32;
            draw(&mut meshes, &sub.mesh, &sub.def, &sub.sim, None, &mut commands, sub.drawing);
        }

        status.time = sim.time;
        status.emitting = particles.playing && sim.emitting(&def);
        status.alive = sim.particles.len() as u32 + run.subs.iter().map(|s| s.sim.particles.len() as u32).sum::<u32>();
        let source = run.source_mesh.clone();
        draw(&mut meshes, &run.mesh, &def, sim, source.as_ref(), &mut commands, run.drawing.unwrap_or(Entity::PLACEHOLDER));
        // 2D drawings sit at the entity's depth.
        if run.two_d
            && def.world_space
            && let Some(drawing) = run.drawing
            && let Ok(mut t) = drawings.get_mut(drawing)
        {
            t.translation.z = transform.translation().z;
        }
        if particles.despawn_when_done && sim.finished(&def) && run.subs.iter().all(|s| s.sim.particles.is_empty()) {
            commands.entity(entity).despawn();
        }
    }
}

/// Puts a CPU simulation's particles in its mesh, with bounds for culling.
fn draw(meshes: &mut Assets<Mesh>, handle: &Handle<Mesh>, def: &EffectDef, sim: &Sim, source: Option<&Handle<Mesh>>, commands: &mut Commands, drawing: Entity) {
    if def.look.facing == Facing::Mesh {
        let Some(built) = source.and_then(|s| meshes.get(s)).and_then(|m| sim::mesh_particles(def, &sim.particles, m)) else { return };
        let _ = meshes.insert(handle, built);
        if let Ok(mut e) = commands.get_entity(drawing) {
            e.insert(NoFrustumCulling);
        }
        return;
    }
    let quads = Quads::build(def, &sim.particles);
    let aabb = Aabb::from_min_max(quads.min, quads.max);
    if let Some(mut mesh) = meshes.get_mut(handle) {
        render::write(&mut mesh, quads);
    }
    if let Ok(mut e) = commands.get_entity(drawing) {
        e.insert(aabb);
    }
}
