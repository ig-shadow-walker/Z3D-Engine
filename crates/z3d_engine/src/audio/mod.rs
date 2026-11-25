//! Game audio: sounds (in scene files or from code), mixer groups (buses) with effects and
//! ducking, music with fades and crossfades, and 3D sound that follows entities. Played with
//! Kira; when there's no sound device (a server, a test run), sounds play silently on game
//! time, so they still start, run and finish.
//!
//! In a scene file:
//!
//! ```bsn
//! #Waterfall
//! Transform::from_xyz(4.0, 0.0, -2.0)
//! Sound { file: "audio/waterfall.ogg", looping: true, spatial: true, range: 20.0 }
//! ```
//!
//! In code:
//!
//! ```ignore
//! fn jump(mut audio: Audio, actions: Res<Actions>) {
//!     if actions.just_pressed("jump") {
//!         audio.play("audio/jump.wav");
//!     }
//! }
//! fn start_level(mut audio: Audio) {
//!     audio.play_music("audio/level1.ogg", 2.0);  // crossfades from what's playing over 2 s
//! }
//! ```
//!
//! z3d.toml:
//!
//! ```toml
//! [audio]
//! volume = 1.0                      # everything
//! silent_switch = "obey"            # iPhone: quiet when the ring/silent switch is on ("ignore": play anyway)
//!
//! [audio.buses]                     # default: music, effects, voice and ui
//! music = { volume = 0.8, ducked_by = "voice", duck = 0.4 }   # quieter while voices play
//! effects = { reverb = 0.15 }       # reverb's share of the sound, 0 to 1
//! voice = { lowpass = 8000 }        # removes frequencies above (Hz); highpass removes below
//! ui = {}
//! ```

use std::collections::HashMap;
use std::path::PathBuf;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

mod engine;
mod file;
#[cfg(target_os = "ios")]
mod ios;

pub use file::SoundFile;

/// What's playing now (entity, file, bus, 3D), for agents.
#[cfg(feature = "agent")]
pub(crate) fn engine_playing(world: &World) -> Vec<(Entity, String, String, bool)> {
    engine::playing(world)
}

/// One mixer group, as z3d.toml declares it.
#[derive(Debug, Clone, PartialEq)]
pub struct BusConfig {
    pub name: String,
    /// 0 to 1.
    pub volume: f32,
    /// Lowered while any sound on this other bus plays.
    pub ducked_by: Option<String>,
    /// Its volume while ducked (a share of its own).
    pub duck: f32,
    /// Reverb's share of the sound, 0 (none) to 1.
    pub reverb: f32,
    /// Removes frequencies above this (Hz).
    pub lowpass: Option<f32>,
    /// Removes frequencies below this (Hz).
    pub highpass: Option<f32>,
}

impl BusConfig {
    fn named(name: &str) -> Self {
        BusConfig { name: name.to_string(), volume: 1.0, ducked_by: None, duck: 0.3, reverb: 0.0, lowpass: None, highpass: None }
    }
}

/// Whether the iPhone's ring/silent switch quiets the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SilentSwitch {
    /// Quiet when the switch is on silent (what most games do).
    #[default]
    Obey,
    /// Plays anyway (for games where sound is essential).
    Ignore,
}

/// z3d.toml's `[audio]`.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioConfig {
    pub volume: f32,
    pub silent_switch: SilentSwitch,
    pub buses: Vec<BusConfig>,
}

impl Default for AudioConfig {
    fn default() -> Self {
        AudioConfig { volume: 1.0, silent_switch: SilentSwitch::Obey, buses: DEFAULT_BUSES.iter().map(|b| BusConfig::named(b)).collect() }
    }
}

const DEFAULT_BUSES: [&str; 4] = ["music", "effects", "voice", "ui"];

fn number(value: &toml::Value) -> Option<f32> {
    value.as_float().or_else(|| value.as_integer().map(|i| i as f64)).map(|f| f as f32)
}

impl AudioConfig {
    pub fn from_table(table: &toml::Table) -> Result<Self, String> {
        let mut config = AudioConfig::default();
        for (key, value) in table {
            match key.as_str() {
                "volume" => config.volume = number(value).filter(|v| (0.0..=1.0).contains(v)).ok_or("[audio] volume is from 0 to 1")?,
                "silent_switch" => {
                    config.silent_switch = match value.as_str() {
                        Some("obey") => SilentSwitch::Obey,
                        Some("ignore") => SilentSwitch::Ignore,
                        _ => return Err("[audio] silent_switch is \"obey\" or \"ignore\"".into()),
                    }
                }
                "buses" => {
                    let buses = value.as_table().ok_or("[audio.buses] is a table of mixer groups")?;
                    config.buses.clear();
                    for (name, settings) in buses {
                        config.buses.push(read_bus(name, settings).map_err(|e| format!("[audio.buses] {name}: {e}"))?);
                    }
                }
                other => return Err(format!("[audio] has no `{other}`: it has volume, silent_switch and buses")),
            }
        }
        let names: Vec<&str> = config.buses.iter().map(|b| b.name.as_str()).collect();
        for bus in &config.buses {
            if bus.name == "master" {
                return Err("[audio.buses]: `master` is the bus all others go to; name yours something else".into());
            }
            if let Some(by) = &bus.ducked_by
                && !names.contains(&by.as_str())
            {
                return Err(format!("[audio.buses] {}: ducked_by = \"{by}\" isn't a bus", bus.name));
            }
        }
        Ok(config)
    }
}

