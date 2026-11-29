//! `z3d terrain`: the running game's terrain, looked at and edited live (Terrain3D's editor as
//! commands; see `crate::terrain::edit`).
//!
//! - `z3d.terrain` → the terrain (the first, or `{ "entity": "<address>" }`): its folder, region
//!   size and spacing, regions (and which are unsaved), bounds, height range, textures, stats,
//!   undo and redo depth and the brushes there are. `{ "at": [x, z] }` → one point instead:
//!   height, normal, slope, region, the control map's fields, the texture that shows, colour and
//!   roughness.
//! - `z3d.terrain_set`, one of:
//!   - `{ "edit": { "tool": "raise", "points": [[x, z], ...], "size": 10, ... } }`: a brush stroke
//!     (tools: raise, lower, smooth, flatten, height, slope, paint, color, roughness, wetness,
//!     hole, navigation, auto; see [`edit_settings`] for every setting);
//!   - `{ "undo": true }`, `{ "redo": true }`;
//!   - `{ "save": true }`: writes the changed regions to the terrain's files;
//!   - `{ "region": { "add": [x, z] } }` or `{ "region": { "remove": [x, z] } }` (the region
//!     under that point; `"location": [rx, rz]` names one by its location);
//!   - `{ "instances": { "points": [[x, z], ...], "mesh": "grass", "size": 10, "density": 0.5,
//!     "erase": false } }`: adds instances of a mesh in a circle at each point by the
//!     instancer's scatter rules (any [`ScatterRules`] key in `rules`), or removes them
//!     (`erase`; without `mesh`, every mesh's); undoable;
//!   - `{ "scatter": { "rules": [...], "reload": true } }`: a recipe's scatter rules (see
//!     [`scatter_rules`]).
//!
//! Either picks its terrain by `entity` (an address) or `source` (its folder in assets/,
//! `terrain/hills`); by default the first.
//!
//! Places are `[x, z]`, `[x, y, z]` (y is a height, for slopes) or an entity's address.

use std::collections::HashMap;
use std::path::PathBuf;

use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::terrain::brush::{BUILT_IN, Brush};
use crate::terrain::edit::{self, Edit, History, Op, Step, Tool};
use crate::terrain::format::{self, location_to_string};
use crate::terrain::instancer::Area;
use crate::terrain::scatter::ScatterRules;
use crate::terrain::{Terrain, TerrainData, TerrainHandle};

fn err(message: impl ToString) -> BrpError {
    BrpError::internal(message)
}

fn r(v: f32) -> Value {
    if v.is_finite() { json!((v as f64 * 1000.0).round() / 1000.0) } else { Value::Null }
}

/// Each terrain's undo history, and the brushes read so far.
#[derive(Resource, Default)]
struct TerrainEdits {
    histories: HashMap<AssetId<TerrainData>, History>,
    brushes: HashMap<String, Brush>,
}

/// Where the game's brushes can be: the terrain pack's, then the game's own.
const BRUSH_FOLDERS: [&str; 2] = ["assets/packs/terrain/brushes", "assets/brushes"];

/// The terrain asked for: its entity, component and loaded data's handle.
fn find(world: &mut World, params: &Value) -> Result<(Entity, Terrain, Option<Handle<TerrainData>>), BrpError> {
    let only = match params.get("entity").and_then(Value::as_str) {
        Some(address) => Some(super::find_entity(world, address).map_err(err)?),
        None => None,
    };
    // `source`: the terrain from that folder (`terrain/hills`).
    let source = params.get("source").and_then(Value::as_str).map(|s| s.trim_end_matches("/terrain.toml").trim_end_matches('/').to_string());
    let mut query = world.query::<(Entity, &Terrain, Option<&TerrainHandle>)>();
    let all: Vec<(Entity, Terrain, Option<Handle<TerrainData>>)> = query.iter(world).map(|(e, t, h)| (e, t.clone(), h.map(|h| h.0.clone()))).collect();
    let matches = |(e, t, _): &&(Entity, Terrain, Option<Handle<TerrainData>>)| {
        only.is_none_or(|o| o == *e) && source.as_ref().is_none_or(|s| t.source.trim_end_matches("/terrain.toml").trim_end_matches('/') == s)
    };
    if let Some(found) = all.iter().find(matches) {
        return Ok(found.clone());
    }
    if only.is_some() {
        return Err(err("that entity has no Terrain"));
    }
    if let Some(source) = source
        && !all.is_empty()
    {
        let names: Vec<&str> = all.iter().map(|(_, t, _)| t.source.as_str()).collect();
        return Err(err(format!("the running game has no terrain from assets/{source} (its terrains: {})", names.join(", "))));
    }
    Err(err("the game has no terrain: put `Terrain { source: \"terrain/<name>\" }` in a scene (`z3d terrain new <name>` makes one)"))
}

