//! The finished files: every frame worked out, with pins and arms and legs baked in.

use std::collections::{BTreeMap, BTreeSet};

use glam::DMat4;
use serde_json::{Value, json};

use super::clip::{Channel, Clip};
use super::doc::Prop;
use super::pose::{Pose, channel_of};
use super::props::{self, Thing};
use super::rig::{Limb, Rig};
use super::scene::{Scene, Trs, join_glb, split_glb};

/// Something whose place is written: a node of the model, or a prop.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    Node(usize),
    Prop(usize),
}

struct Baked {
    name: String,
    seconds: Vec<f32>,
    moves: BTreeMap<(What, Channel), Vec<f64>>,
    /// A node's face weights, all of them on every frame.
    weights: BTreeMap<usize, Vec<f64>>,
}

/// How many face shapes each node's mesh has.
fn shape_counts(rig: &Rig) -> BTreeMap<usize, usize> {
    let mut out = BTreeMap::new();
    for (node, k) in rig.shapes.iter().flat_map(|s| &s.places) {
        let n = out.entry(*node).or_insert(0);
        *n = (*n).max(k + 1);
    }
    out
}

fn bake(rig: &Rig, clip: &Clip, limbs: &[Limb], held: &[(&Prop, bool)]) -> Baked {
    let mut wanted: BTreeSet<(What, Channel)> = BTreeSet::new();
    for id in clip.tracks.keys().filter(|id| id.channel != Channel::W) {
        if let Some(i) = rig.by_key.get(&id.node) {
            wanted.insert((What::Node(*i), id.channel));
        }
    }
    for l in limbs.iter().filter(|l| clip.pins.iter().any(|p| p.limb == l.id)) {
        wanted.extend(l.bones().map(|i| (What::Node(i), Channel::Q)));
    }
    for (k, _) in held.iter().enumerate().filter(|(_, (_, moves))| *moves) {
        wanted.extend([Channel::P, Channel::Q, Channel::S].map(|c| (What::Prop(k), c)));
    }
    let faces: BTreeSet<usize> = rig.shapes.iter().filter(|s| clip.tracks.keys().any(|id| id.channel == Channel::W && id.node == s.name)).flat_map(|s| s.places.iter().map(|p| p.0)).collect();
    let counts = shape_counts(rig);
    let mut out = Baked { name: clip.name.clone(), seconds: vec![], moves: wanted.iter().map(|w| (*w, vec![])).collect(), weights: faces.iter().map(|n| (*n, vec![])).collect() };
    for f in 0..=clip.length {
        out.seconds.push(f as f32 / clip.fps as f32);
        let (pose, _) = Pose::of(rig, clip, f as f64, limbs);
        let spots: Vec<Trs> = held
            .iter()
            .map(|(prop, _)| {
                let bone = pose.world[rig.by_key[&prop.bone]];
                match props::place(rig, &pose, prop, clip, f as f64) {
                    Some(m) => Trs::from_matrix(bone.inverse() * m),
                    // Gone: too small to see.
                    None => {
                        let t = props::as_child(rig, &pose, prop).unwrap_or(Trs::NONE);
                        Trs { s: t.s * 1e-4, ..t }
                    }
                }
            })
            .collect();
        for ((what, c), list) in &mut out.moves {
            let mut v = channel_of(match what {
                What::Node(i) => &pose.local[*i],
                What::Prop(k) => &spots[*k],
            }, *c);
            // Neighbouring turns go the short way round.
            if *c == Channel::Q && list.len() >= 4 && super::curve::dot(&list[list.len() - 4..], &v) < 0.0 {
                v.iter_mut().for_each(|x| *x = -*x);
            }
            list.extend(v);
        }
        for (node, list) in &mut out.weights {
            let mut w = vec![0.0; counts[node]];
            for (s, now) in rig.shapes.iter().zip(&pose.shapes) {
                for (_, k) in s.places.iter().filter(|p| p.0 == *node) {
                    w[*k] = *now;
                }
            }
            list.extend(w);
        }
    }
    out
}

