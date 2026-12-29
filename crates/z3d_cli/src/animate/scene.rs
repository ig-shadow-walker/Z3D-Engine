//! Reading a model for animating: its node tree, skins, meshes and takes, from GLB, glTF or FBX.

use std::path::Path;

use glam::{DMat4, DQuat, DVec3};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
    pub p: DVec3,
    pub q: DQuat,
    pub s: DVec3,
}

impl Trs {
    pub const NONE: Trs = Trs { p: DVec3::ZERO, q: DQuat::IDENTITY, s: DVec3::ONE };

    pub fn matrix(&self) -> DMat4 {
        DMat4::from_scale_rotation_translation(self.s, self.q, self.p)
    }

    pub fn from_matrix(m: DMat4) -> Trs {
        let (s, q, p) = m.to_scale_rotation_translation();
        Trs { p, q: q.normalize(), s }
    }
}

pub struct Node {
    pub name: String,
    /// Its number in the file.
    pub file: usize,
    pub parent: Option<usize>,
    /// The node after the last one under this one: nodes come parents first, so `i..end` is
    /// everything under node `i`.
    pub end: usize,
    pub rest: Trs,
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
}

pub struct Skin {
    pub joints: Vec<usize>,
    pub inverse: Vec<DMat4>,
}

/// One surface of a mesh, for drawing it.
#[derive(Default)]
pub struct Surface {
    /// Its number in the mesh.
    pub primitive: usize,
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub uvs: Vec<[f32; 2]>,
    pub joints: Vec<[f32; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub morphs: Vec<Vec<[f32; 3]>>,
    pub material: Option<usize>,
}

pub struct Material {
    pub color: [f32; 4],
    /// Its picture's clear parts aren't there.
    pub cutout: bool,
    pub picture: Option<image::RgbaImage>,
}

pub struct TakeChannel {
    pub node: usize,
    /// `translation`, `rotation`, `scale` or `weights`.
    pub path: String,
    pub times: Vec<f32>,
    pub values: Vec<f32>,
    pub interpolation: String,
}

/// An animation in the file.
pub struct Take {
    pub name: String,
    pub channels: Vec<TakeChannel>,
}

impl Take {
    pub fn seconds(&self) -> f32 {
        self.channels.iter().filter_map(|c| c.times.last()).fold(0.0, |a, b| a.max(*b))
    }
}

pub struct Scene {
    pub json: Value,
    pub buffers: Vec<Vec<u8>>,
    pub nodes: Vec<Node>,
    pub skins: Vec<Skin>,
}

fn list<'a>(json: &'a Value, key: &str) -> &'a [Value] {
    json[key].as_array().map_or(&[], Vec::as_slice)
}

fn index(v: &Value) -> Option<usize> {
    v.as_u64().map(|n| n as usize)
}

fn numbers<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let list: Vec<f64> = v.as_array()?.iter().filter_map(Value::as_f64).collect();
    list.try_into().ok()
}

/// Splits a GLB into its JSON and its binary part.
pub fn split_glb(bytes: &[u8]) -> Result<(Value, Vec<u8>), String> {
    let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let (mut at, mut json, mut bin) = (12, None, Vec::new());
    while let (Some(length), Some(kind)) = (word(at), word(at + 4)) {
        let part = bytes.get(at + 8..at + 8 + length).ok_or("the GLB is cut short")?;
        match kind {
            0x4E4F534A => json = Some(serde_json::from_slice(part).map_err(|e| format!("the GLB's description doesn't read: {e}"))?),
            0x004E4942 if bin.is_empty() => bin = part.to_vec(),
            _ => {}
        }
        at += 8 + length.next_multiple_of(4);
    }
    Ok((json.ok_or("the GLB has no description")?, bin))
}