/// The loaded data's id, or why there's none yet.
fn loaded(world: &World, handle: &Option<Handle<TerrainData>>, terrain: &Terrain) -> Result<AssetId<TerrainData>, BrpError> {
    let handle = handle.as_ref().ok_or_else(|| err("the terrain hasn't started loading yet; try again in a moment"))?;
    if world.resource::<Assets<TerrainData>>().get(handle).is_none() {
        let path = terrain.settings_path();
        let why = match world.resource::<AssetServer>().get_load_state(handle) {
            Some(bevy::asset::LoadState::Failed(e)) => format!("assets/{path} didn't load: {e}"),
            _ => format!("assets/{path} is still loading; try again in a moment"),
        };
        return Err(err(why));
    }
    Ok(handle.id())
}

/// The terrain's folder on disk (the game runs in its project's folder).
fn folder(terrain: &Terrain) -> PathBuf {
    let path = terrain.settings_path();
    let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    PathBuf::from("assets").join(dir)
}

/// A place: an entity's address (its position) or [x, z] / [x, y, z]. A missing height is NaN.
fn place(world: &mut World, value: &Value) -> Result<Vec3, BrpError> {
    if let Some(address) = value.as_str() {
        let e = super::find_entity(world, address).map_err(err)?;
        let p = world.get::<GlobalTransform>(e).map(|g| g.translation()).ok_or_else(|| err(format!("{address} has no position")))?;
        return Ok(Vec3::new(p.x, f32::NAN, p.z));
    }
    let list: Vec<f32> = value.as_array().ok_or_else(|| err("a place is [x, z], [x, y, z] or an entity's address"))?.iter().filter_map(|v| v.as_f64().map(|f| f as f32)).collect();
    match list.len() {
        2 => Ok(Vec3::new(list[0], f32::NAN, list[1])),
        3 => Ok(Vec3::new(list[0], list[1], list[2])),
        _ => Err(err("a place is [x, z], [x, y, z] or an entity's address")),
    }
}

/// `z3d.terrain`.
pub fn terrain(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let (entity, terrain, handle) = find(world, &params)?;
    if let Some(at) = params.get("at").filter(|v| !v.is_null()) {
        let p = place(world, at)?;
        let id = loaded(world, &handle, &terrain)?;
        let assets = world.resource::<Assets<TerrainData>>();
        return Ok(point(assets.get(id).expect("checked"), p));
    }
    summary(world, entity, &terrain, &handle)
}

/// One point of the terrain.
fn point(data: &TerrainData, p: Vec3) -> Value {
    let p = Vec3::new(p.x, 0.0, p.z);
    let Some(control) = data.control(p) else {
        return json!({ "at": [r(p.x), r(p.z)], "region": null, "on_terrain": false });
    };
    let normal = data.normal(p);
    let slope = if normal.is_finite() { normal.angle_between(Vec3::Y).to_degrees() } else { f32::NAN };
    let color = data.color(p).unwrap_or(crate::terrain::data::COLOR_DEFAULT);
    let shows = data.texture_id(p);
    json!({
        "at": [r(p.x), r(p.z)],
        "on_terrain": true,
        "region": location_to_string(data.region_location(p)),
        "pixel": [data.world_to_pixel(p).x, data.world_to_pixel(p).y],
        "height": r(data.surface_height(p)),
        "pixel_height": r(data.height(p)),
        "normal": if normal.is_finite() { json!([r(normal.x), r(normal.y), r(normal.z)]) } else { Value::Null },
        "slope": r(slope),
        "hole": control.hole(),
        "navigation": control.navigation(),
        "auto": control.auto(),
        "base": control.base(),
        "overlay": control.overlay(),
        "blend": r(control.blend()),
        "uv_angle": control.angle(),
        "uv_scale": control.uv_scale(),
        "shows": if shows.is_finite() { json!({ "base": shows.x as u32, "overlay": shows.y as u32, "blend": r(shows.z) }) } else { Value::Null },
        "color": [color[0], color[1], color[2]],
        // -1 (wet) to 1 (rough), 0 no change.
        "roughness": ((color[3] as f64 / 255.0 - 0.5) * 200.0).round() / 100.0,
    })
}

