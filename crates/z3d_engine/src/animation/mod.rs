//! Animation: models' skeletal animation and 2D sprite sheets run by state machines, tweens on
//! any field, IK, root motion and retargeting.
//!
//! - [`Animator`]: in a scene file, `Animator { file: "animations/hero.anim.toml" }` (the
//!   file's format: [`def`]), or just `Animator { model: "models/fox.glb", play: "Run" }`. Game
//!   code sets the file's params: `animator.set("speed", 3.0)`, `animator.trigger("jump")`;
//!   [`AnimatorStatus`] says what plays; [`AnimatorEvent`]s come from the file's clip events
//!   (`"sound:audio/step.wav"` plays that sound).
//! - [`RootMotion`]: the movement the clips carry, when the file has `[root_motion]`.
//! - [`Tween`] / [`Tweens`]: a field to a value over time: `Transform.translation.y`,
//!   `BackgroundColor.0`, ... ([`tween`]).
//! - [`LookAt`] and [`Reach`]: a bone turned to look at something; an arm or leg bent so its
//!   end reaches something ([`ik`]).
//!
//! Clip files that change while the game runs show at once. `z3d animate` makes them: poses,
//! walks, attacks, and motion from other files made to fit a character.

pub mod def;
pub mod ik;
pub mod machine;
#[cfg(feature = "3d")]
mod model;
#[cfg(feature = "3d")]
mod retarget;
mod sprite;
pub mod tween;

use std::collections::HashMap;
use std::sync::Arc;

use bevy::app::AnimationSystems;
use bevy::prelude::*;
use bevy::transform::TransformSystems;

pub use def::{AnimDef, AnimFile};
pub use ik::{LookAt, Reach};
pub use tween::{Tween, TweenDone, TweenEnd, TweenRepeat, TweenValue, Tweens};

use def::{AnimFileLoader, ParamKind};
use machine::{ClipTiming, LayerPose, Machine};

/// Plays a model's animations (or a sprite sheet's) as an animation file says.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
#[require(AnimatorStatus, RootMotion)]
pub struct Animator {
    /// The animation file (`.anim.toml` in assets/): its clips, params, states and transitions.
    pub file: String,
    /// Without a file: the model whose clip `play` plays, looping. With a file: a model
    /// instead of the file's.
    pub model: String,
    pub play: String,
    /// How fast everything plays: 1 is normal.
    pub speed: f32,
    /// The file's params: numbers, bools (1 or 0) and triggers (1 until a transition uses
    /// it, or the frame ends). Set them with [`Animator::set`] and [`Animator::trigger`].
    pub params: HashMap<String, f32>,
}

impl Default for Animator {
    fn default() -> Self {
        Animator { file: String::new(), model: String::new(), play: String::new(), speed: 1.0, params: HashMap::new() }
    }
}

impl Animator {
    /// An animator running an animation file.
    pub fn new(file: impl Into<String>) -> Self {
        Animator { file: file.into(), ..default() }
    }

    /// An animator playing one clip of a model, looping.
    pub fn play(model: impl Into<String>, clip: impl Into<String>) -> Self {
        Animator { model: model.into(), play: clip.into(), ..default() }
    }

    /// Sets a number param.
    pub fn set(&mut self, param: &str, value: f32) {
        if self.params.get(param) != Some(&value) {
            self.params.insert(param.to_string(), value);
        }
    }

    /// Sets a bool param.
    pub fn set_bool(&mut self, param: &str, value: bool) {
        self.set(param, if value { 1.0 } else { 0.0 });
    }

    /// Sets a trigger: transitions it starts happen this frame.
    pub fn trigger(&mut self, param: &str) {
        self.set(param, 1.0);
    }

    pub fn get(&self, param: &str) -> f32 {
        self.params.get(param).copied().unwrap_or(0.0)
    }
}

/// What an animator is playing (it sets this; changing it does nothing).
#[derive(Component, Reflect, Debug, Clone, PartialEq, Default)]
#[reflect(Component, Default)]
pub struct AnimatorStatus {
    /// Its clips are loaded and playing.
    pub ready: bool,
    /// Why it can't play: a file that doesn't load, a clip the model doesn't have, ...
    pub error: Option<String>,
    pub warnings: Vec<String>,
    pub layers: Vec<LayerStatus>,
    /// The latest events, newest last.
    pub events: Vec<String>,
    /// The clips there are to play.
    pub clips: Vec<String>,
}

#[derive(Reflect, Debug, Clone, PartialEq, Default)]
pub struct LayerStatus {
    pub name: String,
    pub state: String,
    /// How far through the state: 1 is once through.
    pub time: f32,
    /// States fading out.
    pub fading: Vec<String>,
    /// The layer's weight over the layers under it.
    pub weight: f32,
    /// The clips showing, and how much of each.
    pub clips: Vec<(String, f32)>,
}