fn read_bus(name: &str, value: &toml::Value) -> Result<BusConfig, String> {
    let table = value.as_table().ok_or("a bus is a table, such as { volume = 0.8 }")?;
    let mut bus = BusConfig::named(name);
    let share = |v: &toml::Value, what: &str| number(v).filter(|n| (0.0..=1.0).contains(n)).ok_or(format!("{what} is from 0 to 1"));
    let hertz = |v: &toml::Value, what: &str| number(v).filter(|n| (10.0..=24000.0).contains(n)).ok_or(format!("{what} is a frequency from 10 to 24000 Hz"));
    for (key, v) in table {
        match key.as_str() {
            "volume" => bus.volume = share(v, "volume")?,
            "ducked_by" => bus.ducked_by = Some(v.as_str().ok_or("ducked_by is another bus's name")?.to_string()),
            "duck" => bus.duck = share(v, "duck")?,
            "reverb" => bus.reverb = share(v, "reverb")?,
            "lowpass" => bus.lowpass = Some(hertz(v, "lowpass")?),
            "highpass" => bus.highpass = Some(hertz(v, "highpass")?),
            other => return Err(format!("there's no `{other}`: a bus has volume, ducked_by, duck, reverb, lowpass and highpass")),
        }
    }
    Ok(bus)
}

/// A sound an entity plays: put it in a scene file or spawn it. Changing `volume` or `speed`
/// changes the playing sound; removing the component (or the entity) stops it.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct Sound {
    /// The file, in `assets/`.
    pub file: String,
    /// The mixer group it plays on.
    pub bus: String,
    /// 0 to 1 (and beyond, louder).
    pub volume: f32,
    /// Playback speed (and pitch): 1 is normal.
    pub speed: f32,
    pub looping: bool,
    /// Plays as soon as it's loaded (otherwise when [`PlaySound`] is added).
    pub autoplay: bool,
    /// 3D: heard from the entity's position, quieter with distance.
    pub spatial: bool,
    /// For 3D sounds: the distance at which it can't be heard any more.
    pub range: f32,
    /// Seconds to fade in.
    pub fade_in: f32,
    /// Despawns the entity when the sound ends (one-shots spawned from code).
    pub despawn_when_done: bool,
}

impl Default for Sound {
    fn default() -> Self {
        Sound {
            file: String::new(),
            bus: "effects".into(),
            volume: 1.0,
            speed: 1.0,
            looping: false,
            autoplay: true,
            spatial: false,
            range: 30.0,
            fade_in: 0.0,
            despawn_when_done: false,
        }
    }
}

impl Sound {
    pub fn new(file: impl Into<String>) -> Self {
        Sound { file: file.into(), ..default() }
    }
    pub fn on(mut self, bus: impl Into<String>) -> Self {
        self.bus = bus.into();
        self
    }
    pub fn looped(mut self) -> Self {
        self.looping = true;
        self
    }
    pub fn spatial(mut self, range: f32) -> Self {
        self.spatial = true;
        self.range = range;
        self
    }
}

/// Where a sound is: on every entity with a [`Sound`].
#[derive(Component, Reflect, Debug, Clone, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct SoundStatus {
    pub state: SoundState,
    /// Seconds into the sound.
    pub position: f64,
    /// Its length in seconds (0 until loaded).
    pub duration: f64,
    /// Why it couldn't play, if it couldn't.
    pub error: Option<String>,
}

#[derive(Reflect, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SoundState {
    /// Its file is loading.
    #[default]
    Loading,
    /// Loaded, waiting for [`PlaySound`] (not autoplay).
    Ready,
    Playing,
    Paused,
    /// Fading out after [`StopSound`].
    Stopping,
    Finished,
    Failed,
}

/// Starts (or restarts) a sound that doesn't play by itself.
#[derive(Component, Default, Debug, Clone)]
pub struct PlaySound;

