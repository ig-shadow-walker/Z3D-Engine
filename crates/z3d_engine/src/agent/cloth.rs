//! `z3d cloth`: the running game's cloth.
//!
//! - `z3d.cloth` (`{ "entity": "<address>" }` for one) → every cloth (its file and mesh, what
//!   simulates it, its vertices, how many are held, its colliders, how stretched it is, how
//!   fast it moves, whether it has settled, how many vertices are inside its body shapes, or
//!   why it can't run), the wind, and whether cloth is drawn over the game. For one cloth,
//!   also its collider shapes and the fitted ones as `[[collider]]` lines of a cloth file.
//! - `z3d.cloth_set` with `show` (true/false: draw cloth over the game), `wind` (any of
//!   `direction`, `speed`, `gusts`, `gust_seconds`, `turbulence`, `drift`), or `entity` with `reset`
//!   (true) or `enabled` (true/false).
//! - `z3d.cloth_check` with `files` (each `path` and `source`): reads cloth files as the game
//!   would; each one's error.

use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::cloth::colliders::to_def;
use crate::cloth::draw::ClothDebug;
use crate::cloth::{Cloth, ClothDef, ClothRun, ClothStatus, ResetCloth, Wind};

fn err(message: impl ToString) -> BrpError {
    BrpError::internal(message)
}

fn rounded(value: f32) -> f64 {
    (f64::from(value) * 1000.0).round() / 1000.0
}

/// `z3d.cloth`.
pub fn cloth(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let only = match params.as_ref().and_then(|p| p.get("entity")).and_then(Value::as_str) {
        Some(address) => {
            let entity = super::find_entity(world, address).map_err(err)?;
            if world.get::<Cloth>(entity).is_none() {
                return Err(err(format!("{address} has no Cloth")));
            }
            Some(entity)
        }
        None => None,
    };
    Ok(describe(world, only))
}

fn describe(world: &mut World, only: Option<Entity>) -> Value {
    let mut query = world.query::<(Entity, &Cloth, &ClothStatus)>();
    let found: Vec<(Entity, Cloth, ClothStatus)> = query.iter(world).filter(|(e, ..)| only.is_none_or(|o| o == *e)).map(|(e, c, s)| (e, c.clone(), s.clone())).collect();
    let mut cloths = Vec::new();
    for (entity, cloth, status) in found {
        let mut one = json!({
            "address": super::address_of(world, entity),
            "file": cloth.file,
            "mesh": cloth.mesh,
            "sim": cloth.sim,
            "enabled": cloth.enabled,
            "ready": status.ready,
            "error": status.error,
            "solver": status.solver,
            "vertices": status.vertices,
            "shown_vertices": status.shown_vertices,
            "triangles": status.triangles,
            "pinned": status.pinned,
            "loose": status.loose,
            "colliders": status.colliders,
            "world": status.world,
            "self_distance": rounded(status.self_distance),
            "stretch": rounded(status.stretch),
            "mean_stretch": rounded(status.mean_stretch),
            "speed": rounded(status.speed),
            "settled": status.settled,
            "asleep": status.asleep,
            "inside_body": status.inside_body,
            "steps": status.steps,
        });
        if let Some(live) = world.get::<ClothRun>(entity).and_then(|run| run.live.as_deref()) {
            one["area"] = json!(rounded(live.model.area));
            one["weight"] = json!(rounded(live.model.mass));
            if only.is_some() {
                let mut shapes = Vec::new();
                let mut fitted = String::new();
                for collider in &live.colliders {
                    let def = to_def(collider.bone.as_deref(), collider.shape, collider.offset, collider.rotation);
                    if collider.fitted {
                        if !fitted.is_empty() {
                            fitted.push('\n');
                        }
                        fitted += &def.to_toml();
                    }
                    shapes.push(json!({
                        "bone": def.bone,
                        "shape": format!("{:?}", def.shape).to_lowercase(),
                        "radius": rounded(def.radius),
                        "length": rounded(def.length),
                        "size": def.size.map(rounded),
                        "offset": def.offset.map(rounded),
                        "rotation": def.rotation.map(rounded),
                        "fitted": collider.fitted,
                    }));
                }
                one["shapes"] = json!(shapes);
                one["fitted_toml"] = json!(fitted);
            }
        }
        cloths.push(one);
    }
    let wind = world.resource::<Wind>();
    json!({
        "cloths": cloths,
        "wind": {
            "direction": wind.direction.to_array().map(rounded),
            "speed": rounded(wind.speed),
            "gusts": rounded(wind.gusts),
            "gust_seconds": rounded(wind.gust_seconds),
            "turbulence": rounded(wind.turbulence),
            "drift": rounded(wind.drift),
        },
        "shown": world.resource::<ClothDebug>().show,
    })
}