impl AnimatorStatus {
    /// The state a layer is in (the base layer's: "base").
    pub fn state(&self, layer: &str) -> Option<&str> {
        self.layers.iter().find(|l| l.name == layer).map(|l| l.state.as_str())
    }
}

/// The movement an animator's clips carry this frame (with `[root_motion]` in its file):
/// applied to the entity (`apply = "move"`) or only reported, for the game or a character
/// controller to use (`apply = "report"`).
#[derive(Component, Reflect, Debug, Clone, Copy, PartialEq, Default)]
#[reflect(Component, Default)]
pub struct RootMotion {
    /// This frame's movement, in the world.
    pub delta: Vec3,
    /// The same, per second.
    pub velocity: Vec3,
}

/// An event in an animation file's clip, reached while playing: observe it with
/// `app.add_observer(|event: On<AnimatorEvent>| ...)`.
#[derive(EntityEvent, Debug, Clone, PartialEq)]
pub struct AnimatorEvent {
    pub entity: Entity,
    pub name: String,
    pub clip: String,
    pub state: String,
    pub layer: String,
}

/// An animator's working state.
#[derive(Component, Default)]
pub(crate) struct AnimatorRun {
    /// What it was set up for: file, model and clip.
    key: (String, String, String),
    file: Option<Handle<AnimFile>>,
    pub(crate) def: Option<Arc<AnimDef>>,
    pub(crate) machine: Option<Machine>,
    /// Where it was, while it sets up again because a clip file changed.
    kept: Option<Machine>,
    timings: HashMap<String, ClipTiming>,
    last: Vec<LayerPose>,
    pub(crate) rig: Rig,
    /// Handles kept so its files stay loaded while it sets up and while it runs.
    loading: Vec<UntypedHandle>,
}

impl AnimatorRun {
    /// Sets its clips up again, from the state it's in.
    #[cfg(feature = "3d")]
    fn again(&mut self) {
        if let Some(machine) = self.machine.take() {
            self.kept = Some(machine);
        }
    }
}

#[derive(Default)]
pub(crate) enum Rig {
    #[default]
    None,
    #[cfg(feature = "3d")]
    Model(model::ModelRig),
    Sprite(sprite::SpriteRig),
}

pub struct AnimationPlugin;

impl Plugin for AnimationPlugin {
    fn build(&self, app: &mut App) {
        // Root motion is for 3D models' clips.
        #[cfg(feature = "3d")]
        let after_animation = (model::root_motion, ik::solve).chain();
        #[cfg(not(feature = "3d"))]
        let after_animation = ik::solve;
        #[cfg(feature = "3d")]
        let start = (start_animators, model::changed_clips).chain();
        #[cfg(not(feature = "3d"))]
        let start = start_animators;
        app.register_type::<(Animator, AnimatorStatus, RootMotion, LayerStatus, Tween, Tweens, LookAt, Reach)>()
            .init_asset::<AnimFile>()
            .register_asset_loader(AnimFileLoader)
            .add_systems(
                PostUpdate,
                (
                    (start, prepare_animators, drive_animators).chain().before(AnimationSystems),
                    after_animation.after(AnimationSystems).before(TransformSystems::Propagate),
                ),
            )
            .add_systems(Update, tween::run_tweens);
    }
}

/// Starts (and restarts, when it changes) each animator: loads its file.
fn start_animators(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut changed_files: MessageReader<AssetEvent<AnimFile>>,
    mut animators: Query<(Entity, Ref<Animator>, Option<&mut AnimatorRun>, &mut AnimatorStatus)>,
) {
    // Animation files changed on disk set their animators up again.
    let changed: Vec<AssetId<AnimFile>> = changed_files.read().filter_map(|e| if let AssetEvent::Modified { id } = e { Some(*id) } else { None }).collect();
    for (entity, animator, run, mut status) in &mut animators {
        let key = (animator.file.clone(), animator.model.clone(), animator.play.clone());
        let file_changed = run.as_ref().and_then(|r| r.file.as_ref()).is_some_and(|h| changed.contains(&h.id()));
        if !file_changed && (!animator.is_changed() || run.as_ref().is_some_and(|r| r.key == key)) {
            continue;
        }
        #[cfg(feature = "3d")]
        if let Some(run) = &run
            && let Rig::Model(rig) = &run.rig
        {
            model::stop(&mut commands, rig);
        }
        let mut new = AnimatorRun { key, ..default() };
        let mut error = None;
        if !animator.file.is_empty() {
            new.file = Some(assets.load(animator.file.clone()));
        } else if animator.model.is_empty() {
            error = Some("an Animator needs a file (an .anim.toml), or a model and the clip to play".to_string());
        }
        *status = AnimatorStatus { error, ..default() };
        match run {
            Some(mut run) => *run = new,
            None => {
                commands.entity(entity).insert(new);
            }
        }
    }
}

