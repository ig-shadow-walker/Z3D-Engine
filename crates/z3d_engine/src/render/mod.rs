//! The game's look and quality on its cameras: the render presets of `z3d.toml`'s `[render]`
//! (see [`z3d_presets`]) turned into Bevy's camera components and settings, the look's image
//! effects ([`effects`]) and its surface lighting (`surface`).
//!
//! [`RenderPresets`] holds the game's settings, the level it runs at, and changes made while
//! it runs. Change it (from game code, an agent, or a graphics menu) and every camera follows:
//!
//! ```ignore
//! fn softer_shadows(mut presets: ResMut<RenderPresets>) {
//!     presets.set("shadows.filtering", "soft").unwrap();
//! }
//!
//! fn flashback(mut presets: ResMut<RenderPresets>) {
//!     // A look of the game's own (assets/looks/memory.look.toml) or a built-in one.
//!     presets.switch_look("memory");
//! }
//! ```

use std::collections::HashSet;

use bevy::anti_alias::fxaa::Fxaa;
use bevy::anti_alias::smaa::Smaa;
use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::camera::Hdr;
use bevy::core_pipeline::prepass::MotionVectorPrepass;
#[cfg(feature = "3d")]
use bevy::core_pipeline::prepass::{DepthPrepass, NormalPrepass};
#[cfg(feature = "3d")]
use bevy::light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, PointLightShadowMap, ShadowFilteringMethod};
#[cfg(feature = "3d")]
use bevy::pbr::{ContactShadows, ScreenSpaceAmbientOcclusion, ScreenSpaceAmbientOcclusionQualityLevel};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::view::{DebandDither, Tonemapping};
use bevy::window::{PresentMode, PrimaryWindow};
use z3d_presets::{AntiAliasing, Level, Platform, RenderConfig, Resolved};
#[cfg(feature = "3d")]
use z3d_presets::{Quality, ShadowFiltering};

mod adjust;
mod canvas;
mod cpu;
pub mod effects;
pub mod looks;
mod pace;
#[cfg(feature = "raytraced")]
mod raytraced;
#[cfg(feature = "3d")]
mod surface;
#[cfg(feature = "3d")]
pub mod sky;
#[cfg(feature = "3d")]
pub mod textures;
pub use adjust::{Adjustment, HoldQuality, level_for};
pub use cpu::FrameCpu;
pub use canvas::RenderScale;
pub use effects::{EffectPass, EffectValue, EffectValues, LookEffects};
pub use looks::{LookFiles, LookText};
pub use pace::{DisplayRate, goal as pace_goal};
#[cfg(feature = "3d")]
pub use surface::{LookMaterial, LookSurface, ShadedOf, SurfaceUniform};

/// The game's render settings, the level it runs at, and changes made while it runs.
#[derive(Resource, Debug, Clone)]
pub struct RenderPresets {
    config: RenderConfig,
    /// The highest level this platform's games use.
    budget: Level,
    level: Level,
    /// Changes made while running, on top of everything else.
    runtime: toml::Table,
    resolved: Resolved,
    /// A look asked for while running, until its file is read.
    pending: Option<String>,
}

impl RenderPresets {
    pub fn new(config: RenderConfig) -> Self {
        let budget = config.budget(Platform::current());
        // A level the game pins (no higher than the budget), else the budget until the device
        // is measured.
        let level = config.level.map_or(budget, |pinned| pinned.min(budget));
        let resolved = config.resolve(level, &toml::Table::new()).expect("z3d.toml's [render] is checked when it's read");
        RenderPresets { config, budget, level, runtime: toml::Table::new(), resolved, pending: None }
    }

    /// The level z3d.toml pins the game at (`level = "high"`), if it does.
    pub fn pinned_level(&self) -> Option<Level> {
        self.config.level
    }

    /// The look's name (`look = "..."`): a built-in look or one of the game's files.
    pub fn look_name(&self) -> &str {
        &self.config.look
    }

    /// What the look is called for people (its file's `name`).
    pub fn look_title(&self) -> &str {
        self.config.look_def().map_or(self.config.look.as_str(), |l| l.title())
    }

    /// The look's definition and the looks it builds on, the first base first (empty until
    /// a game's own look file is read).
    pub fn look_chain(&self) -> &[z3d_presets::LookDef] {
        self.config.look_chain()
    }

    /// Whether the look's file is read (a built-in look always is).
    pub fn has_look(&self) -> bool {
        self.config.has_look()
    }

