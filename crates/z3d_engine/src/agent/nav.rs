//! `z3d nav`: the running game's navigation.
//!
//! - `z3d.nav` (`{ "entity": "<address>" }` for one agent) → the settings, each kind's mesh
//!   (tiles, polygons), whether it's built (and tiles still building), problems, and every
//!   agent: kind, state, where it is and is going, distance left, its path's next corners.
//! - `z3d.nav_set`: `{ "show": true }` (draw the mesh and paths over the game), `{ "entity":
//!   "Guard", "to": "Door" | [x, y, z] | null }` (send an agent somewhere, or stop it),
//!   `{ "path": { "from": "Guard" | [x, y, z], "to": ..., "kind": "default" } }` (a path between
//!   two places: its points, length and whether it gets there).

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::navigation::{NavAgent, NavAgentStatus, NavDebug, NavTarget, NavWorld, Navigation};

fn err(message: impl ToString) -> BrpError {
    BrpError::internal(message)
}

fn r(v: f32) -> f64 {
    (v as f64 * 1000.0).round() / 1000.0
}

fn round(v: Vec3) -> [f64; 3] {
    [(v.x as f64 * 100.0).round() / 100.0, (v.y as f64 * 100.0).round() / 100.0, (v.z as f64 * 100.0).round() / 100.0]
}

/// `z3d.nav`.
pub fn nav(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let only = match params.as_ref().and_then(|p| p.get("entity")).and_then(Value::as_str) {
        Some(address) => Some(super::find_entity(world, address).map_err(err)?),
        None => None,
    };
    describe(world, only)
}

fn describe(world: &mut World, only: Option<Entity>) -> BrpResult {
    let Some(nav) = world.get_resource::<NavWorld>() else {
        return Err(err("the game has no navigation (add a [navigation] table to z3d.toml)"));
    };
    let c = &nav.config;
    let kinds: Vec<Value> = crate::navigation::stats(nav)
        .into_iter()
        .zip(&c.kinds)
        .map(|((name, tiles, polys), k)| json!({ "name": name, "radius": r(k.radius), "height": r(k.height), "climb": r(k.climb), "slope": r(k.slope), "avoid": k.avoid, "tiles": tiles, "polygons": polys }))
        .collect();
    let summary = json!({
        "dimensions": if c.two_d { 2 } else { 3 },
        "cell": r(c.cell),
        "tile": c.tile,
        "areas": c.areas.iter().map(|(n, cost)| json!({ "name": n, "cost": r(*cost) })).collect::<Vec<_>>(),
        "built": nav.built,
        "building": nav.pending,
        "bounds": nav.bounds.map(|(a, b)| [round(c.from_recast(a, 0.0)), round(c.from_recast(b, 0.0))]),
        "kinds": kinds,
        "problems": nav.errors,
        "shown": world.get_resource::<NavDebug>().is_some_and(|d| d.show),
    });
    let mut query = world.query::<(Entity, &NavAgent, &NavAgentStatus, &GlobalTransform)>();
    let found: Vec<(Entity, NavAgent, NavAgentStatus, Vec3)> = query.iter(world).filter(|(e, ..)| only.is_none_or(|o| o == *e)).map(|(e, a, s, g)| (e, a.clone(), s.clone(), g.translation())).collect();
    let mut agents = Vec::new();
    for (entity, agent, status, at) in found {
        agents.push(json!({
            "address": super::address_of(world, entity),
            "kind": if agent.kind.is_empty() { "default".to_string() } else { agent.kind.clone() },
            "state": format!("{:?}", status.state),
            "at": round(at),
            "target": status.target.map(round),
            "asked": match &agent.target { NavTarget::None => json!(null), NavTarget::Point(p) => json!(round(*p)), NavTarget::Entity(n) => json!(n) },
            "distance": (status.distance as f64 * 100.0).round() / 100.0,
            "speed": (status.velocity.length() as f64 * 100.0).round() / 100.0,
            "path": status.path.iter().map(|p| round(*p)).collect::<Vec<_>>(),
            "partial": status.partial,
            "mode": format!("{:?}", agent.mode),
        }));
    }
    let mut out = summary;
    out["agents"] = json!(agents);
    Ok(out)
}

/// A place: an entity's address (its position) or [x, y, z].
fn place(world: &mut World, value: &Value) -> Result<Vec3, BrpError> {
    if let Some(address) = value.as_str() {
        let e = super::find_entity(world, address).map_err(err)?;
        return world.get::<GlobalTransform>(e).map(|g| g.translation()).ok_or_else(|| err(format!("{address} has no position")));
    }
    let list: Vec<f32> = value.as_array().ok_or_else(|| err("a place is an entity's address or [x, y, z]"))?.iter().filter_map(|v| v.as_f64().map(|f| f as f32)).collect();
    match list.len() {
        2 => Ok(Vec3::new(list[0], list[1], 0.0)),
        3 => Ok(Vec3::new(list[0], list[1], list[2])),
        _ => Err(err("a place is an entity's address or [x, y, z]")),
    }
}

/// `z3d.nav_set`.
pub fn nav_set(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    if world.get_resource::<NavWorld>().is_none() {
        return Err(err("the game has no navigation (add a [navigation] table to z3d.toml)"));
    }
    if let Some(show) = params["show"].as_bool() {
        world.resource_mut::<NavDebug>().show = show;
        return describe(world, None);
    }
    if let Some(p) = params.get("path") {
        let from = place(world, &p["from"])?;
        let to = place(world, &p["to"])?;
        let kind = p["kind"].as_str().unwrap_or("").to_string();
        let path = world.run_system_once(move |nav: Navigation| nav.path(from, to, &kind)).map_err(err)?;
        return Ok(match path {
            Some(path) => json!({ "from": round(from), "to": round(to), "found": true, "complete": path.complete, "length": (path.length() as f64 * 100.0).round() / 100.0, "points": path.points.iter().map(|q| round(*q)).collect::<Vec<_>>() }),
            None => json!({ "from": round(from), "to": round(to), "found": false, "complete": false }),
        });
    }
    let address = params["entity"].as_str().ok_or_else(|| err("give `show`, `path`, or an agent's `entity` with `to`"))?;
    let entity = super::find_entity(world, address).map_err(err)?;
    if world.get::<NavAgent>(entity).is_none() {
        return Err(err(format!("{address} has no NavAgent")));
    }
    let target = match &params["to"] {
        Value::Null => NavTarget::None,
        Value::String(name) => NavTarget::Entity(name.clone()),
        other => NavTarget::Point(place(world, other)?),
    };
    world.get_mut::<NavAgent>(entity).unwrap().target = target;
    describe(world, Some(entity))
}