/// Pauses a sound while present.
#[derive(Component, Reflect, Default, Debug, Clone)]
#[reflect(Component, Default)]
pub struct PauseSound;

/// Stops a sound, fading out over `fade` seconds (then despawns it if it's
/// `despawn_when_done`).
#[derive(Component, Default, Debug, Clone)]
pub struct StopSound {
    pub fade: f32,
}

/// Where 3D sounds are heard from. Without one, the first camera hears them.
#[derive(Component, Reflect, Default, Debug, Clone)]
#[reflect(Component, Default)]
pub struct AudioListener;

/// Marks the music [`Audio::play_music`] started.
#[derive(Component, Reflect, Default, Debug, Clone)]
#[reflect(Component, Default)]
pub struct MusicTrack;

/// A mixer group while the game runs.
#[derive(Debug, Clone, PartialEq)]
pub struct BusState {
    pub config: BusConfig,
    /// The player's own volume for it, 0 to 1 (saved).
    pub player_volume: f32,
    pub muted: bool,
    /// Lowered now, because its `ducked_by` bus is playing.
    pub ducked: bool,
}

impl BusState {
    /// What it plays at: z3d.toml's volume × the player's × ducking.
    pub fn level(&self) -> f32 {
        if self.muted {
            return 0.0;
        }
        self.config.volume * self.player_volume * if self.ducked { self.config.duck } else { 1.0 }
    }
}

/// The mixer: every bus's volume (the game's and the player's), mute and ducking. Players'
/// volumes are saved for their next game.
#[derive(Resource, Debug)]
pub struct AudioMixer {
    buses: Vec<BusState>,
    /// z3d.toml's overall volume.
    volume: f32,
    /// The player's overall volume (saved).
    player_volume: f32,
    master_muted: bool,
    /// Whether sounds come out of a device (otherwise they play silently).
    device: bool,
    /// How many times each file has started playing.
    played: HashMap<String, u32>,
    save_to: Option<PathBuf>,
}

impl AudioMixer {
    fn new(config: &AudioConfig, save_to: Option<PathBuf>) -> Self {
        let mut mixer = AudioMixer {
            buses: config.buses.iter().map(|c| BusState { config: c.clone(), player_volume: 1.0, muted: false, ducked: false }).collect(),
            volume: config.volume,
            player_volume: 1.0,
            master_muted: false,
            device: false,
            played: HashMap::new(),
            save_to,
        };
        mixer.load_saved();
        mixer
    }

    pub fn buses(&self) -> &[BusState] {
        &self.buses
    }

    pub fn bus(&self, name: &str) -> Option<&BusState> {
        self.buses.iter().find(|b| b.config.name == name)
    }

    /// Everything's level: z3d.toml's volume × the player's.
    pub fn master_level(&self) -> f32 {
        if self.master_muted { 0.0 } else { self.volume * self.player_volume }
    }

    /// The player's volume for a bus (`"master"` for everything), 0 to 1.
    pub fn volume(&self, bus: &str) -> Option<f32> {
        if bus == "master" {
            return Some(self.player_volume);
        }
        self.bus(bus).map(|b| b.player_volume)
    }

    /// Sets the player's volume for a bus (`"master"` for everything), saved for their next
    /// game.
    pub fn set_volume(&mut self, bus: &str, volume: f32) -> Result<(), String> {
        let volume = volume.clamp(0.0, 1.0);
        if bus == "master" {
            self.player_volume = volume;
        } else {
            self.bus_mut(bus)?.player_volume = volume;
        }
        self.save();
        Ok(())
    }

    pub fn set_muted(&mut self, bus: &str, muted: bool) -> Result<(), String> {
        if bus == "master" {
            self.master_muted = muted;
        } else {
            self.bus_mut(bus)?.muted = muted;
        }
        Ok(())
    }

    pub fn muted(&self, bus: &str) -> bool {
        if bus == "master" { self.master_muted } else { self.bus(bus).is_some_and(|b| b.muted) }
    }

    /// Whether sounds come out of a sound device (false: they play silently, as on a server).
    pub fn has_device(&self) -> bool {
        self.device
    }

    /// How many times a file has started playing since the game started.
    pub fn times_played(&self, file: &str) -> u32 {
        self.played.get(file).copied().unwrap_or(0)
    }

    pub fn played(&self) -> &HashMap<String, u32> {
        &self.played
    }

    fn bus_mut(&mut self, name: &str) -> Result<&mut BusState, String> {
        let names: Vec<String> = self.buses.iter().map(|b| b.config.name.clone()).collect();
        self.buses.iter_mut().find(|b| b.config.name == name).ok_or_else(|| format!("there's no bus `{name}`; the buses are master, {}", names.join(", ")))
    }