    /// 2 for a 2D look, else 3.
    pub fn dimensions(&self) -> u8 {
        self.config.dimensions()
    }

    /// Switches to another look while the game runs: a built-in one, or the game's own
    /// (`assets/looks/<name>.look.toml`), keeping the game's own settings and changes made
    /// while running. It happens once the look's file is read (usually the next frame):
    /// [`RenderPresets::pending_look`] says it's coming. If it can't (no such file, a mistake
    /// in it), the log says why and the look stays as it was.
    pub fn switch_look(&mut self, look: &str) {
        if look == self.config.look && self.pending.is_none() {
            return;
        }
        self.pending = Some(look.to_string());
    }

    /// The look asked for with [`RenderPresets::switch_look`], until it's in use.
    pub fn pending_look(&self) -> Option<&str> {
        self.pending.as_deref()
    }

    /// Switches to the look asked for, now that its files are read.
    pub(crate) fn finish_switch(&mut self, looks: &z3d_presets::Looks) -> Result<(), String> {
        let Some(look) = self.pending.take() else { return Ok(()) };
        let mut config = self.config.clone();
        config.switch_look(&look, looks)?;
        let resolved = config.resolve(self.level, &self.runtime)?;
        self.config = config;
        self.resolved = resolved;
        Ok(())
    }

    /// The look's files were read (or read again after a change): takes them in.
    pub(crate) fn use_looks(&mut self, looks: &z3d_presets::Looks) -> Result<(), String> {
        let mut config = self.config.clone();
        config.use_looks(looks)?;
        let resolved = config.resolve(self.level, &self.runtime)?;
        self.config = config;
        self.resolved = resolved;
        Ok(())
    }

    pub fn budget(&self) -> Level {
        self.budget
    }

    pub fn level(&self) -> Level {
        self.level
    }

    /// The settings in effect, and where each came from.
    pub fn resolved(&self) -> &Resolved {
        &self.resolved
    }

    pub fn settings(&self) -> &z3d_presets::RenderSettings {
        &self.resolved.settings
    }

    /// Whether raytracing is built into the game: the engine's `raytraced` feature, which z3d
    /// turns on when z3d.toml or one of the game's looks turns raytracing on at some level.
    pub fn raytracing_built(&self) -> bool {
        cfg!(feature = "raytraced")
    }

    /// Changes made while running.
    pub fn runtime_changes(&self) -> &toml::Table {
        &self.runtime
    }

    /// Runs at `level` (no higher than the budget). Returns the level it now runs at.
    pub fn set_level(&mut self, level: Level) -> Level {
        let level = level.min(self.budget);
        if level != self.level {
            self.level = level;
            self.resolve();
        }
        self.level
    }

    /// Changes one setting (such as `shadows.map_size`) while running, with its value written
    /// as in `z3d.toml`. The change is refused, and nothing changes, if the value doesn't fit.
    pub fn set(&mut self, path: &str, value: &str) -> Result<(), String> {
        if path == "look" {
            return Err("the look switches with switch_look (`z3d look use <name>`), not as a setting".into());
        }
        if path == "budgets" {
            return Err(format!("`{path}` is set in z3d.toml, not while running"));
        }
        let mut runtime = self.runtime.clone();
        z3d_presets::set_path(&mut runtime, path, z3d_presets::parse_value(value));
        let resolved = self.config.resolve(self.level, &runtime)?;
        // Raytracing is built in only when one of the game's looks or z3d.toml turns it on;
        // without that, turning it on here would show it on while nothing raytraces.
        if resolved.settings.raytracing && !self.resolved.settings.raytracing && !self.raytracing_built() {
            return Err("this game is built without raytracing: write raytracing = true in z3d.toml's [render] \
                        (or the look's file; z3d rebuilds the game with it)"
                .into());
        }
        // An effect's or surface shader's values may not be written anywhere yet (they have
        // defaults in the shader); a wrong one shows when the shader takes it.
        let open = path.starts_with("effect.") || path.starts_with("surface.");
        if !open && !resolved.sources.keys().any(|p| p == path || p.starts_with(&format!("{path}."))) {
            return Err(format!("there's no setting `{path}`"));
        }
        self.runtime = runtime;
        self.resolved = resolved;
        Ok(())
    }

    /// Drops a change made while running, back to the presets' and z3d.toml's value. Returns
    /// whether there was one.
    pub fn reset(&mut self, path: &str) -> bool {
        let removed = z3d_presets::remove_path(&mut self.runtime, path);
        if removed {
            self.resolve();
        }
        removed
    }

