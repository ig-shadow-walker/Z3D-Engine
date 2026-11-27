//! Playing sounds with Kira: one mixer track per bus (with its effects) under the main
//! track, a spatial track per 3D sound (under its bus), and a listener that follows the
//! camera. Without a sound device, sounds "play" silently on game time.

use std::collections::HashMap;
use std::time::Duration;

use bevy::prelude::*;
use bevy::window::AppLifecycle;
use kira::effect::filter::{FilterBuilder, FilterMode};
use kira::effect::reverb::ReverbBuilder;
use kira::listener::ListenerHandle;
use kira::sound::static_sound::StaticSoundHandle;
#[cfg(not(target_arch = "wasm32"))]
use kira::sound::streaming::{StreamingSoundData, StreamingSoundHandle};
use kira::sound::PlaybackState;
#[cfg(not(target_arch = "wasm32"))]
use kira::sound::FromFileError;
use kira::track::{SpatialTrackBuilder, SpatialTrackDistances, SpatialTrackHandle, TrackBuilder, TrackHandle};
use kira::{AudioManager, AudioManagerSettings, Decibels, DefaultBackend, Mix, Tween};

use super::{AudioConfig, AudioListener, AudioMixer, PauseSound, PlaySound, Sound, SoundFile, SoundState, SoundStatus, StopSound};

/// The sound's file, loading or loaded.
#[derive(Component)]
struct SoundAsset {
    file: String,
    handle: Handle<SoundFile>,
}

enum Voice {
    Static(StaticSoundHandle),
    #[cfg(not(target_arch = "wasm32"))]
    Streaming(StreamingSoundHandle<FromFileError>),
    /// No device: z3d keeps the time itself.
    Silent,
}

struct Playing {
    voice: Voice,
    /// A 3D sound's own track (which carries its position).
    track: Option<SpatialTrackHandle>,
    bus: String,
    /// For agents (`z3d audio`).
    #[cfg_attr(not(feature = "agent"), allow(dead_code))]
    file: String,
    duration: f64,
    looping: bool,
    /// For silent sounds: seconds in, and speed.
    position: f64,
    speed: f64,
    paused: bool,
    /// Fading out: seconds left (silent), or just stopping (Kira's own).
    stopping: Option<f32>,
}

/// Kira and what's playing. On the main thread: some platforms' audio output can't move.
struct Engine {
    manager: Option<AudioManager<DefaultBackend>>,
    buses: HashMap<String, TrackHandle>,
    listener: Option<ListenerHandle>,
    playing: HashMap<Entity, Playing>,
    /// Levels last applied (bus name, or "" for the main track).
    levels: HashMap<String, f32>,
    suspended: bool,
}

fn decibels(level: f32) -> Decibels {
    if level <= 0.001 { Decibels::SILENCE } else { Decibels((20.0 * level.log10()).max(Decibels::SILENCE.0)) }
}

fn tween(seconds: f32) -> Tween {
    Tween { duration: Duration::from_secs_f32(seconds.max(0.0)), ..default() }
}

fn vector(v: Vec3) -> mint::Vector3<f32> {
    mint::Vector3 { x: v.x, y: v.y, z: v.z }
}

fn quaternion(q: Quat) -> mint::Quaternion<f32> {
    mint::Quaternion { v: mint::Vector3 { x: q.x, y: q.y, z: q.z }, s: q.w }
}

pub(super) fn build(app: &mut App, config: &AudioConfig, silent: bool) {
    let mut engine = Engine { manager: None, buses: HashMap::new(), listener: None, playing: HashMap::new(), levels: HashMap::new(), suspended: false };
    if !silent {
        #[cfg(target_os = "ios")]
        super::ios::set_session(config.silent_switch);
        match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
            Ok(mut manager) => {
                for bus in &config.buses {
                    let mut builder = TrackBuilder::new();
                    if let Some(hz) = bus.highpass {
                        builder.add_effect(FilterBuilder::new().mode(FilterMode::HighPass).cutoff(hz as f64));
                    }
                    if let Some(hz) = bus.lowpass {
                        builder.add_effect(FilterBuilder::new().mode(FilterMode::LowPass).cutoff(hz as f64));
                    }
                    if bus.reverb > 0.0 {
                        builder.add_effect(ReverbBuilder::new().mix(Mix(bus.reverb)));
                    }
                    match manager.add_sub_track(builder) {
                        Ok(track) => {
                            engine.buses.insert(bus.config_name().to_string(), track);
                        }
                        Err(e) => warn!("Couldn't make the {} bus: {e}", bus.name),
                    }
                }
                engine.listener = manager.add_listener(vector(Vec3::ZERO), quaternion(Quat::IDENTITY)).ok();
                engine.manager = Some(manager);
            }
            Err(e) => warn!("No sound device ({e:?}): the game's sounds play silently."),
        }
    }
    app.world_mut().resource_mut::<AudioMixer>().device = engine.manager.is_some();
    // Phones say when the game goes to the background (also without a window, as in tests).
    app.add_message::<AppLifecycle>();
    app.insert_non_send(engine).add_systems(
        PostUpdate,
        (load_sounds, start_sounds, update_sounds, follow_listener, apply_levels, duck, suspend)
            .chain()
            .after(TransformSystems::Propagate),
    );
}