/// Sets animators up once their files have loaded: the model's clips in a blend graph, or the
/// sprite sheet's frames.
fn prepare_animators(world: &mut World) {
    // A model that was spawned again (its scene file was reloaded) has a new animation
    // player: its animator is set up again, or it would go on running with nothing to pose.
    #[cfg(feature = "3d")]
    {
        let mut runs = world.query::<(Entity, &AnimatorRun)>();
        let stale: Vec<Entity> = runs.iter(world).filter(|(_, run)| matches!(&run.rig, Rig::Model(rig) if world.get_entity(rig.player).is_err())).map(|(entity, _)| entity).collect();
        for entity in stale {
            if let Some(mut run) = world.get_mut::<AnimatorRun>(entity) {
                run.machine = None;
                run.rig = Rig::None;
            }
            if let Some(mut status) = world.get_mut::<AnimatorStatus>(entity) {
                status.ready = false;
            }
        }
    }
    let mut pending = world.query_filtered::<Entity, With<AnimatorRun>>();
    let waiting: Vec<Entity> = pending
        .iter(world)
        .filter(|e| {
            let run = world.get::<AnimatorRun>(*e).unwrap();
            run.machine.is_none() && world.get::<AnimatorStatus>(*e).is_some_and(|s| s.error.is_none())
        })
        .collect();
    for entity in waiting {
        let result = prepare(world, entity);
        if let Err(error) = result {
            if let Some(mut status) = world.get_mut::<AnimatorStatus>(entity) {
                status.error = Some(error);
                status.ready = false;
            }
        }
    }
}

fn prepare(world: &mut World, entity: Entity) -> Result<(), String> {
    let animator = world.get::<Animator>(entity).ok_or("gone")?.clone();
    let run = world.get::<AnimatorRun>(entity).ok_or("gone")?;
    // The file.
    let def = match (&run.def, &run.file) {
        (Some(def), _) => def.clone(),
        (None, Some(handle)) => {
            let handle = handle.clone();
            let assets = world.resource::<AssetServer>();
            if let Some(bevy::asset::LoadState::Failed(error)) = assets.get_load_state(&handle) {
                return Err(format!("{} didn't load: {error}", animator.file));
            }
            let Some(file) = world.resource::<Assets<AnimFile>>().get(&handle) else { return Ok(()) };
            let mut def = file.def.clone();
            if !animator.model.is_empty() {
                def.model = Some(animator.model.clone());
            }
            Arc::new(def)
        }
        (None, None) => Arc::new(AnimDef::just_play(&animator.model, &animator.play)),
    };
    world.get_mut::<AnimatorRun>(entity).unwrap().def = Some(def.clone());

    // The clips: a model's, or a sheet's frames.
    let ready = if def.sheet.is_some() {
        sprite::prepare(world, entity, &def)?
    } else if def.model.is_some() {
        #[cfg(feature = "3d")]
        {
            model::prepare(world, entity, &def)?
        }
        #[cfg(not(feature = "3d"))]
        return Err(format!(
            "{}: a model's animation is 3D, and the game is built without 3D drawing ([render] 3d = false in z3d.toml)",
            animator.file
        ));
    } else {
        return Err(format!("{}: an animation file needs a model (3D) or a [sheet] (2D)", animator.file));
    };
    let Some((rig, timings, clips)) = ready else { return Ok(()) };

    // Every clip the states play is there.
    let mut missing: Vec<&str> = def.used_clips().into_iter().filter(|c| !timings.contains_key(*c)).collect();
    missing.dedup();
    if !missing.is_empty() {
        let mut names = clips.clone();
        names.sort();
        return Err(format!("no clip called {} (there are: {})", missing.join(", "), names.join(", ")));
    }
    let kept = world.get_mut::<AnimatorRun>(entity).unwrap().kept.take();
    let mut machine = kept.unwrap_or_else(|| Machine::new(&def));
    // The params the game hasn't set start at the file's values.
    let mut animator = world.get_mut::<Animator>(entity).unwrap();
    for (param, value) in def.params.iter().zip(&mut machine.values) {
        match animator.params.get(&param.name) {
            Some(v) if param.kind != ParamKind::Trigger => *value = *v,
            Some(_) => {}
            None => {
                animator.bypass_change_detection().params.insert(param.name.clone(), param.default);
            }
        }
    }
    let unknown: Vec<String> = animator.params.keys().filter(|k| def.param(k).is_none()).map(|k| format!("{k} isn't one of the file's params")).collect();
    let mut run = world.get_mut::<AnimatorRun>(entity).unwrap();
    run.machine = Some(machine);
    run.timings = timings;
    run.rig = rig;
    // `loading` is kept: let go of, the model's file would be unloaded, and the next load of it
    // (the scene loading again) would read it again and spawn its look over, with a new
    // animation player, so the animator would start over from its first state.
    let mut status = world.get_mut::<AnimatorStatus>(entity).unwrap();
    status.ready = true;
    status.warnings = unknown;
    status.clips = {
        let mut c = clips;
        c.sort();
        c
    };
    Ok(())
}