    fn resolve(&mut self) {
        // Settings changed while running were checked when made, and levels don't make them
        // wrong, but a level's own values could in principle: keep the last good settings.
        match self.config.resolve(self.level, &self.runtime) {
            Ok(resolved) => self.resolved = resolved,
            Err(problem) => warn!("Render settings at the {} level: {problem}", self.level.key()),
        }
    }
}

/// Puts the render presets on the game's cameras, lights and window.
pub struct RenderPresetsPlugin {
    pub config: RenderConfig,
    /// Whether the runtime adjustment runs (not without a window).
    pub adjust: bool,
}

impl Plugin for RenderPresetsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RaytracingSupport>();
        // Raytracing is a setting any look can turn on; the feature builds it in.
        #[cfg(feature = "raytraced")]
        app.add_plugins(raytraced::RaytracedPlugin);
        #[cfg(not(feature = "raytraced"))]
        if self.config.has_look() && self.config.resolve(Level::High, &toml::Table::new()).is_ok_and(|r| r.settings.raytracing) {
            warn!("The {} look raytraces, which needs z3d_engine's `raytraced` feature (z3d turns it on from the game's looks); the game draws without it.", self.config.look);
        }
        #[cfg(feature = "3d")]
        app.add_plugins((surface::SurfacePlugin, textures::TexturesPlugin, sky::SkyPlugin));
        #[cfg(not(feature = "3d"))]
        if self.config.has_look() && self.config.dimensions() == 3 {
            warn!("The {} look draws in 3D, which this game is built without ([render] 3d = false in z3d.toml).", self.config.look);
        }
        // A look that doesn't draw raytraced lighting (2D, or its own surface lighting) draws
        // without it, and says so.
        if self.config.has_look() && self.config.raytracing_asked() && !self.config.look_raytraces() {
            warn!(
                "raytracing = true, but the {} look doesn't draw raytraced lighting (3D looks with standard lighting, such as \
                 realistic, do): the game draws without raytracing.",
                self.config.look
            );
        }
        app.insert_resource(RenderPresets::new(self.config.clone()))
            .add_plugins((
                looks::LookFilesPlugin,
                canvas::CanvasPlugin,
                effects::EffectsPlugin,
                pace::PacePlugin,
                adjust::AdjustPlugin { enabled: self.adjust },
                cpu::CpuTimesPlugin,
            ))
            .add_systems(PostUpdate, (apply_to_cameras, apply_to_window, keep_texture_sampling).before(TransformSystems::Propagate));
        #[cfg(feature = "3d")]
        app.add_systems(PostUpdate, apply_to_lights.before(TransformSystems::Propagate)).add_systems(
            PostUpdate,
            budget_light_shadows
                .after(TransformSystems::Propagate)
                .before(bevy::light::SimulationLightSystems::CheckLightVisibility),
        );
    }
}

/// Whether this GPU can raytrace (for `raytracing = true`; false in games built without it).
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct RaytracingSupport(pub bool);

/// Our own cameras (the pixel look's canvas), which the presets leave alone.
#[derive(Component)]
pub struct PresetsOwnCamera;

pub(crate) type GameCamera = (With<Camera>, Without<PresetsOwnCamera>);