impl super::BusConfig {
    fn config_name(&self) -> &str {
        &self.name
    }
}

/// New sounds (and ones whose file changed): load their files.
fn load_sounds(mut commands: Commands, sounds: Query<(Entity, &Sound, Option<&SoundAsset>), Changed<Sound>>, assets: Res<AssetServer>, mut engine: NonSendMut<Engine>) {
    for (entity, sound, loaded) in &sounds {
        if loaded.is_some_and(|l| l.file == sound.file) {
            continue;
        }
        // A new file: what played before stops.
        if let Some(mut old) = engine.playing.remove(&entity) {
            stop_voice(&mut old, 0.05);
        }
        let handle = assets.load::<SoundFile>(sound.file.clone());
        commands.entity(entity).insert((SoundAsset { file: sound.file.clone(), handle }, SoundStatus::default()));
    }
}

fn stop_voice(playing: &mut Playing, fade: f32) {
    match &mut playing.voice {
        Voice::Static(handle) => handle.stop(tween(fade)),
        #[cfg(not(target_arch = "wasm32"))]
        Voice::Streaming(handle) => handle.stop(tween(fade)),
        Voice::Silent => {}
    }
}

/// Starts sounds whose files have loaded (autoplay ones, and any given [`PlaySound`]).
#[allow(clippy::type_complexity)]
fn start_sounds(
    mut commands: Commands,
    mut engine: NonSendMut<Engine>,
    mut mixer: ResMut<AudioMixer>,
    files: Res<Assets<SoundFile>>,
    assets: Res<AssetServer>,
    mut sounds: Query<(Entity, &Sound, &SoundAsset, &mut SoundStatus, Option<&GlobalTransform>, Has<PlaySound>)>,
) {
    for (entity, sound, asset, mut status, transform, play) in &mut sounds {
        let waiting = matches!(status.state, SoundState::Loading | SoundState::Ready);
        if !(waiting || play) {
            continue;
        }
        let Some(file) = files.get(&asset.handle) else {
            if let bevy::asset::LoadState::Failed(e) = assets.load_state(&asset.handle) {
                status.state = SoundState::Failed;
                status.error = Some(e.to_string());
            }
            continue;
        };
        status.duration = file.duration;
        if !(sound.autoplay || play) {
            status.state = SoundState::Ready;
            continue;
        }
        if play {
            commands.entity(entity).remove::<PlaySound>();
            if let Some(mut old) = engine.playing.remove(&entity) {
                stop_voice(&mut old, 0.02);
            }
        }
        // A bus z3d.toml doesn't have: said plainly, rather than playing past its volume and mute.
        if sound.bus != "master" && mixer.bus(&sound.bus).is_none() {
            let names: Vec<&str> = mixer.buses().iter().map(|b| b.config.name.as_str()).collect();
            let e = format!("there's no bus `{}`; the buses are master, {} (z3d.toml's [audio.buses])", sound.bus, names.join(", "));
            status.state = SoundState::Failed;
            warn!("Couldn't play {}: {e}", sound.file);
            status.error = Some(e);
            continue;
        }
        match play_sound(&mut engine, sound, file, transform) {
            Ok(playing) => {
                engine.playing.insert(entity, playing);
                status.state = SoundState::Playing;
                status.position = 0.0;
                status.error = None;
                *mixer.played.entry(sound.file.clone()).or_default() += 1;
            }
            Err(e) => {
                status.state = SoundState::Failed;
                status.error = Some(e.clone());
                warn!("Couldn't play {}: {e}", sound.file);
            }
        }
    }
}