/// Adds numbers to a file being written, and gives their accessor.
struct Writer<'a> {
    json: &'a mut Value,
    bin: &'a mut Vec<u8>,
}

fn grow<'a>(json: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    if !json[key].is_array() {
        json[key] = json!([]);
    }
    json[key].as_array_mut().unwrap()
}

impl Writer<'_> {
    fn floats(&mut self, values: &[f32], kind: &str, width: usize, range: bool) -> usize {
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        let start = self.bin.len();
        self.bin.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        let views = grow(self.json, "bufferViews");
        views.push(json!({ "buffer": 0, "byteOffset": start, "byteLength": values.len() * 4 }));
        let mut a = json!({ "bufferView": views.len() - 1, "componentType": 5126, "count": values.len() / width, "type": kind });
        if range {
            let edge = |pick: fn(f32, f32) -> f32, from: f32| (0..width).map(|c| values.iter().skip(c).step_by(width).copied().fold(from, pick)).collect::<Vec<_>>();
            a["min"] = json!(edge(f32::min, f32::INFINITY));
            a["max"] = json!(edge(f32::max, f32::NEG_INFINITY));
        }
        let list = grow(self.json, "accessors");
        list.push(a);
        list.len() - 1
    }

    fn animation(&mut self, b: &Baked, node_of: impl Fn(What) -> usize) {
        let all = self.floats(&b.seconds, "SCALAR", 1, true);
        let mut once = None;
        let (mut samplers, mut channels) = (vec![], vec![]);
        let last = b.seconds.len() - 1;
        let mut add = |w: &mut Self, node: usize, path: &str, values: &[f64], kind: &str, width: usize| {
            let count = values.len() / b.seconds.len();
            // What never changes needs one key. The first channel keeps them all: it says how
            // long the animation is.
            let still = !samplers.is_empty() && values.chunks_exact(count).all(|v| v.iter().zip(&values[..count]).all(|(a, b)| (a - b).abs() < 1e-7));
            let input = if still { *once.get_or_insert_with(|| w.floats(&[0.0], "SCALAR", 1, true)) } else { all };
            let end = if still { count } else { count * (last + 1) };
            let floats: Vec<f32> = values[..end].iter().map(|v| *v as f32).collect();
            let output = w.floats(&floats, kind, width, false);
            samplers.push(json!({ "input": input, "output": output, "interpolation": "LINEAR" }));
            channels.push(json!({ "sampler": samplers.len() - 1, "target": { "node": node, "path": path } }));
        };
        for ((what, c), values) in &b.moves {
            let (path, kind, width) = match c {
                Channel::Q => ("rotation", "VEC4", 4),
                Channel::P => ("translation", "VEC3", 3),
                _ => ("scale", "VEC3", 3),
            };
            add(self, node_of(*what), path, values, kind, width);
        }
        for (node, values) in &b.weights {
            add(self, node_of(What::Node(*node)), "weights", values, "SCALAR", 1);
        }
        if !channels.is_empty() {
            grow(self.json, "animations").push(json!({ "name": b.name, "samplers": samplers, "channels": channels }));
        }
    }
}