    fn load_saved(&mut self) {
        let Some(table) = self.save_to.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| t.parse::<toml::Table>().ok()) else {
            return;
        };
        let Some(volumes) = table.get("volumes").and_then(|v| v.as_table()) else { return };
        for (bus, volume) in volumes {
            if let Some(volume) = number(volume) {
                let volume = volume.clamp(0.0, 1.0);
                if bus == "master" {
                    self.player_volume = volume;
                } else if let Some(state) = self.buses.iter_mut().find(|b| &b.config.name == bus) {
                    state.player_volume = volume;
                }
            }
        }
    }

    fn save(&self) {
        let Some(path) = &self.save_to else { return };
        let mut volumes = toml::Table::new();
        volumes.insert("master".into(), toml::Value::Float(self.player_volume as f64));
        for bus in &self.buses {
            volumes.insert(bus.config.name.clone(), toml::Value::Float(bus.player_volume as f64));
        }
        let mut table = toml::Table::new();
        table.insert("volumes".into(), toml::Value::Table(volumes));
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = format!("# The player's own volumes (0 to 1). Delete this file to undo them.\n{table}");
        if let Err(e) = std::fs::write(path, text) {
            warn!("Couldn't save the player's volumes to {}: {e}", path.display());
        }
    }
}

/// Plays sounds and music from game code.
#[derive(SystemParam)]
pub struct Audio<'w, 's> {
    commands: Commands<'w, 's>,
    music: Query<'w, 's, Entity, With<MusicTrack>>,
}

impl Audio<'_, '_> {
    /// Plays a sound once on the effects bus.
    pub fn play(&mut self, file: impl Into<String>) -> Entity {
        self.commands.spawn((Sound { despawn_when_done: true, ..Sound::new(file) }, Name::new("Sound"))).id()
    }

    /// Plays a sound once on a bus.
    pub fn play_on(&mut self, bus: impl Into<String>, file: impl Into<String>) -> Entity {
        self.commands.spawn((Sound { despawn_when_done: true, ..Sound::new(file).on(bus) }, Name::new("Sound"))).id()
    }

    /// Plays a sound once, heard from a position in the world.
    pub fn play_at(&mut self, file: impl Into<String>, position: Vec3) -> Entity {
        self.commands
            .spawn((Sound { despawn_when_done: true, ..Sound::new(file).spatial(30.0) }, Transform::from_translation(position), Name::new("Sound")))
            .id()
    }

    /// Plays music (looping, on the music bus), crossfading from the music playing now over
    /// `crossfade` seconds.
    pub fn play_music(&mut self, file: impl Into<String>, crossfade: f32) -> Entity {
        self.stop_music(crossfade);
        let sound = Sound { fade_in: crossfade, despawn_when_done: true, ..Sound::new(file).on("music").looped() };
        self.commands.spawn((sound, MusicTrack, Name::new("Music"))).id()
    }

    /// Fades the music out over `fade` seconds.
    pub fn stop_music(&mut self, fade: f32) {
        for music in &self.music {
            self.commands.entity(music).remove::<MusicTrack>().insert(StopSound { fade });
        }
    }
}

/// z3d's audio.
pub struct AudioPlugin {
    pub config: AudioConfig,
    /// Where players' volumes are kept.
    pub save_to: Option<PathBuf>,
    /// No sound device: sounds play silently (servers, tests, agents' headless runs).
    pub silent: bool,
}

impl Plugin for AudioPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<(Sound, SoundStatus, PauseSound, AudioListener, MusicTrack)>()
            .init_asset::<SoundFile>()
            .register_asset_loader(file::SoundFileLoader)
            .insert_resource(AudioMixer::new(&self.config, self.save_to.clone()));
        engine::build(app, &self.config, self.silent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_audio_settings() {
        let config = AudioConfig::from_table(&"volume = 0.5\n[buses]\nmusic = { volume = 0.8, ducked_by = \"voice\", duck = 0.4 }\nvoice = { lowpass = 8000 }".parse().unwrap()).unwrap();
        assert_eq!(config.volume, 0.5);
        assert_eq!(config.buses.len(), 2);
        assert_eq!(config.buses[0].ducked_by.as_deref(), Some("voice"));
        assert_eq!(config.buses[1].lowpass, Some(8000.0));
        assert_eq!(AudioConfig::from_table(&toml::Table::new()).unwrap().buses.len(), 4, "the default buses");
        let error = |text: &str| AudioConfig::from_table(&text.parse().unwrap()).unwrap_err();
        assert!(error("[buses]\nmusic = { ducked_by = \"talk\" }").contains("isn't a bus"));
        assert!(error("[buses]\nmusic = { volum = 1 }").contains("there's no `volum`"));
        assert!(error("volume = 2").contains("from 0 to 1"));
    }
}