fn play_sound(engine: &mut Engine, sound: &Sound, file: &SoundFile, transform: Option<&GlobalTransform>) -> Result<Playing, String> {
    let mut playing = Playing {
        voice: Voice::Silent,
        track: None,
        bus: sound.bus.clone(),
        file: sound.file.clone(),
        duration: file.duration,
        looping: sound.looping,
        position: 0.0,
        speed: sound.speed as f64,
        paused: false,
        stopping: None,
    };
    let Some(manager) = engine.manager.as_mut() else { return Ok(playing) };
    let volume = decibels(sound.volume);
    let fade = (sound.fade_in > 0.0).then(|| tween(sound.fade_in));
    // 3D sounds get their own track (under their bus), which carries their position.
    if sound.spatial
        && let (Some(listener), Some(transform)) = (&engine.listener, transform)
    {
        let builder = SpatialTrackBuilder::new().distances(SpatialTrackDistances { min_distance: 1.0, max_distance: sound.range.max(1.01) }).persist_until_sounds_finish(true);
        let track = match engine.buses.get_mut(&sound.bus) {
            Some(bus) => bus.add_spatial_sub_track(listener.id(), vector(transform.translation()), builder),
            None => manager.add_spatial_sub_track(listener.id(), vector(transform.translation()), builder),
        };
        playing.track = Some(track.map_err(|e| e.to_string())?);
    }
    macro_rules! play_on {
        ($data:expr) => {{
            let data = $data.volume(volume).playback_rate(sound.speed as f64).fade_in_tween(fade);
            let data = if sound.looping { data.loop_region(..) } else { data };
            if let Some(track) = playing.track.as_mut() {
                track.play(data).map_err(|e| e.to_string())
            } else if let Some(bus) = engine.buses.get_mut(&sound.bus) {
                bus.play(data).map_err(|e| e.to_string())
            } else {
                manager.play(data).map_err(|e| e.to_string())
            }
        }};
    }
    playing.voice = match &file.decoded {
        Some(decoded) => Voice::Static(play_on!(decoded.clone())?),
        #[cfg(not(target_arch = "wasm32"))]
        None => {
            let data = StreamingSoundData::from_cursor(std::io::Cursor::new(file.bytes.clone())).map_err(|e| e.to_string())?;
            Voice::Streaming(play_on!(data)?)
        }
        // In a web browser every file is decoded whole (see file.rs).
        #[cfg(target_arch = "wasm32")]
        None => return Err("the sound wasn't decoded".into()),
    };
    Ok(playing)
}

/// Follows the game's changes (volume, speed, pause, stop) and the sounds' progress.
#[allow(clippy::type_complexity)]
fn update_sounds(
    mut commands: Commands,
    mut engine: NonSendMut<Engine>,
    time: Res<Time>,
    mut sounds: Query<(Entity, Ref<Sound>, &mut SoundStatus, Has<PauseSound>, Option<&StopSound>, Option<&GlobalTransform>)>,
    mut removed: RemovedComponents<Sound>,
) {
    for entity in removed.read() {
        if let Some(mut playing) = engine.playing.remove(&entity) {
            stop_voice(&mut playing, 0.05);
        }
    }
    let dt = time.delta_secs();
    let silent = engine.manager.is_none();
    for (entity, sound, mut status, pause, stop, transform) in &mut sounds {
        let Some(playing) = engine.playing.get_mut(&entity) else {
            if stop.is_some() {
                // Stopped before it started.
                commands.entity(entity).remove::<StopSound>();
                if sound.despawn_when_done {
                    commands.entity(entity).despawn();
                }
            }
            continue;
        };
        if sound.is_changed() && !sound.is_added() {
            playing.speed = sound.speed as f64;
            match &mut playing.voice {
                Voice::Static(h) => {
                    h.set_volume(decibels(sound.volume), tween(0.05));
                    h.set_playback_rate(sound.speed as f64, tween(0.05));
                }
                #[cfg(not(target_arch = "wasm32"))]
                Voice::Streaming(h) => {
                    h.set_volume(decibels(sound.volume), tween(0.05));
                    h.set_playback_rate(sound.speed as f64, tween(0.05));
                }
                Voice::Silent => {}
            }
        }
        if pause != playing.paused {
            playing.paused = pause;
            match &mut playing.voice {
                Voice::Static(h) if pause => h.pause(tween(0.05)),
                Voice::Static(h) => h.resume(tween(0.05)),
                #[cfg(not(target_arch = "wasm32"))]
                Voice::Streaming(h) if pause => h.pause(tween(0.05)),
                #[cfg(not(target_arch = "wasm32"))]
                Voice::Streaming(h) => h.resume(tween(0.05)),
                Voice::Silent => {}
            }
        }
        if let Some(stop) = stop
            && playing.stopping.is_none()
        {
            playing.stopping = Some(stop.fade);
            stop_voice(playing, stop.fade);
        }
        if let (Some(track), Some(transform)) = (playing.track.as_mut(), transform) {
            track.set_position(vector(transform.translation()), Tween::default());
        }
        // Where it is.
        let (state, position) = if silent {
            if !playing.paused {
                playing.position += dt as f64 * playing.speed;
            }
            if let Some(left) = playing.stopping.as_mut() {
                *left -= dt;
            }
            let ended = (!playing.looping && playing.position >= playing.duration) || playing.stopping.is_some_and(|l| l <= 0.0);
            let state = if ended {
                PlaybackState::Stopped
            } else if playing.stopping.is_some() {
                PlaybackState::Stopping
            } else if playing.paused {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            };
            let position = if playing.looping && playing.duration > 0.0 { playing.position % playing.duration } else { playing.position.min(playing.duration) };
            (state, position)
        } else {
            match &playing.voice {
                Voice::Static(h) => (h.state(), h.position()),
                #[cfg(not(target_arch = "wasm32"))]
                Voice::Streaming(h) => (h.state(), h.position()),
                Voice::Silent => (PlaybackState::Stopped, 0.0),
            }
        };
        status.position = position;
        status.state = match state {
            PlaybackState::Playing | PlaybackState::Resuming => SoundState::Playing,
            PlaybackState::Paused | PlaybackState::Pausing | PlaybackState::WaitingToResume => SoundState::Paused,
            PlaybackState::Stopping => SoundState::Stopping,
            PlaybackState::Stopped => SoundState::Finished,
        };
        if status.state == SoundState::Finished {
            engine.playing.remove(&entity);
            commands.entity(entity).remove::<StopSound>();
            if sound.despawn_when_done {
                commands.entity(entity).despawn();
            }
        }
    }
}