/// Runs each animator's state machine for the frame and shows the result.
#[allow(clippy::type_complexity)]
fn drive_animators(
    mut commands: Commands,
    time: Res<Time>,
    mut animators: Query<(Entity, &mut Animator, &mut AnimatorRun, &mut AnimatorStatus, Option<&GlobalTransform>)>,
    #[cfg(feature = "3d")] mut players: Query<&mut bevy::animation::AnimationPlayer>,
    #[cfg(feature = "3d")] mut graphs: ResMut<Assets<bevy::animation::graph::AnimationGraph>>,
    mut sprites: Query<&mut Sprite>,
) {
    let dt = time.delta_secs();
    for (entity, mut animator, mut run, mut status, global) in &mut animators {
        let run = &mut *run;
        let (Some(def), Some(machine)) = (run.def.clone(), run.machine.as_mut()) else { continue };
        // The game's params in, the machine runs, used-up triggers out.
        for (value, param) in machine.values.iter_mut().zip(&def.params) {
            if let Some(v) = animator.params.get(&param.name) {
                *value = *v;
            }
        }
        let (fired, _) = machine.step(&def, &run.timings, dt * animator.speed);
        machine.clear_triggers(&def);
        for (param, value) in def.params.iter().zip(&machine.values) {
            if param.kind == ParamKind::Trigger && animator.params.get(&param.name).is_some_and(|v| v != value) {
                animator.params.insert(param.name.clone(), *value);
            }
        }
        let pose = machine.pose(&def, &run.timings, &run.last);

        match &mut run.rig {
            #[cfg(feature = "3d")]
            Rig::Model(rig) => model::show(rig, &pose, &mut players, &mut graphs),
            Rig::Sprite(rig) => sprite::show(rig, &pose, &def, entity, &mut sprites),
            Rig::None => {}
        }

        // Events: to observers, and sounds.
        for event in &fired {
            let layer = &def.layers[event.layer];
            let state = layer.states[event.state].name.clone();
            if let Some(file) = event.name.strip_prefix("sound:") {
                let at = global.map_or(Vec3::ZERO, |g| g.translation());
                commands.spawn((
                    crate::audio::Sound { despawn_when_done: true, ..crate::audio::Sound::new(file).spatial(30.0) },
                    Transform::from_translation(at),
                    Name::new("Sound"),
                ));
            }
            commands.trigger(AnimatorEvent { entity, name: event.name.clone(), clip: event.clip.clone(), state, layer: layer.name.clone() });
            status.events.push(format!("{} ({})", event.name, event.clip));
            let extra = status.events.len().saturating_sub(10);
            status.events.drain(..extra);
        }

        status.layers = def
            .layers
            .iter()
            .zip(&machine.layers)
            .zip(&pose)
            .map(|((layer, run), pose)| LayerStatus {
                name: layer.name.clone(),
                state: layer.states[run.current.state].name.clone(),
                time: (run.current.phase * 1000.0).round() / 1000.0,
                fading: run.fading.iter().map(|(s, _, _)| layer.states[s.state].name.clone()).collect(),
                weight: (pose.weight * 1000.0).round() / 1000.0,
                clips: pose.clips.iter().map(|c| (c.clip.clone(), (c.weight * 1000.0).round() / 1000.0)).collect(),
            })
            .collect();
        run.last = pose;
    }
}

/// Forces a layer into a state (for agents and tests), over `fade` seconds.
pub fn go_to_state(world: &mut World, entity: Entity, layer: &str, state: &str, fade: f32) -> Result<(), String> {
    let mut run = world.get_mut::<AnimatorRun>(entity).ok_or("that isn't an animator")?;
    let def = run.def.clone().ok_or("the animator isn't ready yet")?;
    let l = def.layers.iter().position(|l| l.name == layer).ok_or_else(|| {
        format!("there's no layer `{layer}` (layers: {})", def.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", "))
    })?;
    let s = def.layers[l].states.iter().position(|s| s.name == state).ok_or_else(|| {
        format!("there's no state `{state}` in {layer} (states: {})", def.layers[l].states.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "))
    })?;
    run.machine.as_mut().ok_or("the animator isn't ready yet")?.go(l, s, fade);
    Ok(())
}
