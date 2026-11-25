//! `z3d anim`: the running game's animation.
//!
//! - `z3d.anim` (`{ "entity": "<address>" }` for one) → every animator (its file or model,
//!   whether it's playing or why not, its params, each layer's state, how far through, what's
//!   fading out and the clips showing with their weights, the latest events, the clips there
//!   are, the model's bones), every tween (field, progress, done, error) and every IK solver.
//! - `z3d.anim_set` with `entity` and one of: `{ "set": { "speed": 3 } }` (params),
//!   `{ "trigger": "jump" }`, `{ "state": "run", "layer": "base", "fade": 0.2 }` (go there,
//!   whatever the transitions say), `{ "speed": 0.5 }` (the animator's playback speed).

use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::animation::{AnimatorRun, Animator, AnimatorStatus, LookAt, Reach, Tween, Tweens};
#[cfg(feature = "3d")]
use crate::animation::Rig;

fn err(message: impl ToString) -> BrpError {
    BrpError::internal(message)
}

fn round(v: f32) -> f64 {
    (v as f64 * 1000.0).round() / 1000.0
}

/// `z3d.anim`.
pub fn anim(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let only = match params.as_ref().and_then(|p| p.get("entity")).and_then(Value::as_str) {
        Some(address) => Some(super::find_entity(world, address).map_err(err)?),
        None => None,
    };
    Ok(describe(world, only))
}