/// Puts a GLB together.
pub fn join_glb(json: &Value, mut bin: Vec<u8>) -> Vec<u8> {
    let mut text = serde_json::to_vec(json).expect("JSON values always write");
    text.resize(text.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let mut out = Vec::with_capacity(28 + text.len() + bin.len());
    let total = 12 + 8 + text.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(text);
    if !bin.is_empty() {
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(bin);
    }
    out
}

fn base64(text: &str) -> Vec<u8> {
    let (mut out, mut bits, mut have) = (Vec::with_capacity(text.len() * 3 / 4), 0u32, 0);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        bits = (bits << 6) | v as u32;
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

/// The bytes behind a glTF `uri`: inline, or a file near the model.
fn read_uri(uri: &str, folder: &Path) -> Result<Vec<u8>, String> {
    if let Some((_, data)) = uri.strip_prefix("data:").and_then(|d| d.split_once(";base64,")) {
        return Ok(base64(data));
    }
    if uri.contains("://") || uri.starts_with('/') {
        return Err(format!("the model points at {uri}, which isn't a file beside it"));
    }
    let path = folder.join(uri.replace("%20", " "));
    std::fs::read(&path).map_err(|e| format!("the model needs {}: {e}", path.display()))
}

impl Scene {
    pub fn open(path: &Path) -> Result<Scene, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
        if crate::fbx::is_fbx(&bytes) {
            return Scene::from_glb(&crate::fbx::to_glb(path)?.glb);
        }
        if bytes.starts_with(b"glTF") {
            return Scene::from_glb(&bytes).map_err(|e| format!("{}: {e}", path.display()));
        }
        let json: Value = serde_json::from_slice(&bytes).map_err(|_| format!("{} isn't a GLB, glTF or FBX model", path.display()))?;
        let folder = path.parent().unwrap_or(Path::new("."));
        let mut buffers = Vec::new();
        for b in list(&json, "buffers") {
            buffers.push(read_uri(b["uri"].as_str().unwrap_or(""), folder)?);
        }
        let mut scene = Scene::build(json, buffers)?;
        // Pictures beside the file come along, so the rest of the code only knows buffers.
        for i in 0..list(&scene.json, "images").len() {
            if let Some(uri) = scene.json["images"][i]["uri"].as_str().map(str::to_string)
                && let Ok(bytes) = read_uri(&uri, folder)
            {
                let length = bytes.len();
                scene.buffers.push(bytes);
                let views = scene.json.as_object_mut().unwrap().entry("bufferViews").or_insert(json!([])).as_array_mut().unwrap();
                views.push(json!({ "buffer": scene.buffers.len() - 1, "byteLength": length }));
                let view = views.len() - 1;
                let mime = if uri.to_lowercase().ends_with(".png") || uri.starts_with("data:image/png") { "image/png" } else if uri.to_lowercase().ends_with(".webp") { "image/webp" } else { "image/jpeg" };
                scene.json["images"][i] = json!({ "bufferView": view, "mimeType": mime });
            }
        }
        Ok(scene)
    }

    pub fn from_glb(bytes: &[u8]) -> Result<Scene, String> {
        let (json, bin) = split_glb(bytes)?;
        Scene::build(json, vec![bin])
    }

    /// The model as one GLB: what the editor's page shows.
    pub fn to_glb(&self) -> Vec<u8> {
        let mut json = self.json.clone();
        let mut bin = Vec::new();
        let mut starts = Vec::new();
        for b in &self.buffers {
            bin.resize(usize::next_multiple_of(bin.len(), 4), 0);
            starts.push(bin.len());
            bin.extend(b);
        }
        for v in json["bufferViews"].as_array_mut().into_iter().flatten() {
            let start = starts.get(index(&v["buffer"]).unwrap_or(0)).copied().unwrap_or(0);
            v["byteOffset"] = json!(v["byteOffset"].as_u64().unwrap_or(0) as usize + start);
            v["buffer"] = json!(0);
        }
        if !bin.is_empty() {
            json["buffers"] = json!([{ "byteLength": bin.len() }]);
        }
        join_glb(&json, bin)
    }

    fn build(json: Value, buffers: Vec<Vec<u8>>) -> Result<Scene, String> {
        let raw = list(&json, "nodes");
        let mut nodes: Vec<Node> = Vec::with_capacity(raw.len());
        let mut place = vec![None; raw.len()];
        let tops: Vec<usize> = match list(&json, "scenes").get(index(&json["scene"]).unwrap_or(0)) {
            Some(scene) => list(scene, "nodes").iter().filter_map(index).collect(),
            None => {
                let children: std::collections::HashSet<usize> = raw.iter().flat_map(|n| list(n, "children").iter().filter_map(index)).collect();
                (0..raw.len()).filter(|i| !children.contains(i)).collect()
            }
        };
        // Parents first, everything under a node right after it.
        let mut todo: Vec<(usize, Option<usize>)> = tops.into_iter().rev().map(|i| (i, None)).collect();
        while let Some((file, parent)) = todo.pop() {
            let Some(n) = raw.get(file) else { continue };
            if place[file].is_some() {
                return Err("the model's nodes go round in a circle".into());
            }
            let rest = match numbers::<16>(&n["matrix"]) {
                Some(m) => Trs::from_matrix(DMat4::from_cols_array(&m)),
                None => {
                    let q = DQuat::from_array(numbers::<4>(&n["rotation"]).unwrap_or([0.0, 0.0, 0.0, 1.0]));
                    Trs {
                        p: DVec3::from_array(numbers::<3>(&n["translation"]).unwrap_or_default()),
                        q: if q.length_squared() > 1e-12 { q.normalize() } else { DQuat::IDENTITY },
                        s: DVec3::from_array(numbers::<3>(&n["scale"]).unwrap_or([1.0; 3])),
                    }
                }
            };
            place[file] = Some(nodes.len());
            let here = nodes.len();
            nodes.push(Node {
                name: n["name"].as_str().map_or_else(|| format!("node{file}"), str::to_string),
                file,
                parent,
                end: here + 1,
                rest,
                mesh: index(&n["mesh"]),
                skin: index(&n["skin"]),
            });
            todo.extend(list(n, "children").iter().rev().filter_map(index).map(|c| (c, Some(here))));
        }
        for i in (0..nodes.len()).rev() {
            if let Some(p) = nodes[i].parent {
                nodes[p].end = nodes[p].end.max(nodes[i].end);
            }
        }
        let mut scene = Scene { json, buffers, nodes, skins: Vec::new() };
        let mut skins = Vec::new();
        for s in list(&scene.json, "skins") {
            let joints: Vec<usize> = list(s, "joints").iter().filter_map(index).filter_map(|j| place.get(j).copied().flatten()).collect();
            let flat = index(&s["inverseBindMatrices"]).and_then(|a| scene.accessor(a)).map(|(v, _)| v).unwrap_or_default();
            let inverse = (0..joints.len())
                .map(|k| flat.get(k * 16..k * 16 + 16).map_or(DMat4::IDENTITY, |m| DMat4::from_cols_array(&std::array::from_fn(|i| m[i] as f64))))
                .collect();
            skins.push(Skin { joints, inverse });
        }
        scene.skins = skins;
        Ok(scene)
    }

    /// The scene's node for a node number in the file.
    pub fn node_of(&self, file: usize) -> Option<usize> {
        self.nodes.iter().position(|n| n.file == file)
    }

    fn view(&self, i: usize) -> Option<(&[u8], usize)> {
        let v = list(&self.json, "bufferViews").get(i)?;
        let start = v["byteOffset"].as_u64().unwrap_or(0) as usize;
        let length = v["byteLength"].as_u64()? as usize;
        let buffer = self.buffers.get(index(&v["buffer"])?)?;
        Some((buffer.get(start..start.checked_add(length)?)?, v["byteStride"].as_u64().unwrap_or(0) as usize))
    }

    /// An accessor's numbers, with how many make one value. None when it's compressed or broken.
    pub fn accessor(&self, i: usize) -> Option<(Vec<f32>, usize)> {
        let a = list(&self.json, "accessors").get(i)?;
        let count = a["count"].as_u64()? as usize;
        let width = match a["type"].as_str()? {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" | "MAT2" => 4,
            "MAT3" => 9,
            "MAT4" => 16,
            _ => return None,
        };
        let kind = a["componentType"].as_u64()?;
        let normalized = a["normalized"].as_bool().unwrap_or(false);
        // More values than the file could hold is a broken file, not a big one.
        if count.checked_mul(width)? > 400_000_000 {
            return None;
        }
        let read = |view: usize, start: usize, kind: u64, count: usize, width: usize| -> Option<Vec<f32>> {
            let (bytes, stride) = self.view(view)?;
            let size = match kind {
                5120 | 5121 => 1,
                5122 | 5123 => 2,
                5125 | 5126 => 4,
                _ => return None,
            };
            let stride = if stride == 0 { size * width } else { stride };
            if count == 0 {
                return Some(Vec::new());
            }
            if start + stride * (count - 1) + size * width > bytes.len() {
                return None;
            }
            let mut out = Vec::with_capacity(count * width);
            for k in 0..count {
                for c in 0..width {
                    let at = start + k * stride + c * size;
                    let b = &bytes[at..at + size];
                    out.push(match kind {
                        5120 if normalized => (b[0] as i8 as f32 / 127.0).max(-1.0),
                        5120 => b[0] as i8 as f32,
                        5121 if normalized => b[0] as f32 / 255.0,
                        5121 => b[0] as f32,
                        5122 if normalized => (i16::from_le_bytes([b[0], b[1]]) as f32 / 32767.0).max(-1.0),
                        5122 => i16::from_le_bytes([b[0], b[1]]) as f32,
                        5123 if normalized => u16::from_le_bytes([b[0], b[1]]) as f32 / 65535.0,
                        5123 => u16::from_le_bytes([b[0], b[1]]) as f32,
                        5125 => u32::from_le_bytes(b.try_into().unwrap()) as f32,
                        _ => f32::from_le_bytes(b.try_into().unwrap()),
                    });
                }
            }
            Some(out)
        };
        let mut out = match index(&a["bufferView"]) {
            Some(v) => read(v, a["byteOffset"].as_u64().unwrap_or(0) as usize, kind, count, width)?,
            None if a["sparse"].is_object() => vec![0.0; count * width],
            None => return None,
        };
        if let Some(sparse) = a["sparse"].as_object() {
            let n = sparse["count"].as_u64()? as usize;
            let (at, values) = (&sparse["indices"], &sparse["values"]);
            let places = read(index(&at["bufferView"])?, at["byteOffset"].as_u64().unwrap_or(0) as usize, at["componentType"].as_u64()?, n, 1)?;
            let values = read(index(&values["bufferView"])?, values["byteOffset"].as_u64().unwrap_or(0) as usize, kind, n, width)?;
            for (k, place) in places.iter().enumerate() {
                let to = *place as usize * width;
                out.get_mut(to..to + width)?.copy_from_slice(&values[k * width..(k + 1) * width]);
            }
        }
        Some((out, width))
    }

    /// Triangle numbers, read exactly (an f32 can't hold every u32).
    fn indices(&self, i: usize) -> Option<Vec<u32>> {
        let a = &list(&self.json, "accessors").get(i)?;
        if a["componentType"].as_u64() != Some(5125) {
            return Some(self.accessor(i)?.0.into_iter().map(|v| v as u32).collect());
        }
        let (bytes, _) = self.view(index(&a["bufferView"])?)?;
        let start = a["byteOffset"].as_u64().unwrap_or(0) as usize;
        let count = a["count"].as_u64()? as usize;
        Some(bytes.get(start..start.checked_add(count.checked_mul(4)?)?)?.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect())
    }

    /// The box around a mesh, from the file's own notes on it (no vertices read).
    pub fn mesh_box(&self, mesh: usize) -> Option<(DVec3, DVec3)> {
        let mut out: Option<(DVec3, DVec3)> = None;
        for p in list(list(&self.json, "meshes").get(mesh)?, "primitives") {
            let a = list(&self.json, "accessors").get(index(&p["attributes"]["POSITION"])?)?;
            let scale = if a["normalized"].as_bool().unwrap_or(false) {
                match a["componentType"].as_u64() {
                    Some(5120) => 1.0 / 127.0,
                    Some(5121) => 1.0 / 255.0,
                    Some(5122) => 1.0 / 32767.0,
                    _ => 1.0 / 65535.0,
                }
            } else {
                1.0
            };
            let (low, high) = (DVec3::from_array(numbers::<3>(&a["min"])?) * scale, DVec3::from_array(numbers::<3>(&a["max"])?) * scale);
            out = Some(out.map_or((low, high), |(l, h)| (l.min(low), h.max(high))));
        }
        out
    }

    /// The names of a mesh's face shapes (morph targets), and what they're set to.
    pub fn shapes(&self, mesh: usize) -> Vec<(String, f64)> {
        let Some(m) = list(&self.json, "meshes").get(mesh) else { return vec![] };
        let count = list(m, "primitives").iter().map(|p| list(p, "targets").len()).max().unwrap_or(0);
        let names = list(&m["extras"], "targetNames");
        let set = list(m, "weights");
        (0..count)
            .map(|k| {
                let name = names.get(k).and_then(Value::as_str).map_or_else(|| format!("shape {k}"), |s| s.replace(['|', '@'], "_"));
                (name, set.get(k).and_then(Value::as_f64).unwrap_or(0.0))
            })
            .collect()
    }

    /// A mesh's surfaces, for drawing. Empty when they're compressed (Draco, Meshopt).
    pub fn surfaces(&self, mesh: usize) -> Vec<Surface> {
        let Some(m) = list(&self.json, "meshes").get(mesh) else { return vec![] };
        list(m, "primitives")
            .iter()
            .enumerate()
            .filter(|(_, p)| p["mode"].as_u64().unwrap_or(4) == 4)
            .filter_map(|(primitive, p)| {
                let at = &p["attributes"];
                let get = |name: &str| index(&at[name]).and_then(|a| self.accessor(a));
                let (flat, 3) = get("POSITION")? else { return None };
                let positions: Vec<[f32; 3]> = flat.chunks_exact(3).map(|v| [v[0], v[1], v[2]]).collect();
                let count = positions.len();
                let four = |name: &str| get(name).filter(|(v, w)| *w == 4 && v.len() == count * 4).map(|(v, _)| v.chunks_exact(4).map(|v| [v[0], v[1], v[2], v[3]]).collect()).unwrap_or_default();
                let indices = match index(&p["indices"]) {
                    Some(i) => self.indices(i)?,
                    None => (0..count as u32).collect(),
                };
                if indices.iter().any(|i| *i as usize >= count) {
                    return None;
                }
                Some(Surface {
                    primitive,
                    indices,
                    uvs: get("TEXCOORD_0").filter(|(v, w)| *w == 2 && v.len() == count * 2).map(|(v, _)| v.chunks_exact(2).map(|v| [v[0], v[1]]).collect()).unwrap_or_default(),
                    joints: four("JOINTS_0"),
                    weights: four("WEIGHTS_0"),
                    morphs: list(p, "targets")
                        .iter()
                        .map(|t| index(&t["POSITION"]).and_then(|a| self.accessor(a)).filter(|(v, w)| *w == 3 && v.len() == count * 3).map(|(v, _)| v.chunks_exact(3).map(|v| [v[0], v[1], v[2]]).collect()).unwrap_or_default())
                        .collect(),
                    material: index(&p["material"]),
                    positions,
                })
            })
            .collect()
    }

    /// Puts new weights on some points of a mesh: `(point, joints, shares)`. Everything else in the
    /// file stays as it is. `primitives` are the ones that share these points.
    pub fn set_weights(&mut self, mesh: usize, primitives: &[usize], changes: &[(usize, [u16; 4], [f32; 4])]) -> Result<(), String> {
        let at = |p: usize, name: &str| index(&self.json["meshes"][mesh]["primitives"][p]["attributes"][name]);
        let (Some(joints), Some(weights)) = (at(primitives[0], "JOINTS_0"), at(primitives[0], "WEIGHTS_0")) else { return Err("the mesh has no weights".into()) };
        let shared = list(&self.json, "meshes").iter().enumerate().any(|(m, v)| {
            list(v, "primitives").iter().enumerate().any(|(p, v)| (m != mesh || !primitives.contains(&p)) && ["JOINTS_0", "WEIGHTS_0"].iter().any(|n| [Some(joints), Some(weights)].contains(&index(&v["attributes"][n]))))
        });
        // Where an accessor's numbers are: buffer, first byte, bytes from one to the next, kind of number.
        let place = |a: usize| {
            let a = &list(&self.json, "accessors")[a];
            let v = list(&self.json, "bufferViews").get(index(&a["bufferView"])?)?;
            let kind = a["componentType"].as_u64()?;
            let wide = match kind {
                5121 => 4,
                5123 => 8,
                5126 => 16,
                _ => return None,
            };
            let start = (v["byteOffset"].as_u64().unwrap_or(0) + a["byteOffset"].as_u64().unwrap_or(0)) as usize;
            let stride = v["byteStride"].as_u64().map_or(wide, |s| s as usize);
            let end = start + stride * (a["count"].as_u64()?.max(1) as usize - 1) + wide;
            let buffer = index(&v["buffer"])?;
            (!a["sparse"].is_object() && self.buffers.get(buffer)?.len() >= end).then_some((buffer, start, stride, kind))
        };
        let most = changes.iter().flat_map(|c| c.1).max().unwrap_or(0);
        let spots = (place(joints), place(weights));
        if let (Some(j), Some(w)) = spots
            && !shared
            && (j.3 == 5123 || (j.3 == 5121 && most < 256))
        {
            for (point, bones, shares) in changes {
                let to = j.1 + j.2 * point;
                let bytes: Vec<u8> = if j.3 == 5121 { bones.iter().map(|b| *b as u8).collect() } else { bones.iter().flat_map(|b| b.to_le_bytes()).collect() };
                self.buffers[j.0][to..to + bytes.len()].copy_from_slice(&bytes);
                let to = w.1 + w.2 * point;
                let bytes: Vec<u8> = match w.3 {
                    5126 => shares.iter().flat_map(|s| s.to_le_bytes()).collect(),
                    kind => {
                        // Whole numbers that still add up to exactly one: the largest takes what rounding left.
                        let one = if kind == 5121 { 255 } else { 65535 };
                        let mut whole = shares.map(|s| (s * one as f32).round() as i32);
                        let big = (0..4).max_by_key(|k| whole[*k]).unwrap();
                        whole[big] += one - whole.iter().sum::<i32>();
                        if kind == 5121 { whole.iter().map(|v| *v as u8).collect() } else { whole.iter().flat_map(|v| (*v as u16).to_le_bytes()).collect() }
                    }
                };
                self.buffers[w.0][to..to + bytes.len()].copy_from_slice(&bytes);
            }
        } else {
            // They don't fit where the old ones are: new ones, in a buffer of their own.
            let (Some((mut j, 4)), Some((mut w, 4))) = (self.accessor(joints), self.accessor(weights)) else { return Err("the mesh's weights don't read".into()) };
            for (point, bones, shares) in changes {
                (0..4).for_each(|k| (j[point * 4 + k], w[point * 4 + k]) = (bones[k] as f32, shares[k]));
            }
            let count = w.len() / 4;
            let mut bytes: Vec<u8> = w.iter().flat_map(|v| v.to_le_bytes()).collect();
            bytes.extend(j.iter().flat_map(|v| (*v as u16).to_le_bytes()));
            self.buffers.push(bytes);
            let buffer = self.buffers.len() - 1;
            let root = self.json.as_object_mut().unwrap();
            let views = root["bufferViews"].as_array_mut().unwrap();
            views.push(json!({ "buffer": buffer, "byteOffset": 0, "byteLength": count * 16 }));
            views.push(json!({ "buffer": buffer, "byteOffset": count * 16, "byteLength": count * 8 }));
            let view = views.len();
            let accessors = root["accessors"].as_array_mut().unwrap();
            accessors.push(json!({ "bufferView": view - 2, "componentType": 5126, "count": count, "type": "VEC4" }));
            accessors.push(json!({ "bufferView": view - 1, "componentType": 5123, "count": count, "type": "VEC4" }));
            let new = accessors.len();
            for p in primitives {
                let to = &mut self.json["meshes"][mesh]["primitives"][*p]["attributes"];
                (to["WEIGHTS_0"], to["JOINTS_0"]) = (json!(new - 2), json!(new - 1));
            }
        }
        // Both engines move a point by four bones. A second set would now say something else.
        for p in primitives {
            if let Some(to) = self.json["meshes"][mesh]["primitives"][*p]["attributes"].as_object_mut() {
                to.retain(|k, _| !(k.starts_with("JOINTS_") || k.starts_with("WEIGHTS_")) || k.ends_with("_0"));
            }
        }
        Ok(())
    }

    /// The colours of every material, with its picture made small enough for a contact sheet.
    pub fn materials(&self) -> Vec<Material> {
        list(&self.json, "materials")
            .iter()
            .map(|m| {
                let pbr = &m["pbrMetallicRoughness"];
                let glossy = &m["extensions"]["KHR_materials_pbrSpecularGlossiness"];
                let color = numbers::<4>(&pbr["baseColorFactor"]).or_else(|| numbers::<4>(&glossy["diffuseFactor"])).unwrap_or([1.0; 4]).map(|c| c as f32);
                let texture = index(&pbr["baseColorTexture"]["index"]).or_else(|| index(&glossy["diffuseTexture"]["index"]));
                let picture = texture.and_then(|t| {
                    let t = list(&self.json, "textures").get(t)?;
                    let image = index(&t["extensions"]["EXT_texture_webp"]["source"]).or_else(|| index(&t["source"]))?;
                    let (bytes, _) = self.view(index(&list(&self.json, "images").get(image)?["bufferView"])?)?;
                    let big = image::load_from_memory(bytes).ok()?;
                    Some(if big.width() > 512 { big.thumbnail_exact(512, (512 * big.height() / big.width()).max(1)) } else { big }.to_rgba8())
                });
                Material { color, picture, cutout: matches!(m["alphaMode"].as_str(), Some("MASK" | "BLEND")) }
            })
            .collect()
    }

    /// Every node the file's own animations move.
    pub fn animated(&self) -> Vec<usize> {
        let mut files: Vec<usize> = list(&self.json, "animations").iter().flat_map(|a| list(a, "channels")).filter_map(|c| index(&c["target"]["node"])).collect();
        files.sort_unstable();
        files.dedup();
        files.into_iter().filter_map(|f| self.node_of(f)).collect()
    }

    pub fn takes(&self) -> Vec<Take> {
        list(&self.json, "animations")
            .iter()
            .enumerate()
            .map(|(k, a)| Take {
                name: a["name"].as_str().filter(|n| !n.is_empty()).map_or_else(|| format!("Animation {}", k + 1), str::to_string),
                channels: list(a, "channels")
                    .iter()
                    .filter_map(|c| {
                        let s = list(a, "samplers").get(index(&c["sampler"])?)?;
                        Some(TakeChannel {
                            node: self.node_of(index(&c["target"]["node"])?)?,
                            path: c["target"]["path"].as_str()?.to_string(),
                            times: self.accessor(index(&s["input"])?)?.0,
                            values: self.accessor(index(&s["output"])?)?.0,
                            interpolation: s["interpolation"].as_str().unwrap_or("LINEAR").to_string(),
                        })
                    })
                    .filter(|c: &TakeChannel| !c.times.is_empty())
                    .collect(),
            })
            .collect()
    }
}

impl TakeChannel {
    /// How many numbers one key has.
    fn width(&self) -> usize {
        let per = if self.interpolation == "CUBICSPLINE" { 3 } else { 1 };
        self.values.len() / (self.times.len() * per).max(1)
    }

    /// The channel's value at a time in seconds.
    pub fn at(&self, time: f64) -> Vec<f64> {
        let width = self.width();
        let cubic = self.interpolation == "CUBICSPLINE";
        // A cubic key is its slope in, its value and its slope out.
        let part = |key: usize, which: usize| -> Vec<f64> {
            let start = if cubic { key * width * 3 + which * width } else { key * width };
            self.values.get(start..start + width).unwrap_or(&[]).iter().map(|v| *v as f64).collect()
        };
        let quat = self.path == "rotation";
        let after = self.times.partition_point(|t| *t as f64 <= time);
        if after == 0 {
            return part(0, 1);
        }
        let i = after - 1;
        if after == self.times.len() || self.interpolation == "STEP" {
            return part(i, 1);
        }
        let dt = (self.times[after] - self.times[i]) as f64;
        let t = if dt > 0.0 { (time - self.times[i] as f64) / dt } else { 0.0 };
        let (a, b) = (part(i, 1), part(after, 1));
        if !cubic {
            return super::curve::blend_value(&a, &b, t, quat);
        }
        let (out, into) = (part(i, 2), part(after, 0));
        let (t2, t3) = (t * t, t * t * t);
        let v = (0..width).map(|k| (2.0 * t3 - 3.0 * t2 + 1.0) * a[k] + (t3 - 2.0 * t2 + t) * dt * out[k] + (3.0 * t2 - 2.0 * t3) * b[k] + (t3 - t2) * dt * into[k]).collect();
        if quat { super::curve::normalize_quat(v) } else { v }
    }
}