/// The brushes there are: the built-in ones and every PNG in the brush folders.
fn brush_names() -> Vec<String> {
    let mut names: Vec<String> = BUILT_IN.iter().map(|s| s.to_string()).collect();
    for dir in BRUSH_FOLDERS {
        let mut found: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".png")).map(str::to_string))
            .collect();
        found.sort();
        for name in found {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

fn summary(world: &mut World, entity: Entity, terrain: &Terrain, handle: &Option<Handle<TerrainData>>) -> BrpResult {
    let address = super::address_of(world, entity);
    let base = json!({ "address": address, "source": terrain.source, "folder": folder(terrain), "brushes": brush_names() });
    let id = match loaded(world, handle, terrain) {
        Ok(id) => id,
        Err(e) => {
            let mut out = base;
            out["loaded"] = json!(false);
            out["problem"] = json!(e.message);
            return Ok(out);
        }
    };
    let (undo, redo) = world.get_resource::<TerrainEdits>().and_then(|e| e.histories.get(&id)).map_or((0, 0), History::depth);
    let data = world.resource::<Assets<TerrainData>>().get(id).expect("checked");
    let size = data.region_size() as f32 * data.vertex_spacing();
    let regions: Vec<Value> = data
        .regions()
        .map(|reg| {
            json!({
                "name": location_to_string(reg.location),
                "location": [reg.location.x, reg.location.y],
                "modified": reg.modified,
                "height_range": [r(reg.height_range.x), r(reg.height_range.y)],
            })
        })
        .collect();
    let bounds = data.bounds().map(|(corner, pixels)| {
        let min = corner.as_vec2() * data.vertex_spacing();
        let max = min + pixels.as_vec2() * data.vertex_spacing();
        json!({ "min": [r(min.x), r(min.y)], "max": [r(max.x), r(max.y)] })
    });
    let textures: Vec<String> = if data.settings.textures.is_empty() {
        ["rock", "grass", "dirt", "snow"].iter().map(|s| format!("{s} (built in)")).collect()
    } else {
        data.settings.textures.iter().enumerate().map(|(i, t)| if t.name.is_empty() { format!("texture {i}") } else { t.name.clone() }).collect()
    };
    // Counts over every pixel (skipped on huge terrains, where it would take a while).
    let pixels: usize = data.regions().map(|reg| reg.control.len()).sum();
    let stats = if pixels <= 64 << 20 {
        let (mut holes, mut nav, mut auto) = (0usize, 0usize, 0usize);
        let mut bases = [0usize; 32];
        for reg in data.regions() {
            for &c in &reg.control {
                let c = crate::terrain::Control(c);
                holes += c.hole() as usize;
                nav += c.navigation() as usize;
                if c.auto() {
                    auto += 1;
                } else {
                    bases[c.base() as usize] += 1;
                }
            }
        }
        let painted: Vec<Value> = bases.iter().enumerate().filter(|(_, n)| **n > 0).map(|(id, n)| json!({ "texture": id, "pixels": n })).collect();
        json!({ "pixels": pixels, "holes": holes, "navigation": nav, "autoshader": auto, "painted": painted })
    } else {
        json!({ "pixels": pixels })
    };
    let range = data.height_range();
    let mut out = base;
    out["loaded"] = json!(true);
    out["region_size"] = json!(data.region_size());
    out["vertex_spacing"] = r(data.vertex_spacing());
    out["region_metres"] = r(size);
    out["regions"] = json!(regions);
    out["unsaved"] = json!(data.regions().filter(|reg| reg.modified).map(|reg| location_to_string(reg.location)).collect::<Vec<_>>());
    out["bounds"] = bounds.unwrap_or(Value::Null);
    out["height_range"] = json!([r(range.x), r(range.y)]);
    out["textures"] = json!(textures);
    out["auto_shader"] = json!(data.settings.material.auto_shader);
    out["meshes"] = json!(data.settings.meshes.iter().enumerate().map(|(i, m)| json!({ "id": i, "name": m.name, "instances": data.instance_count(Some(i as u32)) })).collect::<Vec<_>>());
    out["stats"] = stats;
    out["undo"] = json!(undo);
    out["redo"] = json!(redo);
    Ok(out)
}

/// `z3d.terrain_set`.
pub fn terrain_set(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let (entity, terrain, handle) = find(world, &params)?;
    let id = loaded(world, &handle, &terrain)?;
    world.init_resource::<TerrainEdits>();
    if let Some(e) = params.get("edit").filter(|v| v.is_object()) {
        return edit_stroke(world, id, e);
    }
    if params["undo"].as_bool() == Some(true) || params["redo"].as_bool() == Some(true) {
        let undo = params["undo"].as_bool() == Some(true);
        let done = world.resource_scope(|world, mut edits: Mut<TerrainEdits>| {
            let history = edits.histories.entry(id).or_default();
            let mut assets = world.resource_mut::<Assets<TerrainData>>();
            let mut data = assets.get_mut(id).expect("checked");
            if undo { history.undo(&mut data) } else { history.redo(&mut data) }
        });
        let (u, rd) = world.resource::<TerrainEdits>().histories.get(&id).map_or((0, 0), History::depth);
        let what = if undo { "undo" } else { "redo" };
        if !done {
            return Err(err(format!("there's nothing to {what}")));
        }
        return Ok(json!({ "done": what, "undo": u, "redo": rd, "height_range": range(world, id) }));
    }
    if let Some(request) = params.get("instances").filter(|v| v.is_object()) {
        return instances(world, id, request);
    }
    if let Some(scatter) = params.get("scatter").filter(|v| v.is_object()) {
        return scatter_rules(world, &terrain, id, scatter);
    }
    if params["save"].as_bool() == Some(true) {
        let dir = folder(&terrain);
        let mut assets = world.resource_mut::<Assets<TerrainData>>();
        // Untracked: saving changes nothing on screen, so the maps aren't sent again.
        let data = assets.get_mut_untracked(id).expect("checked");
        let saved: Vec<String> = data.regions().filter(|reg| reg.modified).map(|reg| location_to_string(reg.location)).collect();
        format::save(data, &dir, true).map_err(err)?;
        return Ok(json!({ "saved": saved, "folder": dir }));
    }
    if let Some(region) = params.get("region").filter(|v| v.is_object()) {
        let (adding, target) = match (region.get("add"), region.get("remove")) {
            (Some(at), None) => (true, at.clone()),
            (None, Some(at)) => (false, at.clone()),
            _ => return Err(err("give `region` either `add` or `remove`: a place, or true with `location` [rx, rz]")),
        };
        let location = if let Some(l) = region.get("location").and_then(Value::as_array) {
            let v: Vec<i32> = l.iter().filter_map(|n| n.as_i64().map(|n| n as i32)).collect();
            if v.len() != 2 {
                return Err(err("a region's location is [rx, rz]"));
            }
            IVec2::new(v[0], v[1])
        } else {
            let p = place(world, &target)?;
            world.resource::<Assets<TerrainData>>().get(id).expect("checked").region_location(Vec3::new(p.x, 0.0, p.z))
        };
        let step = {
            let mut assets = world.resource_mut::<Assets<TerrainData>>();
            let mut data = assets.get_mut(id).expect("checked");
            if adding { edit::add_region(&mut data, location) } else { edit::remove_region(&mut data, location) }
        }
        .map_err(err)?;
        world.resource_mut::<TerrainEdits>().histories.entry(id).or_default().push(step);
        return summary(world, entity, &terrain, &handle);
    }
    Err(err("give `edit` (a brush stroke), `instances`, `undo`, `redo`, `save`, `region` or `scatter`"))
}

fn range(world: &World, id: AssetId<TerrainData>) -> Value {
    let range = world.resource::<Assets<TerrainData>>().get(id).map_or(Vec2::ZERO, TerrainData::height_range);
    json!([r(range.x), r(range.y)])
}

/// The tools by name, as Terrain3D's tool and operation (an `erase` or `mode` can change the
/// operation; see [`edit_settings`]).
fn tool(name: &str) -> Option<(Tool, Op)> {
    Some(match name {
        "raise" => (Tool::Sculpt, Op::Add),
        "lower" => (Tool::Sculpt, Op::Subtract),
        "smooth" => (Tool::Sculpt, Op::Average),
        "slope" => (Tool::Sculpt, Op::Gradient),
        "flatten" | "height" => (Tool::Height, Op::Add),
        "paint" => (Tool::Texture, Op::Replace),
        "color" | "colour" => (Tool::Color, Op::Add),
        "roughness" | "wetness" => (Tool::Roughness, Op::Add),
        "hole" | "holes" => (Tool::Holes, Op::Add),
        "navigation" | "nav" => (Tool::Navigation, Op::Add),
        "auto" | "autoshader" => (Tool::Autoshader, Op::Add),
        _ => return None,
    })
}

/// The edit a request describes. Settings (all optional but `tool` and `points`):
/// `size` (metres across), `strength`, `falloff` (0-1), `gamma` (0.1-2), `brush` (a built-in
/// brush or a PNG's name in `assets/packs/terrain/brushes`), `angle` (degrees), `spin` and
/// `jitter` (0-1), `slope` ([min, max] degrees), `height` (flatten/height), `texture` (paint;
/// colour's `on_texture` filter), `mode` (paint: replace, spray, erase, smooth; colour and
/// roughness: add, erase, smooth), `uv_angle`, `uv_scale` (paint), `color` ([r, g, b] 0-1 or
/// "#rrggbb"), `roughness` (-1 to 1) or `wetness` (0-1), `erase` (holes, navigation, auto:
/// take away), `on_texture`, `margin`, `auto_regions`, `seed`, `repeat` (dabs at each point) and
/// `spacing` (metres between dabs along the points; default a quarter of the size).
pub fn edit_settings(world: &mut World, request: &Value) -> Result<(Edit, String), BrpError> {
    let name = request["tool"].as_str().ok_or_else(|| err("which tool: `tool` (raise, lower, smooth, flatten, height, slope, paint, color, roughness, wetness, hole, navigation, auto)"))?;
    let (t, mut op) = tool(name).ok_or_else(|| err(format!("there's no tool `{name}`: raise, lower, smooth, flatten, height, slope, paint, color, roughness, wetness, hole, navigation or auto")))?;
    let erase = request["erase"].as_bool() == Some(true);
    if let Some(mode) = request["mode"].as_str() {
        op = match (t, mode) {
            (Tool::Texture, "replace" | "base") => Op::Replace,
            (Tool::Texture, "spray" | "add" | "blend") => Op::Add,
            (Tool::Texture | Tool::Color | Tool::Roughness, "erase") => Op::Subtract,
            (Tool::Texture | Tool::Color | Tool::Roughness, "smooth") => Op::Average,
            (Tool::Color | Tool::Roughness, "add" | "paint") => Op::Add,
            _ => return Err(err(format!("`{name}` has no mode `{mode}` (paint: replace, spray, erase, smooth; color and roughness: add, erase, smooth)"))),
        };
    } else if erase && matches!(t, Tool::Texture | Tool::Color | Tool::Roughness | Tool::Holes | Tool::Navigation | Tool::Autoshader) {
        op = Op::Subtract;
    }
    let mut e = Edit::new(t, op);
    let f = |key: &str| request[key].as_f64().map(|v| v as f32);
    if let Some(v) = f("size") {
        e.size = v;
    }
    if let Some(v) = f("strength") {
        e.strength = v;
    }
    if let Some(v) = f("falloff") {
        e.falloff = v;
    }
    if let Some(v) = f("gamma") {
        e.gamma = v;
    }
    if let Some(v) = f("angle") {
        e.angle = v;
    }
    if let Some(v) = f("spin") {
        e.spin = v;
    }
    if let Some(v) = f("jitter") {
        e.jitter = v;
    }
    if let Some(v) = f("height") {
        e.height = v;
    }
    if let Some(v) = f("uv_angle") {
        e.uv_angle = Some(v);
    }
    if let Some(v) = f("uv_scale") {
        e.uv_scale = Some(v);
    }
    if let Some(v) = f("roughness") {
        e.roughness = v;
    }
    if let Some(v) = f("wetness") {
        e.roughness = -v;
    } else if name == "wetness" && f("roughness").is_none() {
        e.roughness = -1.0;
    }
    if let Some(v) = request["texture"].as_u64() {
        e.texture = v as u32;
    }
    if let Some(v) = request["on_texture"].as_u64() {
        e.on_texture = Some(v as u32);
    }
    if let Some(v) = request["margin"].as_i64() {
        e.margin = v as i32;
    }
    if let Some(v) = request["auto_regions"].as_bool() {
        e.auto_regions = v;
    }
    if let Some(v) = request["seed"].as_u64() {
        e.seed = v;
    }
    if let Some(slope) = request["slope"].as_array() {
        let v: Vec<f32> = slope.iter().filter_map(|n| n.as_f64().map(|n| n as f32)).collect();
        if v.len() != 2 {
            return Err(err("`slope` is [min, max] in degrees"));
        }
        e.slope = Vec2::new(v[0], v[1]);
    }
    match &request["color"] {
        Value::Null => {}
        Value::String(hex) => e.color = parse_hex(hex).ok_or_else(|| err(format!("`{hex}` isn't a colour: #rrggbb or [r, g, b] from 0 to 1")))?,
        Value::Array(list) => {
            let v: Vec<f32> = list.iter().filter_map(|n| n.as_f64().map(|n| n as f32)).collect();
            if v.len() != 3 {
                return Err(err("`color` is [r, g, b] from 0 to 1, or \"#rrggbb\""));
            }
            e.color = [v[0], v[1], v[2]];
        }
        _ => return Err(err("`color` is [r, g, b] from 0 to 1, or \"#rrggbb\"")),
    }
    if t == Tool::Color && request["color"].is_null() && op == Op::Add {
        return Err(err("give the `color` to paint ([r, g, b] from 0 to 1, or \"#rrggbb\")"));
    }
    if name == "height" && request["height"].is_null() {
        return Err(err("give the `height` to set (in metres), or use `flatten`, which takes the ground's height under the first point"));
    }
    if let Some(brush) = request["brush"].as_str() {
        e.brush = load_brush(world, brush)?;
    }
    Ok((e, name.to_string()))
}

fn parse_hex(text: &str) -> Option<[f32; 3]> {
    let hex = text.trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok().map(|b| b as f32 / 255.0);
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// A brush by name: built in, or a PNG in the brush folders (or a path in assets/).
fn load_brush(world: &mut World, name: &str) -> Result<Brush, BrpError> {
    if let Some(b) = Brush::built_in(name) {
        return Ok(b);
    }
    if let Some(b) = world.resource::<TerrainEdits>().brushes.get(name) {
        return Ok(b.clone());
    }
    let file = name.strip_suffix(".png").unwrap_or(name);
    let mut candidates: Vec<PathBuf> = BRUSH_FOLDERS.iter().map(|d| PathBuf::from(d).join(format!("{file}.png"))).collect();
    candidates.push(PathBuf::from("assets").join(format!("{file}.png")));
    let Some(path) = candidates.iter().find(|p| p.is_file()) else {
        let names = brush_names().join(", ");
        return Err(err(format!("there's no brush `{name}`: the brushes are {names} (`z3d pack add terrain` adds Terrain3D's)")));
    };
    let bytes = std::fs::read(path).map_err(|e| err(format!("couldn't read {}: {e}", path.display())))?;
    let brush = Brush::from_png(&bytes).map_err(|e| err(format!("{}: {e}", path.display())))?;
    world.resource_mut::<TerrainEdits>().brushes.insert(name.to_string(), brush.clone());
    Ok(brush)
}

fn edit_stroke(world: &mut World, id: AssetId<TerrainData>, request: &Value) -> BrpResult {
    let (mut e, name) = edit_settings(world, request)?;
    let mut points = Vec::new();
    match &request["points"] {
        Value::Array(list) if !list.is_empty() && !list[0].is_number() => {
            for p in list {
                points.push(place(world, p)?);
            }
        }
        Value::Null => return Err(err("give the brush's `points`: [[x, z], ...] (or [x, y, z], or entities' addresses)")),
        other => points.push(place(world, other)?),
    }
    let data = world.resource::<Assets<TerrainData>>().get(id).expect("checked");
    let ground = |p: Vec3| -> f32 {
        let h = data.surface_height(Vec3::new(p.x, 0.0, p.z));
        if h.is_finite() { h } else { data.settings.material.ground_level }
    };
    if name == "flatten" && request["height"].is_null() {
        // Terrain3D's height tool picks the height where the stroke starts.
        e.height = if points[0].y.is_finite() { points[0].y } else { ground(points[0]) };
    }
    if e.op == Op::Gradient {
        if points.len() < 2 {
            return Err(err("a slope goes between two points: give `points` [[x, z], [x, z]] (or [x, y, z] to set their heights)"));
        }
        let (first, last) = (points[0], points[points.len() - 1]);
        let a = Vec3::new(first.x, if first.y.is_finite() { first.y } else { ground(first) }, first.z);
        let b = Vec3::new(last.x, if last.y.is_finite() { last.y } else { ground(last) }, last.z);
        e.gradient = Some((a, b));
    }
    let spacing = request["spacing"].as_f64().map_or(e.size * 0.25, |s| s as f32);
    let repeat = request["repeat"].as_u64().unwrap_or(1).clamp(1, 1000) as usize;
    let flat: Vec<Vec3> = points.iter().map(|p| Vec3::new(p.x, 0.0, p.z)).collect();
    let mut dabs = edit::dabs(&flat, spacing);
    if repeat > 1 {
        dabs = dabs.iter().flat_map(|d| std::iter::repeat_n(*d, repeat)).collect();
    }
    let step: Step = {
        let mut assets = world.resource_mut::<Assets<TerrainData>>();
        let mut data = assets.get_mut(id).expect("checked");
        edit::stroke(&mut data, &e, &dabs)
    };
    let touched: Vec<String> = step.locations().map(location_to_string).collect();
    let added: Vec<String> = step.added().into_iter().map(location_to_string).collect();
    let changed = !step.is_empty();
    world.resource_mut::<TerrainEdits>().histories.entry(id).or_default().push(step);
    let (undo, redo) = world.resource::<TerrainEdits>().histories.get(&id).map_or((0, 0), History::depth);
    let data = world.resource::<Assets<TerrainData>>().get(id).expect("checked");
    Ok(json!({
        "tool": name,
        "dabs": dabs.len(),
        "changed": changed,
        "regions": touched,
        "added": added,
        "height": (e.tool == Tool::Height).then(|| r(e.height)),
        "gradient": e.gradient.map(|(a, b)| json!([[r(a.x), r(a.y), r(a.z)], [r(b.x), r(b.y), r(b.z)]])),
        "point": point(data, flat[0]),
        "height_range": range(world, id),
        "undo": undo,
        "redo": redo,
    }))
}

/// `{ "scatter": { "rules": [...], "reload": true } }`: scatters instances by recipe rules
/// (each a `mesh`, its id or name in terrain.toml's [[meshes]], and the instancer's
/// [`ScatterRules`]), replacing that mesh's instances, after putting the rest back on the
/// ground; then saves. With `reload`, the terrain is first read again from its files (as `z3d
/// terrain generate` just wrote them), so the scatter is on the new land.
fn scatter_rules(world: &mut World, terrain: &Terrain, id: AssetId<TerrainData>, request: &Value) -> BrpResult {
    let dir = folder(terrain);
    let rules = request["rules"].as_array().cloned().unwrap_or_default();
    let mut placed = Vec::new();
    let moved = {
        let mut assets = world.resource_mut::<Assets<TerrainData>>();
        let mut data = assets.get_mut(id).expect("checked");
        if request["reload"].as_bool() == Some(true) {
            let mut fresh = format::load_dir(&dir).map_err(err)?;
            fresh.textures_albedo = data.textures_albedo.clone();
            fresh.textures_normal = data.textures_normal.clone();
            *data = fresh;
        }
        let moved = data.update_transforms(Area::Everywhere);
        for (i, rule) in rules.iter().enumerate() {
            let mut table = rule.as_object().cloned().ok_or_else(|| err(format!("scatter rule {} isn't a table", i + 1)))?;
            let mesh = mesh_id(&data, &table.remove("mesh").unwrap_or(Value::Null)).map_err(|e| err(format!("scatter rule {}: {}", i + 1, e.message)))?;
            let scatter: ScatterRules = serde_json::from_value(Value::Object(table)).map_err(|e| err(format!("scatter rule {}: {e}", i + 1)))?;
            let cleared = data.clear_instances(mesh);
            let n = crate::terrain::scatter::scatter(&mut data, mesh, &scatter).map_err(err)?;
            placed.push(json!({ "mesh": data.settings.meshes[mesh as usize].name, "id": mesh, "placed": n, "replaced": cleared }));
        }
        format::save(&mut data, &dir, true).map_err(err)?;
        moved
    };
    // The regions were replaced: the old undo steps no longer fit them.
    if request["reload"].as_bool() == Some(true) {
        world.resource_mut::<TerrainEdits>().histories.remove(&id);
    }
    Ok(json!({ "meshes": placed, "moved": moved, "folder": dir }))
}

/// A mesh by id or name in terrain.toml's [[meshes]].
fn mesh_id(data: &TerrainData, value: &Value) -> Result<u32, BrpError> {
    let found = match value {
        Value::Number(n) => n.as_u64().map(|n| n as u32).filter(|m| (*m as usize) < data.settings.meshes.len()),
        Value::String(name) => data.settings.meshes.iter().position(|m| m.name == *name).map(|p| p as u32),
        _ => None,
    };
    found.ok_or_else(|| {
        let names: Vec<String> = data.settings.meshes.iter().enumerate().map(|(i, m)| format!("{i} {}", m.name)).collect();
        err(format!("no such mesh in terrain.toml's [[meshes]] ({})", if names.is_empty() { "it has none".to_string() } else { names.join(", ") }))
    })
}

/// `{ "instances": ... }`: instances added or removed with a round brush at each point.
fn instances(world: &mut World, id: AssetId<TerrainData>, request: &Value) -> BrpResult {
    let mut points = Vec::new();
    match &request["points"] {
        Value::Array(list) if !list.is_empty() && !list[0].is_number() => {
            for p in list {
                points.push(place(world, p)?);
            }
        }
        Value::Null => return Err(err("give the brush's `points`: [[x, z], ...]")),
        other => points.push(place(world, other)?),
    }
    let size = request["size"].as_f64().unwrap_or(10.0).clamp(0.1, 4096.0) as f32;
    let density = request["density"].as_f64().unwrap_or(0.0) as f32;
    let erase = request["erase"].as_bool() == Some(true);
    let mut rules: ScatterRules = match &request["rules"] {
        Value::Null => ScatterRules::default(),
        v => serde_json::from_value(v.clone()).map_err(|e| err(format!("`rules`: {e}")))?,
    };
    if let Some(seed) = request["seed"].as_u64() {
        rules.seed = seed;
    }
    let flat: Vec<Vec3> = points.iter().map(|p| Vec3::new(p.x, 0.0, p.z)).collect();
    let dabs = edit::dabs(&flat, request["spacing"].as_f64().map_or(size * 0.5, |s| s as f32));
    let (step, count, mesh_name) = {
        let mut assets = world.resource_mut::<Assets<TerrainData>>();
        let mut data = assets.get_mut(id).expect("checked");
        let mesh = match &request["mesh"] {
            Value::Null if erase => None,
            Value::Null => return Err(err("which `mesh` (its id or name in terrain.toml's [[meshes]])")),
            v => Some(mesh_id(&data, v)?),
        };
        let mesh_name = mesh.map(|m| data.settings.meshes[m as usize].name.clone());
        // The regions the brush can reach.
        let r = size * 0.5;
        let mut locations = Vec::new();
        for d in &dabs {
            for corner in [Vec3::new(-r, 0.0, -r), Vec3::new(r, 0.0, -r), Vec3::new(-r, 0.0, r), Vec3::new(r, 0.0, r)] {
                let l = data.region_location(*d + corner);
                if !locations.contains(&l) {
                    locations.push(l);
                }
            }
        }
        let mut count = 0usize;
        let mut problem = None;
        let step = edit::record(&mut data, &locations, |data| {
            for (i, d) in dabs.iter().enumerate() {
                let area = Area::circle(Vec2::new(d.x, d.z), r);
                if erase {
                    count += data.remove_in(area, mesh);
                } else {
                    let mut dab_rules = rules.clone();
                    // Each dab its own random numbers, still the same for the same seed.
                    dab_rules.seed = rules.seed.wrapping_add(i as u64);
                    match data.add_at(mesh.expect("given when adding"), area, density, &dab_rules) {
                        Ok(n) => count += n,
                        Err(e) => problem = Some(e),
                    }
                }
            }
        });
        if let Some(problem) = problem {
            return Err(err(problem));
        }
        (step, count, mesh_name)
    };
    let changed = count > 0;
    if changed {
        world.resource_mut::<TerrainEdits>().histories.entry(id).or_default().push(step);
    }
    let (undo, redo) = world.resource::<TerrainEdits>().histories.get(&id).map_or((0, 0), History::depth);
    let total = world.resource::<Assets<TerrainData>>().get(id).map_or(0, |d| d.instance_count(None));
    Ok(json!({ "tool": "instances", "mesh": mesh_name, "erase": erase, "dabs": dabs.len(), "changed": changed, if erase { "removed" } else { "added" }: count, "total": total, "undo": undo, "redo": redo }))
}