/// Just the animations: the model's node tree with its names, and no meshes. Both engines play it
/// on the model itself, and on any other character with a similar body.
pub fn motion_glb(rig: &Rig, scene: &Scene, clips: &[Clip], limbs: &[Limb]) -> Vec<u8> {
    let mut nodes: Vec<Value> = Vec::new();
    for (i, n) in scene.nodes.iter().enumerate() {
        nodes.push(json!({ "name": n.name, "translation": n.rest.p.to_array(), "rotation": n.rest.q.to_array(), "scale": n.rest.s.to_array() }));
        if let Some(p) = n.parent {
            grow(&mut nodes[p], "children").push(json!(i));
        }
    }
    let tops: Vec<usize> = (0..scene.nodes.len()).filter(|i| scene.nodes[*i].parent.is_none()).collect();
    let mut json = json!({ "asset": { "version": "2.0", "generator": "z3d animate" }, "scene": 0, "scenes": [{ "nodes": tops }], "nodes": nodes });
    let mut bin = Vec::new();
    let baked: Vec<Baked> = clips.iter().map(|c| bake(rig, c, limbs, &[])).collect();
    let mut w = Writer { json: &mut json, bin: &mut bin };
    // A node whose face moves needs face shapes for its weights to mean anything: a speck of a
    // mesh with as many of them, by the same names.
    let counts = shape_counts(rig);
    for node in baked.iter().flat_map(|b| b.weights.keys().copied()).collect::<BTreeSet<_>>() {
        let specks = w.floats(&[0.0; 9], "VEC3", 3, true);
        let names: Vec<String> = (0..counts[&node]).map(|k| rig.shapes.iter().find(|s| s.places.contains(&(node, k))).map_or_else(|| format!("shape {k}"), |s| s.name.clone())).collect();
        let targets: Vec<Value> = names.iter().map(|_| json!({ "POSITION": specks })).collect();
        let meshes = grow(w.json, "meshes");
        meshes.push(json!({ "primitives": [{ "attributes": { "POSITION": specks }, "targets": targets }], "weights": vec![0.0; names.len()], "extras": { "targetNames": names } }));
        let mesh = meshes.len() - 1;
        w.json["nodes"][node]["mesh"] = json!(mesh);
    }
    for b in &baked {
        w.animation(b, |what| if let What::Node(i) = what { i } else { 0 });
    }
    if !bin.is_empty() {
        json["buffers"] = json!([{ "byteLength": bin.len() }]);
    }
    join_glb(&json, bin)
}

/// The whole model with its animations inside, and what it holds.
pub fn model_glb(rig: &Rig, scene: &Scene, clips: &[Clip], limbs: &[Limb], held: &[(Prop, Thing)]) -> Result<Vec<u8>, String> {
    let (mut json, mut bin) = split_glb(&scene.to_glb())?;
    let held: Vec<&(Prop, Thing)> = held.iter().filter(|(p, _)| rig.by_key.contains_key(&p.bone)).collect();
    let rest = Pose::rest(rig);
    let mut prop_nodes = Vec::new();
    for (prop, thing) in &held {
        let t = props::as_child(rig, &rest, prop).unwrap_or(Trs::NONE);
        let bone = rig.nodes[rig.by_key[&prop.bone]].file;
        prop_nodes.push(attach(&mut json, &mut bin, &thing.scene, thing.stand, &prop.name, t, bone)?);
    }
    let moving: Vec<(&Prop, bool)> = held.iter().map(|(p, _)| (p, clips.iter().any(|c| c.holds.iter().any(|h| h.prop == p.name)))).collect();
    // Takes with a clip's name give way to it.
    grow(&mut json, "animations").retain(|a| !clips.iter().any(|c| a["name"].as_str() == Some(&c.name)));
    for c in clips {
        let b = bake(rig, c, limbs, &moving);
        Writer { json: &mut json, bin: &mut bin }.animation(&b, |what| match what {
            What::Node(i) => rig.nodes[i].file,
            What::Prop(k) => prop_nodes[k],
        });
    }
    if json["animations"].as_array().is_some_and(Vec::is_empty) {
        json.as_object_mut().unwrap().remove("animations");
    }
    if !bin.is_empty() {
        json["buffers"] = json!([{ "byteLength": bin.len() }]);
    }
    Ok(join_glb(&json, bin))
}