#[allow(clippy::type_complexity)]
fn apply_to_cameras(
    mut commands: Commands,
    presets: Res<RenderPresets>,
    cameras: Query<(Entity, Has<Camera3d>, Has<effects::EffectsReadDepth>), GameCamera>,
    new_cameras: Query<(), (Added<Camera>, Without<PresetsOwnCamera>)>,
    support: Res<RaytracingSupport>,
    mut warned: Local<HashSet<&'static str>>,
) {
    if !presets.is_changed() && !support.is_changed() && new_cameras.is_empty() {
        return;
    }
    let s = presets.settings();
    let raytraced = support.0 && s.raytracing;
    let mut warn_once = |key: &'static str, message: &str| {
        if warned.insert(key) {
            warn!("{message}");
        }
    };
    for (entity, is_3d, effects_read_depth) in &cameras {
        let mut camera = commands.entity(entity);
        let msaa = match s.anti_aliasing {
            AntiAliasing::Msaa2 => Msaa::Sample2,
            AntiAliasing::Msaa4 => Msaa::Sample4,
            AntiAliasing::Msaa8 => Msaa::Sample8,
            _ => Msaa::Off,
        };
        let msaa = if raytraced && is_3d && msaa != Msaa::Off {
            warn_once("rt-msaa", "raytraced lighting doesn't work with MSAA anti-aliasing; the game draws without MSAA (pick another anti_aliasing).");
            Msaa::Off
        } else {
            msaa
        };
        camera.insert(msaa);
        match s.anti_aliasing {
            AntiAliasing::Fxaa => {
                camera.insert(Fxaa::default());
            }
            _ => {
                camera.try_remove::<Fxaa>();
            }
        }
        match s.anti_aliasing {
            AntiAliasing::Smaa => {
                camera.insert(Smaa::default());
            }
            _ => {
                camera.try_remove::<Smaa>();
            }
        }
        // Temporal anti-aliasing is 3D only; 2D cameras get FXAA instead.
        let taa = s.anti_aliasing == AntiAliasing::Taa;
        if taa && is_3d {
            camera.insert(TemporalAntiAliasing::default());
        } else {
            camera.try_remove::<(TemporalAntiAliasing, bevy::render::camera::TemporalJitter, bevy::render::camera::MipBias, MotionVectorPrepass)>();
            if taa {
                camera.insert(Fxaa::default());
            }
        }

        camera.insert(match s.tonemapping {
            z3d_presets::Tonemapping::None => Tonemapping::None,
            z3d_presets::Tonemapping::Agx => Tonemapping::AgX,
            z3d_presets::Tonemapping::TonyMcMapface => Tonemapping::TonyMcMapface,
            z3d_presets::Tonemapping::Aces => Tonemapping::AcesFitted,
            z3d_presets::Tonemapping::Reinhard => Tonemapping::Reinhard,
            z3d_presets::Tonemapping::KhronosNeutral => Tonemapping::KhronosPbrNeutral,
            z3d_presets::Tonemapping::BlenderFilmic => Tonemapping::BlenderFilmic,
        });
        // Dithering happens in the tonemapping pass: without one it does nothing (and pixel
        // art wants flat colors anyway).
        camera.insert(if s.tonemapping == z3d_presets::Tonemapping::None { DebandDither::Disabled } else { DebandDither::Enabled });
        if s.hdr {
            camera.insert(Hdr);
        } else {
            camera.try_remove::<Hdr>();
        }
        if s.bloom > 0.0 {
            if !s.hdr {
                warn_once("bloom", "bloom needs hdr = true; the game draws without bloom.");
                camera.try_remove::<Bloom>();
            } else {
                camera.insert(Bloom { intensity: s.bloom, ..Bloom::NATURAL });
            }
        } else {
            camera.try_remove::<Bloom>();
        }

        // The rest is 3D: ambient occlusion, shadows.
        #[cfg(feature = "3d")]
        if is_3d {
            apply_3d(&mut camera, s, msaa, raytraced, taa, effects_read_depth, &mut warn_once);
        }
        #[cfg(not(feature = "3d"))]
        let _ = effects_read_depth;
    }
}

