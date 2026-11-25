//! `z3d fx`: the running game's particle effects.
//!
//! - `z3d.fx` (`{ "entity": "<address>" }` for one) → every effect (its file, CPU or GPU, 2D or
//!   3D, particles alive and the most it holds, its time, whether it's emitting, held back by
//!   the budget, or why it can't play), the budget and how much of it is used, and the starter
//!   effects.
//! - `z3d.fx_set` with `entity` and `play` (true/false), `burst` (a count), `restart` or `speed`.
//! - `z3d.fx_check` with `files` (each `path` and `source`): reads effect files as the game
//!   would; each one's error, and the files it names.

use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::particles::{BurstParticles, EffectDef, PRESETS, ParticleStatus, Particles, RestartParticles};

fn err(message: impl ToString) -> BrpError {
    BrpError::internal(message)
}

/// `z3d.fx`.
pub fn fx(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let only = match params.as_ref().and_then(|p| p.get("entity")).and_then(Value::as_str) {
        Some(address) => Some(super::find_entity(world, address).map_err(err)?),
        None => None,
    };
    Ok(describe(world, only))
}

fn describe(world: &mut World, only: Option<Entity>) -> Value {
    let mut query = world.query::<(Entity, &Particles, &ParticleStatus)>();
    let found: Vec<(Entity, Particles, ParticleStatus)> = query.iter(world).map(|(e, p, s)| (e, p.clone(), s.clone())).collect();
    let (mut cpu, mut gpu) = (0u32, 0u32);
    for (_, _, s) in &found {
        if s.gpu {
            gpu += s.alive;
        } else {
            cpu += s.alive;
        }
    }
    let budget = world.get_resource::<crate::render::RenderPresets>().map(|p| p.settings().particles);
    let mut effects = Vec::new();
    for (entity, particles, status) in found.into_iter().filter(|(e, ..)| only.is_none_or(|o| o == *e)) {
        effects.push(json!({
            "address": super::address_of(world, entity),
            "file": particles.file,
            "playing": particles.playing,
            "speed": particles.speed,
            "ready": status.ready,
            "error": status.error,
            "gpu": status.gpu,
            "two_d": status.two_d,
            "alive": status.alive,
            "capacity": status.capacity,
            "time": (status.time * 100.0).round() / 100.0,
            "emitting": status.emitting,
            "limited": status.limited,
            "collisions": status.collisions,
        }));
    }
    json!({
        "effects": effects,
        "alive": { "cpu": cpu, "gpu": gpu },
        "budget": budget.map(|b| json!({ "cpu": b.cpu, "gpu": b.gpu })),
        "presets": PRESETS.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
    })
}

/// `z3d.fx_set`. Returns what `z3d.fx` does for the entity afterwards.
pub fn fx_set(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let address = params["entity"].as_str().ok_or_else(|| err("which effect: `entity`"))?;
    let entity = super::find_entity(world, address).map_err(err)?;
    if world.get::<Particles>(entity).is_none() {
        return Err(err(format!("{address} has no Particles")));
    }
    if let Some(play) = params["play"].as_bool() {
        world.get_mut::<Particles>(entity).unwrap().playing = play;
    } else if let Some(count) = params["burst"].as_u64() {
        if world.get::<ParticleStatus>(entity).is_some_and(|s| s.gpu) {
            return Err(err(format!("{address} is a GPU effect, which can't burst on demand: give it [emit] bursts, or make it a CPU effect")));
        }
        world.trigger(BurstParticles { entity, count: count as u32 });
    } else if params["restart"].as_bool() == Some(true) {
        world.trigger(RestartParticles { entity });
    } else if let Some(speed) = params["speed"].as_f64() {
        world.get_mut::<Particles>(entity).unwrap().speed = speed as f32;
    } else {
        return Err(err("give `play` (true or false), `burst` (a count), `restart` or `speed`"));
    }
    world.flush();
    Ok(describe(world, Some(entity)))
}

/// `z3d.fx_check`.
pub fn fx_check(In(params): In<Option<Value>>, _world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let files = params["files"].as_array().ok_or_else(|| err("give the effect `files`, each with its `path` and `source`"))?;
    let results: Vec<Value> = files
        .iter()
        .map(|f| {
            let path = f["path"].as_str().unwrap_or("");
            match EffectDef::parse(f["source"].as_str().unwrap_or("")) {
                Ok(def) => json!({ "path": path, "error": null, "files": def.files() }),
                Err(error) => json!({ "path": path, "error": error, "files": [] }),
            }
        })
        .collect();
    Ok(json!({ "files": results }))
}
