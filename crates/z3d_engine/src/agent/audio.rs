//! `z3d audio`: the game's mixer and sounds, and changing them while it runs.
//!
//! - `z3d.audio` → whether there's a sound device, the master and every bus (the game's
//!   volume, the player's, the level it plays at, muted, ducked, effects), every sound
//!   (entity, file, bus, state, position, length) and how often each file has played.
//! - `z3d.audio_set`:
//!   - `{ "bus": "music", "volume": 0.5 }` (the player's volume, saved), `{ "bus": "music",
//!     "muted": true }` (`"master"` for everything);
//!   - `{ "play": "audio/jump.wav", "bus": "effects", "at": [0, 1, 0], "looping": false }`;
//!   - `{ "music": "audio/theme.ogg", "crossfade": 2 }`;
//!   - `{ "stop": "<entity address>" | "music" | "all", "fade": 0.5 }`.

use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::audio::{AudioMixer, MusicTrack, Sound, SoundStatus, StopSound};

fn err(message: impl ToString) -> BrpError {
    BrpError::internal(message)
}

/// `z3d.audio`.
pub fn audio(In(_): In<Option<Value>>, world: &mut World) -> BrpResult {
    Ok(describe(world))
}

fn describe(world: &mut World) -> Value {
    let playing = crate::audio::engine_playing(world);
    let mut sounds = world.query::<(Entity, &Sound, Option<&SoundStatus>, Has<MusicTrack>)>();
    let list: Vec<(Entity, Sound, Option<SoundStatus>, bool)> = sounds.iter(world).map(|(e, s, st, m)| (e, s.clone(), st.cloned(), m)).collect();
    let sounds: Vec<Value> = list
        .into_iter()
        .map(|(entity, sound, status, music)| {
            let status = status.unwrap_or_default();
            json!({
                "address": super::address_of(world, entity),
                "file": sound.file,
                "bus": sound.bus,
                "state": format!("{:?}", status.state),
                "position": (status.position * 100.0).round() / 100.0,
                "duration": (status.duration * 100.0).round() / 100.0,
                "volume": sound.volume,
                "looping": sound.looping,
                "spatial": sound.spatial && playing.iter().any(|(e, .., spatial)| *e == entity && *spatial),
                "music": music,
                "error": status.error,
            })
        })
        .collect();
    let Some(mixer) = world.get_resource::<AudioMixer>() else {
        return json!({ "device": false, "buses": [], "sounds": sounds });
    };
    let buses: Vec<Value> = mixer
        .buses()
        .iter()
        .map(|b| {
            json!({
                "name": b.config.name,
                "volume": b.config.volume,
                "player_volume": b.player_volume,
                "level": (b.level() * 1000.0).round() / 1000.0,
                "muted": b.muted,
                "ducked": b.ducked,
                "ducked_by": b.config.ducked_by,
                "reverb": b.config.reverb,
                "lowpass": b.config.lowpass,
                "highpass": b.config.highpass,
            })
        })
        .collect();
    json!({
        "device": mixer.has_device(),
        "master": { "player_volume": mixer.volume("master"), "level": mixer.master_level(), "muted": mixer.muted("master") },
        "buses": buses,
        "sounds": sounds,
        "played": mixer.played(),
    })
}

fn number(value: &Value) -> Option<f32> {
    value.as_f64().map(|f| f as f32)
}

/// `z3d.audio_set`. Returns what `z3d.audio` does afterwards.
pub fn audio_set(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let fade = number(&params["fade"]).unwrap_or(0.3);
    if let Some(bus) = params["bus"].as_str().filter(|_| params["play"].is_null()) {
        let mut mixer = world.get_resource_mut::<AudioMixer>().ok_or_else(|| err("the game has no audio"))?;
        if let Some(volume) = number(&params["volume"]) {
            mixer.set_volume(bus, volume).map_err(err)?;
        }
        if let Some(muted) = params["muted"].as_bool() {
            mixer.set_muted(bus, muted).map_err(err)?;
        }
    } else if let Some(file) = params["play"].as_str() {
        let mut sound = Sound::new(file);
        if let Some(bus) = params["bus"].as_str() {
            sound.bus = bus.to_string();
        }
        sound.looping = params["looping"].as_bool().unwrap_or(false);
        sound.despawn_when_done = !sound.looping;
        if let Some(volume) = number(&params["volume"]) {
            sound.volume = volume;
        }
        let mut entity = world.spawn(Name::new(format!("Sound {file}")));
        if let Some(at) = params["at"].as_array() {
            let at: Vec<f32> = at.iter().filter_map(number).collect();
            sound.spatial = true;
            entity.insert(Transform::from_xyz(at.first().copied().unwrap_or(0.0), at.get(1).copied().unwrap_or(0.0), at.get(2).copied().unwrap_or(0.0)));
        }
        entity.insert(sound);
    } else if let Some(file) = params["music"].as_str() {
        let crossfade = number(&params["crossfade"]).unwrap_or(1.0);
        stop_music(world, crossfade);
        let sound = Sound { fade_in: crossfade, despawn_when_done: true, ..Sound::new(file).on("music").looped() };
        world.spawn((sound, MusicTrack, Name::new("Music")));
    } else if let Some(what) = params["stop"].as_str() {
        match what {
            "music" => stop_music(world, fade),
            "all" => {
                let all: Vec<Entity> = world.query_filtered::<Entity, With<Sound>>().iter(world).collect();
                for entity in all {
                    world.entity_mut(entity).insert(StopSound { fade });
                }
            }
            address => {
                let entity = super::find_entity(world, address).map_err(err)?;
                if world.get::<Sound>(entity).is_none() {
                    return Err(err(format!("{address} plays no sound")));
                }
                world.entity_mut(entity).insert(StopSound { fade });
            }
        }
    } else {
        return Err(err("give a `bus` (with `volume` or `muted`), or `play`, `music` or `stop`"));
    }
    Ok(describe(world))
}

fn stop_music(world: &mut World, fade: f32) {
    let music: Vec<Entity> = world.query_filtered::<Entity, With<MusicTrack>>().iter(world).collect();
    for entity in music {
        world.entity_mut(entity).remove::<MusicTrack>().insert(StopSound { fade });
    }
}