/// The settings only 3D cameras have.
#[cfg(feature = "3d")]
fn apply_3d(
    camera: &mut EntityCommands,
    s: &z3d_presets::RenderSettings,
    msaa: Msaa,
    raytraced: bool,
    taa: bool,
    effects_read_depth: bool,
    warn_once: &mut impl FnMut(&'static str, &str),
) {
    {
        let is_3d = true;
        #[cfg(feature = "raytraced")]
        raytraced::apply_to_camera(camera, raytraced);
        // Image effects that read depth keep the prepasses (effects.rs puts them on).
        let outline = effects_read_depth;
        // Raytraced lighting has its own shading of corners and its own shadows.
        let ambient = s.ambient_occlusion != Quality::Off && !raytraced;
        let ambient = if ambient && msaa != Msaa::Off {
            warn_once("ao", "ambient_occlusion doesn't work with MSAA anti-aliasing; the game draws without it (pick another anti_aliasing to have both).");
            false
        } else {
            ambient
        };
        if ambient {
            let quality_level = match s.ambient_occlusion {
                Quality::Low => ScreenSpaceAmbientOcclusionQualityLevel::Low,
                Quality::Medium => ScreenSpaceAmbientOcclusionQualityLevel::Medium,
                Quality::Ultra => ScreenSpaceAmbientOcclusionQualityLevel::Ultra,
                _ => ScreenSpaceAmbientOcclusionQualityLevel::High,
            };
            camera.insert(ScreenSpaceAmbientOcclusion { quality_level, ..default() });
        } else {
            camera.try_remove::<ScreenSpaceAmbientOcclusion>();
        }
        let contact = s.shadows.enabled && s.shadows.contact && !raytraced;
        if contact {
            camera.insert(ContactShadows::default());
        } else {
            camera.try_remove::<ContactShadows>();
        }
        if !ambient && !contact && !outline && !raytraced && !(taa && is_3d) {
            camera.try_remove::<DepthPrepass>();
        }
        if !ambient && !outline {
            camera.try_remove::<NormalPrepass>();
        }
        camera.insert(match s.shadows.filtering {
            ShadowFiltering::Hard => ShadowFilteringMethod::Hardware2x2,
            ShadowFiltering::Soft => ShadowFilteringMethod::Gaussian,
            ShadowFiltering::Temporal => ShadowFilteringMethod::Temporal,
        });
    }
}

/// Whether a light cast shadows before the presets turned them off, so it can again.
#[cfg(feature = "3d")]
#[derive(Component)]
struct ShadowsWanted(bool);

#[cfg(feature = "3d")]
#[allow(clippy::type_complexity)]
fn apply_to_lights(
    mut commands: Commands,
    presets: Res<RenderPresets>,
    (mut directional, mut point): (ResMut<DirectionalLightShadowMap>, ResMut<PointLightShadowMap>),
    mut suns: Query<(Entity, &mut DirectionalLight, Option<&ShadowsWanted>)>,
    mut points: Query<(Entity, &mut PointLight, Option<&ShadowsWanted>), Without<DirectionalLight>>,
    mut spots: Query<(Entity, &mut SpotLight, Option<&ShadowsWanted>), (Without<DirectionalLight>, Without<PointLight>)>,
    support: Res<RaytracingSupport>,
) {
    // Every light when the settings change; otherwise only new ones.
    let all = presets.is_changed() || support.is_changed();
    let shadows = &presets.settings().shadows;
    // Raytraced lighting casts its own shadows: no shadow maps.
    let shadow_maps = shadows.enabled && !(support.0 && presets.settings().raytracing);
    if all && directional.size != shadows.map_size as usize {
        directional.size = shadows.map_size as usize;
    }
    let point_size = (shadows.map_size / 2).max(256) as usize;
    if point.size != point_size {
        point.size = point_size;
    }
    // Each light keeps its own choice to cast shadows; the presets can only turn them off.
    // Returns the choice to remember, the first time.
    let decide = |cast: &mut bool, wanted: Option<&ShadowsWanted>| {
        let wants = wanted.map_or(*cast, |w| w.0);
        let now = wants && shadow_maps;
        if *cast != now {
            *cast = now;
        }
        wanted.is_none().then_some(ShadowsWanted(wants))
    };
    for (entity, mut light, wanted) in &mut suns {
        if !all && !light.is_added() {
            continue;
        }
        let remember = decide(&mut light.shadow_maps_enabled, wanted);
        let config = CascadeShadowConfigBuilder { num_cascades: shadows.cascades as usize, maximum_distance: shadows.distance, ..default() }.build();
        let mut sun = commands.entity(entity);
        sun.insert(config);
        if let Some(remember) = remember {
            sun.insert(remember);
        }
    }
    for (entity, mut light, wanted) in &mut points {
        if !all && !light.is_added() {
            continue;
        }
        if let Some(remember) = decide(&mut light.shadow_maps_enabled, wanted) {
            commands.entity(entity).insert(remember);
        }
    }
    for (entity, mut light, wanted) in &mut spots {
        if !all && !light.is_added() {
            continue;
        }
        if let Some(remember) = decide(&mut light.shadow_maps_enabled, wanted) {
            commands.entity(entity).insert(remember);
        }
    }
}

/// Gives shadows to the `shadows.max_lights` point and spot lights nearest the camera
/// (counting from the edge of each light's range) that want them; the others light the
/// scene without. Each shadowed point light draws the scene six times, so dozens of them
/// would take most of each frame.
#[cfg(feature = "3d")]
#[allow(clippy::type_complexity)]
fn budget_light_shadows(
    presets: Res<RenderPresets>,
    support: Res<RaytracingSupport>,
    origins: Query<&GlobalTransform, With<bevy::camera::ShadowLodOrigin>>,
    cameras: Query<(&GlobalTransform, &Camera), With<Camera3d>>,
    mut points: Query<(Entity, &mut PointLight, &GlobalTransform, Option<&ShadowsWanted>), Without<SpotLight>>,
    mut spots: Query<(Entity, &mut SpotLight, &GlobalTransform, Option<&ShadowsWanted>), Without<PointLight>>,
    mut candidates: Local<Vec<(f32, Entity)>>,
) {
    let shadows = &presets.settings().shadows;
    // Without shadow maps, apply_to_lights has already turned them all off.
    if !shadows.enabled || (support.0 && presets.settings().raytracing) {
        return;
    }
    let max = shadows.max_lights as usize;
    let camera = origins.iter().next().or_else(|| {
        cameras.iter().filter(|(_, c)| c.is_active).max_by_key(|(_, c)| c.order).map(|(t, _)| t)
    });
    let Some(camera) = camera.map(GlobalTransform::translation) else {
        return;
    };
    // A light that wants shadows: its own choice, remembered by apply_to_lights (or, the
    // frame it appears, still in its component).
    let wants = |cast: bool, wanted: Option<&ShadowsWanted>| wanted.map_or(cast, |w| w.0);
    candidates.clear();
    for (entity, light, at, wanted) in &points {
        if wants(light.shadow_maps_enabled, wanted) {
            // Lights that have shadows now stay ahead of equally near ones, so shadows don't
            // flicker between lights at about the same distance.
            let keep = if light.shadow_maps_enabled { 0.1 * light.range } else { 0.0 };
            candidates.push((at.translation().distance(camera) - light.range - keep, entity));
        }
    }
    for (entity, light, at, wanted) in &spots {
        if wants(light.shadow_maps_enabled, wanted) {
            let keep = if light.shadow_maps_enabled { 0.1 * light.range } else { 0.0 };
            candidates.push((at.translation().distance(camera) - light.range - keep, entity));
        }
    }
    if candidates.len() > max {
        candidates.select_nth_unstable_by(max, |a, b| a.0.total_cmp(&b.0));
    }
    let chosen: HashSet<Entity> = candidates.iter().take(max).map(|(_, e)| *e).collect();
    for (entity, mut light, _, wanted) in &mut points {
        let cast = wants(light.shadow_maps_enabled, wanted) && chosen.contains(&entity);
        if light.shadow_maps_enabled != cast {
            light.shadow_maps_enabled = cast;
        }
    }
    for (entity, mut light, _, wanted) in &mut spots {
        let cast = wants(light.shadow_maps_enabled, wanted) && chosen.contains(&entity);
        if light.shadow_maps_enabled != cast {
            light.shadow_maps_enabled = cast;
        }
    }
}

fn apply_to_window(presets: Res<RenderPresets>, mut windows: Query<&mut Window, With<PrimaryWindow>>) {
    if !presets.is_changed() {
        return;
    }
    // Not waiting for the screen: Mailbox where the GPU has it (as fast as the game can, the
    // newest frame shown at each refresh, no tearing), else Immediate (tears), else waiting.
    let settings = presets.settings();
    let unlimited = settings.target_fps == z3d_presets::FrameRate::Max;
    let mode = if settings.vsync && !unlimited { PresentMode::AutoVsync } else { PresentMode::Mailbox };
    for mut window in &mut windows {
        if window.present_mode != mode {
            window.present_mode = mode;
        }
    }
}

/// `textures = "sharp"`: images sample the nearest texel (every texel a sharp square, for
/// pixel art); `"smooth"` gives them back their blending. Only images that use the default
/// sampling are changed (not ones a game set itself, nor drawing targets).
fn keep_texture_sampling(
    presets: Res<RenderPresets>,
    mut images: ResMut<Assets<Image>>,
    mut events: MessageReader<AssetEvent<Image>>,
    mut sharpened: Local<HashSet<AssetId<Image>>>,
    mut was_sharp: Local<bool>,
) {
    use bevy::image::ImageSampler;
    let sharp = presets.settings().textures == z3d_presets::Textures::Sharp;
    let mut new: Vec<AssetId<Image>> = events.read().filter_map(|e| if let AssetEvent::Added { id } = e { Some(*id) } else { None }).collect();
    if sharp != *was_sharp {
        *was_sharp = sharp;
        if sharp {
            new = images.ids().collect();
        } else {
            for id in sharpened.drain() {
                if let Some(mut image) = images.get_mut(id) {
                    image.sampler = ImageSampler::Default;
                }
            }
            return;
        }
    }
    if !sharp {
        return;
    }
    for id in new {
        if sharpened.contains(&id) {
            continue;
        }
        let default = images.get(id).is_some_and(|i| matches!(i.sampler, ImageSampler::Default));
        if default && let Some(mut image) = images.get_mut(id) {
            image.sampler = ImageSampler::nearest();
            sharpened.insert(id);
        }
    }
}