/// Adds another model's nodes, meshes, materials and pictures under a node. Gives the new node.
fn attach(json: &mut Value, bin: &mut Vec<u8>, other: &Scene, stand: DMat4, name: &str, t: Trs, parent: usize) -> Result<usize, String> {
    let (theirs, their_bin) = split_glb(&other.to_glb())?;
    bin.resize(bin.len().next_multiple_of(4), 0);
    let start = bin.len();
    bin.extend(their_bin);
    let count = |json: &Value, key: &str| json[key].as_array().map_or(0, Vec::len);
    let first: BTreeMap<&str, usize> = ["bufferViews", "accessors", "images", "samplers", "textures", "materials", "meshes", "nodes"].into_iter().map(|k| (k, count(json, k))).collect();
    let shift = |v: &mut Value, by: usize| {
        if let Some(n) = v.as_u64() {
            *v = json!(n as usize + by);
        }
    };
    // Every number that points into another list, by the field it's in.
    fn walk(v: &mut Value, first: &BTreeMap<&str, usize>, list: &str) {
        match v {
            Value::Object(m) => {
                for (k, v) in m.iter_mut() {
                    let to = match k.as_str() {
                        "bufferView" => Some("bufferViews"),
                        "indices" if v.is_u64() => Some("accessors"),
                        "material" => Some("materials"),
                        "mesh" => Some("meshes"),
                        "sampler" => Some("samplers"),
                        "source" => Some("images"),
                        "index" => Some("textures"),
                        _ => None,
                    };
                    match (to, k.as_str()) {
                        (Some(to), _) if v.is_u64() => *v = json!(v.as_u64().unwrap() as usize + first[to]),
                        (_, "attributes") | (_, "targets") if list == "meshes" => shift_all(v, first["accessors"]),
                        (_, "children") => shift_all(v, first["nodes"]),
                        (_, "extras") => {}
                        _ => walk(v, first, list),
                    }
                }
            }
            Value::Array(l) => l.iter_mut().for_each(|v| walk(v, first, list)),
            _ => {}
        }
    }
    fn shift_all(v: &mut Value, by: usize) {
        match v {
            Value::Object(m) => m.values_mut().for_each(|v| shift_all(v, by)),
            Value::Array(l) => l.iter_mut().for_each(|v| shift_all(v, by)),
            _ => {
                if let Some(n) = v.as_u64() {
                    *v = json!(n as usize + by);
                }
            }
        }
    }
    for key in ["bufferViews", "accessors", "images", "samplers", "textures", "materials", "meshes", "nodes"] {
        for item in theirs[key].as_array().into_iter().flatten() {
            let mut item = item.clone();
            if key == "bufferViews" {
                item["byteOffset"] = json!(item["byteOffset"].as_u64().unwrap_or(0) as usize + start);
            } else {
                walk(&mut item, &first, key);
            }
            if key == "nodes" {
                item.as_object_mut().unwrap().remove("skin");
            }
            grow(json, key).push(item);
        }
    }
    for key in ["extensionsUsed", "extensionsRequired"] {
        for e in theirs[key].as_array().into_iter().flatten() {
            if !json[key].as_array().is_some_and(|l| l.contains(e)) {
                grow(json, key).push(e.clone());
            }
        }
    }
    let mut tops: Vec<Value> = theirs["scenes"][theirs["scene"].as_u64().unwrap_or(0) as usize]["nodes"].as_array().cloned().unwrap_or_default();
    tops.iter_mut().for_each(|v| shift(v, first["nodes"]));
    let nodes = grow(json, "nodes");
    let s = Trs::from_matrix(stand);
    nodes.push(json!({ "name": format!("{name} model"), "rotation": s.q.to_array(), "children": tops }));
    nodes.push(json!({ "name": name, "translation": t.p.to_array(), "rotation": t.q.to_array(), "scale": t.s.to_array(), "children": [nodes.len() - 1] }));
    let new = nodes.len() - 1;
    grow(&mut nodes[parent], "children").push(json!(new));
    Ok(new)
}
