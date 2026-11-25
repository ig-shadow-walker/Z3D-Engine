//! `z3d light`: the running game's 2D lighting.
//!
//! - `z3d.light` → the lit cameras (ambient, whether they show the light map alone), every light
//!   (where, colour, brightness, reach, cone, shadows), how many shapes cast shadows, and the
//!   budget. With `{ "at": [x, y] }` or `{ "at": "<address>" }`: how lit that point is.
//! - `z3d.light_set`: `{ "light_map": true }` (lit cameras show the light map alone, for
//!   pictures of the lighting), `{ "ambient": [r, g, b] }`.

use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::light2d::{Light2d, Lighting2d};

fn err(message: impl ToString) -> BrpError {
    BrpError::internal(message)
}

fn r(v: f32) -> f64 {
    (v as f64 * 1000.0).round() / 1000.0
}

/// `z3d.light`.
pub fn light(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    if let Some(at) = params.get("at") {
        let point = match at {
            Value::String(address) => {
                let e = super::find_entity(world, address).map_err(err)?;
                world.get::<GlobalTransform>(e).map(|g| g.translation().truncate()).ok_or_else(|| err(format!("{address} has no position")))?
            }
            Value::Array(l) if l.len() >= 2 => Vec2::new(l[0].as_f64().unwrap_or(0.0) as f32, l[1].as_f64().unwrap_or(0.0) as f32),
            _ => return Err(err("`at` is [x, y] or an entity's address")),
        };
        let c = crate::light2d::light_at(world, point);
        let level = 0.2126 * c.red + 0.7152 * c.green + 0.0722 * c.blue;
        return Ok(json!({ "at": [r(point.x), r(point.y)], "color": [r(c.red), r(c.green), r(c.blue)], "level": r(level) }));
    }
    describe(world)
}

fn describe(world: &mut World) -> BrpResult {
    let mut cameras = world.query::<(Entity, &Lighting2d)>();
    let cams: Vec<(Entity, Lighting2d)> = cameras.iter(world).map(|(e, l)| (e, l.clone())).collect();
    let mut cam_list = Vec::new();
    for (e, l) in cams {
        let a = l.ambient.to_linear();
        cam_list.push(json!({ "address": super::address_of(world, e), "ambient": [r(a.red), r(a.green), r(a.blue)], "light_map": l.show_light_map }));
    }
    let mut lights = world.query::<(Entity, &Light2d, &GlobalTransform)>();
    let found: Vec<(Entity, Light2d, Vec3)> = lights.iter(world).map(|(e, l, g)| (e, l.clone(), g.translation())).collect();
    let mut list = Vec::new();
    for (e, l, at) in found {
        let c = l.color.to_linear();
        list.push(json!({
            "address": super::address_of(world, e),
            "at": [r(at.x), r(at.y)],
            "color": [r(c.red), r(c.green), r(c.blue)],
            "intensity": r(l.intensity),
            "radius": r(l.radius),
            "cone": r(l.cone),
            "shadows": l.shadows,
        }));
    }
    let shapes = world.get_resource::<crate::light2d::Scene2dInfo>().map_or(0, |s| s.occluders);
    let budget = world.get_resource::<crate::render::RenderPresets>().map(|p| p.settings().light_2d);
    Ok(json!({
        "cameras": cam_list,
        "lights": list,
        "shadow_shapes": shapes,
        "budget": budget.map(|b| json!({ "resolution": b.resolution, "max_lights": b.max_lights })),
    }))
}

/// `z3d.light_set`.
pub fn light_set(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let mut cameras = world.query::<&mut Lighting2d>();
    if cameras.iter(world).next().is_none() {
        return Err(err("no camera is lit: add Lighting2d to a Camera2d"));
    }
    if let Some(show) = params["light_map"].as_bool() {
        for mut l in cameras.iter_mut(world) {
            l.show_light_map = show;
        }
    } else if let Some(a) = params["ambient"].as_array() {
        let v: Vec<f32> = a.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect();
        if v.len() != 3 {
            return Err(err("ambient is [r, g, b]"));
        }
        for mut l in cameras.iter_mut(world) {
            l.ambient = Color::srgb(v[0], v[1], v[2]);
        }
    } else {
        return Err(err("give `light_map` (true or false) or `ambient` ([r, g, b])"));
    }
    describe(world)
}