/// The listener: the entity with [`AudioListener`], else the first camera.
fn follow_listener(
    mut engine: NonSendMut<Engine>,
    listeners: Query<&GlobalTransform, With<AudioListener>>,
    cameras: Query<(&GlobalTransform, &Camera), Without<AudioListener>>,
) {
    let Some(listener) = engine.listener.as_mut() else { return };
    let transform = listeners
        .iter()
        .next()
        .or_else(|| cameras.iter().filter(|(_, c)| c.is_active).min_by_key(|(_, c)| c.order).map(|(t, _)| t));
    if let Some(transform) = transform {
        let (_, rotation, translation) = transform.to_scale_rotation_translation();
        listener.set_position(vector(translation), Tween::default());
        listener.set_orientation(quaternion(rotation), Tween::default());
    }
}

/// Puts the mixer's levels on the tracks when they change.
fn apply_levels(mut engine: NonSendMut<Engine>, mixer: Res<AudioMixer>) {
    let engine = &mut *engine;
    let Some(manager) = engine.manager.as_mut() else { return };
    let master = mixer.master_level();
    if engine.levels.get("") != Some(&master) {
        manager.main_track().set_volume(decibels(master), tween(0.1));
        engine.levels.insert(String::new(), master);
    }
    for bus in mixer.buses() {
        let level = bus.level();
        if engine.levels.get(&bus.config.name) != Some(&level) {
            if let Some(track) = engine.buses.get_mut(&bus.config.name) {
                // Ducking fades a little slower, so voices don't pump the music.
                track.set_volume(decibels(level), tween(if bus.ducked { 0.3 } else { 0.1 }));
            }
            engine.levels.insert(bus.config.name.clone(), level);
        }
    }
}

/// Buses ducked by another are lowered while anything plays on it.
fn duck(engine: NonSend<Engine>, mut mixer: ResMut<AudioMixer>) {
    let busy: Vec<&str> = engine.playing.values().filter(|p| !p.paused && p.stopping.is_none()).map(|p| p.bus.as_str()).collect();
    let ducked: Vec<bool> = mixer.buses.iter().map(|b| b.config.ducked_by.as_deref().is_some_and(|by| busy.contains(&by))).collect();
    if mixer.buses.iter().zip(&ducked).any(|(b, d)| b.ducked != *d) {
        for (bus, d) in mixer.buses.iter_mut().zip(ducked) {
            bus.ducked = d;
        }
    }
}

/// Phones: silent while the game is in the background.
fn suspend(mut engine: NonSendMut<Engine>, mut lifecycle: MessageReader<AppLifecycle>) {
    for event in lifecycle.read() {
        let suspend = match event {
            AppLifecycle::WillSuspend | AppLifecycle::Suspended => true,
            AppLifecycle::WillResume | AppLifecycle::Running => false,
            AppLifecycle::Idle => continue,
        };
        if suspend == engine.suspended {
            continue;
        }
        engine.suspended = suspend;
        // Every sound plays under a bus, so pausing the buses pauses them all.
        for track in engine.buses.values_mut() {
            if suspend {
                track.pause(tween(0.1));
            } else {
                track.resume(tween(0.2));
            }
        }
    }
}

/// What's playing, for agents: entity, file, bus and whether it's 3D.
#[cfg(feature = "agent")]
pub(crate) fn playing(world: &World) -> Vec<(Entity, String, String, bool)> {
    world.get_non_send::<Engine>().map(|e| e.playing.iter().map(|(entity, p)| (*entity, p.file.clone(), p.bus.clone(), p.track.is_some())).collect()).unwrap_or_default()
}