fn describe(world: &mut World, only: Option<Entity>) -> Value {
    let mut animators = world.query::<(Entity, &Animator, &AnimatorStatus, Option<&AnimatorRun>)>();
    let found: Vec<(Entity, Animator, AnimatorStatus, Vec<String>)> = animators
        .iter(world)
        .filter(|(e, ..)| only.is_none_or(|o| o == *e))
        .map(|(e, a, s, run)| {
            let mut bones: Vec<String> = match run.map(|r| &r.rig) {
                #[cfg(feature = "3d")]
                Some(Rig::Model(rig)) => rig.bones.keys().cloned().collect(),
                _ => Vec::new(),
            };
            bones.sort();
            (e, a.clone(), s.clone(), bones)
        })
        .collect();
    let mut list = Vec::new();
    for (entity, animator, status, bones) in found {
        let mut params: Vec<(&String, &f32)> = animator.params.iter().collect();
        params.sort_by(|a, b| a.0.cmp(b.0));
        list.push(json!({
            "address": super::address_of(world, entity),
            "file": animator.file,
            "model": animator.model,
            "play": animator.play,
            "speed": animator.speed,
            "ready": status.ready,
            "error": status.error,
            "warnings": status.warnings,
            "params": params.into_iter().map(|(k, v)| (k.clone(), json!(round(*v)))).collect::<serde_json::Map<_, _>>(),
            "layers": status.layers.iter().map(|l| json!({
                "name": l.name,
                "state": l.state,
                "time": l.time,
                "fading": l.fading,
                "weight": l.weight,
                "clips": l.clips.iter().map(|(c, w)| json!({ "clip": c, "weight": w })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "events": status.events,
            "clips": status.clips,
            "bones": bones,
        }));
    }
    let mut tween_list = Vec::new();
    let mut tweens = world.query::<(Entity, Option<&Tween>, Option<&Tweens>)>();
    let found: Vec<(Entity, Vec<Tween>)> = tweens
        .iter(world)
        .filter(|(e, ..)| only.is_none_or(|o| o == *e))
        .filter_map(|(e, one, many)| {
            let all: Vec<Tween> = one.cloned().into_iter().chain(many.map(|m| m.0.clone()).unwrap_or_default()).collect();
            (!all.is_empty()).then_some((e, all))
        })
        .collect();
    for (entity, all) in found {
        let address = super::address_of(world, entity);
        for t in all {
            let progress = if t.duration > 0.0 { ((t.elapsed - t.delay).max(0.0) / t.duration) as f64 } else { 1.0 };
            tween_list.push(json!({
                "address": address,
                "field": t.field,
                "to": format!("{:?}", t.to),
                "progress": (progress * 1000.0).round() / 1000.0,
                "repeat": format!("{:?}", t.repeat),
                "done": t.done,
                "error": t.error,
            }));
        }
    }
    let mut ik = Vec::new();
    let mut solvers = world.query::<(Entity, Option<&LookAt>, Option<&Reach>)>();
    let found: Vec<(Entity, Option<LookAt>, Option<Reach>)> = solvers
        .iter(world)
        .filter(|(e, l, r)| (l.is_some() || r.is_some()) && only.is_none_or(|o| o == *e))
        .map(|(e, l, r)| (e, l.cloned(), r.cloned()))
        .collect();
    for (entity, look, reach) in found {
        let address = super::address_of(world, entity);
        if let Some(l) = look {
            ik.push(json!({ "address": address, "kind": "look_at", "bone": l.bone, "target": l.target, "point": [l.point.x, l.point.y, l.point.z], "weight": l.weight }));
        }
        if let Some(r) = reach {
            ik.push(json!({ "address": address, "kind": "reach", "bone": r.bone, "target": r.target, "point": [r.point.x, r.point.y, r.point.z], "weight": r.weight }));
        }
    }
    json!({ "animators": list, "tweens": tween_list, "ik": ik })
}

/// `z3d.anim_set`. Returns what `z3d.anim` does for the entity afterwards.
pub fn anim_set(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let address = params["entity"].as_str().ok_or_else(|| err("which animator: `entity`"))?;
    let entity = super::find_entity(world, address).map_err(err)?;
    if world.get::<Animator>(entity).is_none() {
        return Err(err(format!("{address} has no Animator")));
    }
    let known = |world: &World, name: &str| -> Result<(), BrpError> {
        let run = world.get::<AnimatorRun>(entity);
        let Some(def) = run.and_then(|r| r.def.clone()) else { return Ok(()) };
        if def.param(name).is_none() {
            let names: Vec<&str> = def.params.iter().map(|p| p.name.as_str()).collect();
            return Err(err(format!("there's no param `{name}` (params: {})", if names.is_empty() { "none".into() } else { names.join(", ") })));
        }
        Ok(())
    };
    if let Some(values) = params["set"].as_object() {
        for (name, value) in values {
            known(world, name)?;
            let v = value.as_f64().map(|v| v as f32).or_else(|| value.as_bool().map(|b| if b { 1.0 } else { 0.0 })).ok_or_else(|| err(format!("{name}: a number or true/false")))?;
            world.get_mut::<Animator>(entity).unwrap().set(name, v);
        }
    } else if let Some(name) = params["trigger"].as_str() {
        known(world, name)?;
        world.get_mut::<Animator>(entity).unwrap().trigger(name);
    } else if let Some(state) = params["state"].as_str() {
        let layer = params["layer"].as_str().unwrap_or("base");
        let fade = params["fade"].as_f64().unwrap_or(0.0) as f32;
        crate::animation::go_to_state(world, entity, layer, state, fade).map_err(err)?;
    } else if let Some(speed) = params["speed"].as_f64() {
        world.get_mut::<Animator>(entity).unwrap().speed = speed as f32;
    } else {
        return Err(err("give `set` (params), `trigger`, `state` or `speed`"));
    }
    Ok(describe(world, Some(entity)))
}

/// `z3d.anim_check`: reads animation files (`files`: each `path` and `source`) as the game
/// would. Returns each one's error, and the files it names (its model, clip files, sheet).
pub fn anim_check(In(params): In<Option<Value>>, _world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let files = params["files"].as_array().ok_or_else(|| err("give the animation `files`, each with its `path` and `source`"))?;
    let results: Vec<Value> = files
        .iter()
        .map(|f| {
            let path = f["path"].as_str().unwrap_or("");
            match crate::animation::AnimDef::parse(f["source"].as_str().unwrap_or("")) {
                Ok(def) => {
                    let named: Vec<String> = def.model.iter().chain(&def.clip_files).chain(def.sheet.as_ref().map(|s| &s.image)).cloned().collect();
                    json!({ "path": path, "error": null, "files": named })
                }
                Err(error) => json!({ "path": path, "error": error, "files": [] }),
            }
        })
        .collect();
    Ok(json!({ "files": results }))
}