/// `z3d.cloth_set`. Returns what `z3d.cloth` does afterwards (for the entity, when one was given).
pub fn cloth_set(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let mut did = false;
    if let Some(show) = params["show"].as_bool() {
        world.resource_mut::<ClothDebug>().show = show;
        did = true;
    }
    if let Some(change) = params["wind"].as_object() {
        let mut wind = world.resource::<Wind>().clone();
        for (key, value) in change {
            let number = || value.as_f64().map(|v| v as f32).ok_or_else(|| err(format!("wind {key}: a number")));
            match key.as_str() {
                "direction" => {
                    let parts: Vec<f32> = value.as_array().into_iter().flatten().filter_map(|v| v.as_f64()).map(|v| v as f32).collect();
                    let [x, y, z] = parts[..] else { return Err(err("wind direction: three numbers, such as [1, 0, 0]")) };
                    wind.direction = Vec3::new(x, y, z);
                }
                "speed" => wind.speed = number()?,
                "gusts" => wind.gusts = number()?,
                "gust_seconds" => wind.gust_seconds = number()?,
                "turbulence" => wind.turbulence = number()?,
                "drift" => wind.drift = number()?,
                other => return Err(err(format!("the wind has no `{other}`: it has direction, speed, gusts, gust_seconds, turbulence and drift"))),
            }
        }
        wind.check().map_err(|e| err(format!("wind {e}")))?;
        *world.resource_mut::<Wind>() = wind;
        did = true;
    }
    let mut only = None;
    if let Some(address) = params["entity"].as_str() {
        let entity = super::find_entity(world, address).map_err(err)?;
        if world.get::<Cloth>(entity).is_none() {
            return Err(err(format!("{address} has no Cloth")));
        }
        if params["reset"].as_bool() == Some(true) {
            world.trigger(ResetCloth { entity });
        } else if let Some(enabled) = params["enabled"].as_bool() {
            world.get_mut::<Cloth>(entity).unwrap().enabled = enabled;
        } else {
            return Err(err("give `reset` (true) or `enabled` (true or false)"));
        }
        only = Some(entity);
        did = true;
    }
    if !did {
        return Err(err("give `show` (true or false), `wind`, or `entity` with `reset` or `enabled`"));
    }
    world.flush();
    Ok(describe(world, only))
}

/// `z3d.cloth_check`.
pub fn cloth_check(In(params): In<Option<Value>>, _world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let files = params["files"].as_array().ok_or_else(|| err("give the cloth `files`, each with its `path` and `source`"))?;
    let results: Vec<Value> = files
        .iter()
        .map(|f| {
            let path = f["path"].as_str().unwrap_or("");
            match ClothDef::parse(f["source"].as_str().unwrap_or("")) {
                Ok(def) => json!({ "path": path, "error": null, "files": [], "pins": def.pins_something() }),
                Err(error) => json!({ "path": path, "error": error, "files": [] }),
            }
        })
        .collect();
    Ok(json!({ "files": results }))
}
