//! `z3d cloth cape`: gives a character's model a cape to simulate.
//!
//! It reads the model (.glb), finds its shoulders, spine and back from its skeleton's bone
//! names and its body's vertices, and adds a sheet of that width hanging down its back: a
//! mesh on the model's own skeleton, so it follows the character's animation wherever the
//! cloth isn't simulated. The model is written as a new file beside the old one, with a
//! cloth file that holds the cape by its top row.

use serde_json::{Value, json};

use crate::engine::Result;

/// A 4 × 4 matrix, column by column (as glTF writes them).
type Mat = [f64; 16];
type V3 = [f64; 3];

const IDENTITY: Mat = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut out = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            out[column * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum();
        }
    }
    out
}

/// The inverse of a matrix that turns, scales and moves (its last row 0 0 0 1).
fn inverse(m: &Mat) -> Option<Mat> {
    let a = |row: usize, column: usize| m[column * 4 + row];
    let cofactor = |r0: usize, r1: usize, c0: usize, c1: usize| a(r0, c0) * a(r1, c1) - a(r0, c1) * a(r1, c0);
    let det = a(0, 0) * cofactor(1, 2, 1, 2) - a(0, 1) * cofactor(1, 2, 0, 2) + a(0, 2) * cofactor(1, 2, 0, 1);
    if det.abs() < 1.0e-30 {
        return None;
    }
    // The 3 × 3 part's inverse: its cofactors, turned over, by 1 / det.
    let mut out = IDENTITY;
    for row in 0..3 {
        for column in 0..3 {
            let (r0, r1) = ((column + 1) % 3, (column + 2) % 3);
            let (c0, c1) = ((row + 1) % 3, (row + 2) % 3);
            out[column * 4 + row] = cofactor(r0, r1, c0, c1) / det;
        }
    }
    for row in 0..3 {
        out[12 + row] = -(0..3).map(|k| out[k * 4 + row] * m[12 + k]).sum::<f64>();
    }
    Some(out)
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn times(a: V3, by: f64) -> V3 {
    [a[0] * by, a[1] * by, a[2] * by]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: V3) -> Option<V3> {
    let length = dot(a, a).sqrt();
    (length > 1.0e-12).then(|| times(a, 1.0 / length))
}

/// A node's own matrix: the one it gives, or its move, turn and size put together.
fn local_of(node: &Value) -> Mat {
    if let Some(matrix) = node["matrix"].as_array().filter(|m| m.len() == 16) {
        let mut out = IDENTITY;
        for (k, value) in matrix.iter().enumerate() {
            out[k] = value.as_f64().unwrap_or(IDENTITY[k]);
        }
        return out;
    }
    let numbers = |key: &str, default: &[f64]| -> Vec<f64> {
        match node[key].as_array() {
            Some(list) if list.len() == default.len() => list.iter().zip(default).map(|(v, d)| v.as_f64().unwrap_or(*d)).collect(),
            _ => default.to_vec(),
        }
    };
    let (t, q, s) = (numbers("translation", &[0.0; 3]), numbers("rotation", &[0.0, 0.0, 0.0, 1.0]), numbers("scale", &[1.0; 3]));
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let turn = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w)],
        [2.0 * (x * y - z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * w)],
        [2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (x * x + y * y)],
    ];
    let mut out = IDENTITY;
    for column in 0..3 {
        for row in 0..3 {
            out[column * 4 + row] = turn[column][row] * s[column];
        }
        out[12 + column] = t[column];
    }
    out
}

/// A .glb's two parts.
struct Glb {
    json: Value,
    bin: Vec<u8>,
}

fn read_glb(bytes: &[u8]) -> Result<Glb> {
    if !bytes.starts_with(b"glTF") || bytes.len() < 20 {
        return Err("it isn't a .glb (a cape goes into a binary glTF model; export a .gltf as .glb first)".into());
    }
    let mut at = 12;
    let (mut json, mut bin) = (None, Vec::new());
    while at + 8 <= bytes.len() {
        let length = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let kind = &bytes[at + 4..at + 8];
        let data = bytes.get(at + 8..at + 8 + length).ok_or("the .glb is cut short")?;
        match kind {
            b"JSON" => json = Some(serde_json::from_slice::<Value>(data).map_err(|e| format!("it isn't a glTF model: {e}"))?),
            b"BIN\0" if bin.is_empty() => bin = data.to_vec(),
            _ => {}
        }
        at += 8 + length;
    }
    Ok(Glb { json: json.ok_or("the .glb has no JSON part")?, bin })
}

fn write_glb(glb: &Glb) -> Result<Vec<u8>> {
    let mut json = serde_json::to_vec(&glb.json).map_err(|e| format!("couldn't write the model: {e}"))?;
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let mut bin = glb.bin.clone();
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    Ok(out)
}

/// An accessor's numbers, `width` for each element, when they are floats kept in the
/// .glb's own data (not sparse, not in another file).
fn floats(glb: &Glb, accessor: &Value, width: usize) -> Option<Vec<f64>> {
    let accessor = glb.json["accessors"].get(accessor.as_u64()? as usize)?;
    if accessor["componentType"].as_u64()? != 5126 || !accessor["sparse"].is_null() {
        return None;
    }
    let view = glb.json["bufferViews"].get(accessor["bufferView"].as_u64()? as usize)?;
    if view["buffer"].as_u64().unwrap_or(0) != 0 || !glb.json["buffers"][0]["uri"].is_null() {
        return None;
    }
    let count = accessor["count"].as_u64()? as usize;
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
    let stride = view["byteStride"].as_u64().map_or(width * 4, |s| s as usize);
    let mut out = Vec::with_capacity(count * width);
    for element in 0..count {
        for k in 0..width {
            let at = start + element * stride + k * 4;
            out.push(f64::from(f32::from_le_bytes(glb.bin.get(at..at + 4)?.try_into().ok()?)));
        }
    }
    Some(out)
}

/// A bone's name as it's compared: lower case, letters and digits only, without the
/// prefixes rigs put before every bone.
fn plain(name: &str) -> String {
    let mut out: String = name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    for prefix in ["mixamorig", "armature", "bip001", "bip01"] {
        if let Some(rest) = out.strip_prefix(prefix).filter(|rest| rest.len() >= 3) {
            out = rest.to_string();
        }
    }
    out
}

/// Which side a bone's name says it is on: 1 left, -1 right, 0 neither. (`LeftArm`,
/// `upperarm_l`, `Shoulder.L`, `Bip01 L UpperArm`, `lArm`, `ArmL`.)
fn side_of(name: &str) -> i32 {
    let plain = plain(name);
    let words: Vec<String> = name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_ascii_lowercase).collect();
    let letters: Vec<char> = name.chars().collect();
    let marked = |long: &str, short: char| {
        let capital = short.to_ascii_uppercase();
        plain.starts_with(long)
            || plain.ends_with(long)
            || words.iter().any(|word| word == long || (word.len() == 1 && word.starts_with(short)))
            || matches!(letters.as_slice(), [first, second, ..] if *first == short && second.is_ascii_uppercase())
            || matches!(letters.as_slice(), [.., before, last] if *last == capital && before.is_ascii_lowercase())
    };
    match (marked("left", 'l'), marked("right", 'r')) {
        (true, false) => 1,
        (false, true) => -1,
        _ => 0,
    }
}

pub struct CapeOptions {
    /// Metres from its top edge to its hem.
    pub length: f64,
    /// Metres across; none for the width of the shoulders.
    pub width: Option<f64>,
    /// The mesh's name in the model.
    pub name: String,
    /// Metres between its vertices.
    pub spacing: f64,
    /// The bones at the left and right shoulder, when their names don't say.
    pub left: Option<String>,
    pub right: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CapeInfo {
    pub vertices: usize,
    pub triangles: usize,
    pub columns: usize,
    pub rows: usize,
    /// Metres, in the world.
    pub width: f64,
    pub length: f64,
    /// The bones it was hung between, and the ones its vertices follow.
    pub shoulders: (String, String),
    pub follows: Vec<String>,
    /// The side of the mesh its top row is on, as a cloth file's `[pin] edge` names it.
    pub edge: &'static str,
    /// How many of the body's vertices it was kept off (none: the body's couldn't be read,
    /// and it hangs a hand's width behind the shoulders).
    pub body: usize,
}

/// A model with a cape added: the new .glb, and what was made.
pub fn add_cape(bytes: &[u8], options: &CapeOptions) -> Result<(Vec<u8>, CapeInfo)> {
    let mut glb = read_glb(bytes)?;
    let nodes = glb.json["nodes"].as_array().cloned().unwrap_or_default();
    let name_of = |node: usize| nodes.get(node).and_then(|n| n["name"].as_str()).unwrap_or("").to_string();
    if nodes.iter().any(|n| n["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&options.name)))
        || glb.json["meshes"].as_array().is_some_and(|meshes| meshes.iter().any(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&options.name))))
    {
        return Err(format!("the model already has a mesh named {:?}: give this one another name with --name", options.name));
    }
    // The skeleton with the most bones (a model can have small ones too, for hair or a face).
    let bones = |skin: &Value| skin["joints"].as_array().map_or(0, Vec::len);
    let skins = glb.json["skins"].as_array().cloned().unwrap_or_default();
    let skin_index = (0..skins.len()).rev().max_by_key(|k| bones(&skins[*k])).ok_or("the model has no skeleton: a cape hangs on one")?;
    let skin = skins[skin_index].clone();
    let joints: Vec<usize> = skin["joints"].as_array().map(|list| list.iter().filter_map(|j| j.as_u64().map(|j| j as usize)).collect()).unwrap_or_default();
    if joints.is_empty() {
        return Err("the model's skeleton has no bones".into());
    }

    // Where every node is in the model, from the scene down.
    let mut parent = vec![usize::MAX; nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        for child in node["children"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
            if let Some(slot) = parent.get_mut(child as usize) {
                *slot = index;
            }
        }
    }
    let world_of = |node: usize| {
        let mut matrix = local_of(&nodes[node]);
        let mut at = parent[node];
        let mut steps = 0;
        while at != usize::MAX && steps < nodes.len() {
            matrix = mul(&local_of(&nodes[at]), &matrix);
            at = parent[at];
            steps += 1;
        }
        matrix
    };
    // What takes the skeleton's own space (the one its meshes are modelled in) into each
    // bone's: given, or worked out from where the bones are.
    let given = floats(&glb, &skin["inverseBindMatrices"], 16);
    let binds: Vec<Mat> = joints
        .iter()
        .enumerate()
        .map(|(k, joint)| match &given {
            Some(all) if all.len() >= (k + 1) * 16 => {
                let mut matrix = IDENTITY;
                matrix.copy_from_slice(&all[k * 16..(k + 1) * 16]);
                matrix
            }
            _ => inverse(&world_of(*joint)).unwrap_or(IDENTITY),
        })
        .collect();
    // Each bone's place in that space, and how big a metre of the world is there.
    let places: Vec<V3> = binds.iter().map(|bind| inverse(bind).map_or([0.0; 3], |m| [m[12], m[13], m[14]])).collect();
    let to_world = mul(&world_of(joints[0]), &binds[0]);
    let size = ((0..3).map(|c| (0..3).map(|r| to_world[c * 4 + r].powi(2)).sum::<f64>().sqrt()).sum::<f64>() / 3.0).max(1.0e-9);
    let metres = |world: f64| world / size;

    // The bones a cape goes by.
    let names: Vec<String> = joints.iter().map(|j| name_of(*j)).collect();
    let find = |wanted: &dyn Fn(&str, i32) -> bool| (0..joints.len()).find(|k| wanted(&plain(&names[*k]), side_of(&names[*k])));
    let named = |name: &str| (0..joints.len()).find(|k| names[*k].eq_ignore_ascii_case(name)).ok_or_else(|| format!("the model has no bone named {name:?}: it has {}", names.join(", ")));
    let arm = |side: i32| {
        find(&|n, s| s == side && (n.contains("upperarm") || n.contains("uparm") || n.contains("shldr")) && !n.contains("twist"))
            .or_else(|| find(&|n, s| s == side && n.contains("arm") && !n.contains("fore") && !n.contains("lower") && !n.contains("twist") && !n.contains("hand")))
            .map(|k| (k, true))
            .or_else(|| {
                // A collar bone: the arm is the bone that hangs on it.
                let collar = find(&|n, s| s == side && (n.contains("shoulder") || n.contains("clavicle") || n.contains("collar")))?;
                Some((0..joints.len()).find(|k| parent[joints[*k]] == joints[collar]).map_or((collar, false), |arm| (arm, true)))
            })
    };
    let (left, right) = match (&options.left, &options.right) {
        (Some(left), Some(right)) => ((named(left)?, true), (named(right)?, true)),
        (None, None) => match (arm(1), arm(-1)) {
            (Some(left), Some(right)) => (left, right),
            _ => return Err(format!("couldn't tell the model's shoulders from its bones' names: say which they are with --left and --right. It has {}", names.join(", "))),
        },
        _ => return Err("--left and --right go together".into()),
    };
    let hips = find(&|n, _| n == "hips" || n == "hip" || n.contains("pelvis")).or_else(|| find(&|n, _| n.contains("hips")));
    let top = find(&|n, s| s == 0 && n.contains("neck")).or_else(|| find(&|n, s| s == 0 && n.contains("head")));
    let between = times(add(places[left.0], places[right.0]), 0.5);
    // The world's up in the skeleton's own space: the cape hangs along it, its top row on
    // the side of the mesh a cloth file can name.
    let level = unit([to_world[1], to_world[5], to_world[9]]).unwrap_or([0.0, 1.0, 0.0]);
    let axis = (0..3).max_by(|a, b| level[*a].abs().total_cmp(&level[*b].abs())).unwrap_or(1);
    if level[axis].abs() < 0.95 {
        return Err("the model stands at a slant in its own file (its up isn't along one of its mesh's axes), so a cloth file can't name the cape's top edge: export the model upright".into());
    }
    let mut up = [0.0; 3];
    up[axis] = level[axis].signum();
    let edge = match (axis, up[axis] > 0.0) {
        (0, true) => "right",
        (0, false) => "left",
        (1, true) => "top",
        (1, false) => "bottom",
        (2, true) => "front",
        _ => "back",
    };
    let standing = match (hips, top) {
        (Some(hips), Some(top)) => unit(sub(places[top], places[hips])),
        (Some(hips), None) => unit(sub(between, places[hips])),
        _ => None,
    };
    if standing.is_some_and(|standing| dot(standing, up) < 0.7) {
        return Err("the model's skeleton doesn't stand upright in its rest pose (its spine isn't along the model's up), so there's no back to hang a cape down".into());
    }
    let across = sub(places[left.0], places[right.0]);
    let Some(leftwards) = unit(sub(across, times(up, dot(across, up)))) else { return Err("the model's shoulders are in one place".into()) };
    // Left across up is forward for anything with a left and a right.
    let back = times(cross(leftwards, up), -1.0);

    // The spine: the bones in the middle from the hips up, lowest first.
    let mut spine: Vec<usize> = (0..joints.len())
        .filter(|k| {
            let n = plain(&names[*k]);
            side_of(&names[*k]) == 0 && (n.contains("spine") || n.contains("chest") || n.contains("torso") || n.contains("waist") || n.contains("abdomen") || Some(*k) == hips)
        })
        .collect();
    if spine.is_empty() {
        // The bone the shoulders hang on, or the first one.
        let above = parent[joints[left.0]];
        spine.push(joints.iter().position(|j| *j == above).unwrap_or(0));
    }
    let height = |p: V3| dot(sub(p, between), up);
    spine.sort_by(|a, b| height(places[*a]).total_cmp(&height(places[*b])));

    // Its size, in the skeleton's own units.
    let span = dot(across, leftwards).abs();
    let width = options.width.map_or(if left.1 && right.1 { span } else { span * 2.4 }, metres);
    let length = metres(options.length);
    if !(width > 0.0 && length > 0.0) {
        return Err("a cape needs a width and a length above 0".into());
    }
    let spacing = metres(options.spacing.max(0.01));
    let columns = (((width / spacing) - 1.0e-4).ceil() as usize).clamp(4, 80);
    let rows = (((length / spacing) - 1.0e-4).ceil() as usize).clamp(4, 160);

    // How far back the body reaches at each of the cape's rows: the vertices of the meshes
    // on this skeleton, within the cape's width.
    let mut body: Vec<V3> = Vec::new();
    for node in &nodes {
        if node["skin"].as_u64() != Some(skin_index as u64) {
            continue;
        }
        let Some(mesh) = node["mesh"].as_u64().and_then(|m| glb.json["meshes"].get(m as usize)) else { continue };
        for primitive in mesh["primitives"].as_array().into_iter().flatten() {
            if let Some(numbers) = floats(&glb, &primitive["attributes"]["POSITION"], 3) {
                body.extend(numbers.chunks_exact(3).map(|p| [p[0], p[1], p[2]]));
            }
        }
    }
    let top_height = metres(0.03);
    let row_height = |row: usize| top_height - length * row as f64 / rows as f64;
    let band = (length / rows as f64).max(metres(0.04));
    let mut reach = vec![f64::MIN; rows + 1];
    for vertex in &body {
        let offset = sub(*vertex, between);
        if dot(offset, leftwards).abs() > width * 0.5 {
            continue;
        }
        let (h, behind) = (dot(offset, up), dot(offset, back));
        let first = ((top_height - h - band) / (length / rows as f64)).ceil().max(0.0) as usize;
        let last = ((top_height - h + band) / (length / rows as f64)).floor();
        if last < 0.0 {
            continue;
        }
        for slot in reach.iter_mut().take((last as usize).min(rows) + 1).skip(first) {
            *slot = slot.max(behind);
        }
    }
    // It hangs straight down from the furthest the body reaches above each row, a little
    // off it. (With no body to go by: a hand's width behind the shoulders.)
    let gap = metres(0.03);
    let first = reach.iter().copied().find(|slot| *slot != f64::MIN);
    let mut furthest = first.map_or(metres(0.12) - gap, |first| first);
    for slot in &mut reach {
        furthest = furthest.max(*slot);
        *slot = furthest + gap;
    }

    // Its vertices: row by row from the top, left to right as seen from behind.
    let count = (columns + 1) * (rows + 1);
    let (mut positions, mut normals, mut uvs, mut skin_joints, mut skin_weights) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
    let mut follows: Vec<usize> = Vec::new();
    for row in 0..=rows {
        // The two spine bones this row is between, and its share of the upper one.
        let h = row_height(row);
        let above = spine.iter().position(|k| height(places[*k]) > h).unwrap_or(spine.len());
        let (lower, upper, share) = if above == 0 {
            (spine[0], spine[0], 0.0)
        } else if above == spine.len() {
            (spine[above - 1], spine[above - 1], 0.0)
        } else {
            let (a, b) = (height(places[spine[above - 1]]), height(places[spine[above]]));
            (spine[above - 1], spine[above], ((h - a) / (b - a).max(1.0e-9)).clamp(0.0, 1.0))
        };
        for k in [lower, upper] {
            if !follows.contains(&k) {
                follows.push(k);
            }
        }
        for column in 0..=columns {
            let across = (0.5 - column as f64 / columns as f64) * width;
            let place = add(add(add(between, times(leftwards, across)), times(up, h)), times(back, reach[row]));
            for k in 0..3 {
                low[k] = low[k].min(place[k]);
                high[k] = high[k].max(place[k]);
            }
            positions.push(place);
            normals.push(back);
            uvs.push([column as f64 / columns as f64, row as f64 / rows as f64]);
            if lower == upper || share <= 0.0 {
                skin_joints.push([lower as u16, 0, 0, 0]);
                skin_weights.push([1.0f32, 0.0, 0.0, 0.0]);
            } else {
                skin_joints.push([upper as u16, lower as u16, 0, 0]);
                skin_weights.push([share as f32, 1.0 - share as f32, 0.0, 0.0]);
            }
        }
    }
    // Its triangles, facing back.
    let mut indices: Vec<u32> = Vec::with_capacity(columns * rows * 6);
    for row in 0..rows {
        for column in 0..columns {
            let a = (row * (columns + 1) + column) as u32;
            let (b, c, d) = (a + 1, a + columns as u32 + 1, a + columns as u32 + 2);
            indices.extend([a, c, b, b, c, d]);
        }
    }
    let facing = {
        let [a, b, c] = [positions[indices[0] as usize], positions[indices[1] as usize], positions[indices[2] as usize]];
        dot(cross(sub(b, a), sub(c, a)), back)
    };
    if facing < 0.0 {
        for triangle in indices.chunks_exact_mut(3) {
            triangle.swap(1, 2);
        }
    }

    // Into the model: its numbers after the model's own, then what describes them.
    if glb.json["buffers"].as_array().is_none_or(Vec::is_empty) {
        glb.json["buffers"] = json!([{ "byteLength": 0 }]);
    } else if !glb.json["buffers"][0]["uri"].is_null() {
        return Err("the model keeps its data in another file: export it as one .glb".into());
    }
    for key in ["bufferViews", "accessors", "meshes", "materials", "nodes"] {
        if !glb.json[key].is_array() {
            glb.json[key] = json!([]);
        }
    }
    let view = |glb: &mut Glb, bytes: Vec<u8>, target: u32| -> usize {
        while glb.bin.len() % 4 != 0 {
            glb.bin.push(0);
        }
        let views = glb.json["bufferViews"].as_array_mut().expect("made above");
        views.push(json!({ "buffer": 0, "byteOffset": glb.bin.len(), "byteLength": bytes.len(), "target": target }));
        glb.bin.extend_from_slice(&bytes);
        views.len() - 1
    };
    let f32s = |values: &mut dyn Iterator<Item = f64>| values.flat_map(|v| (v as f32).to_le_bytes()).collect::<Vec<u8>>();
    let views = [
        view(&mut glb, f32s(&mut positions.iter().flatten().copied()), 34962),
        view(&mut glb, f32s(&mut normals.iter().flatten().copied()), 34962),
        view(&mut glb, f32s(&mut uvs.iter().flatten().copied()), 34962),
        view(&mut glb, skin_joints.iter().flatten().flat_map(|j| j.to_le_bytes()).collect(), 34962),
        view(&mut glb, skin_weights.iter().flatten().flat_map(|w| w.to_le_bytes()).collect(), 34962),
        view(&mut glb, indices.iter().flat_map(|i| i.to_le_bytes()).collect(), 34963),
    ];
    glb.json["buffers"][0]["byteLength"] = json!(glb.bin.len());
    let accessors = glb.json["accessors"].as_array_mut().expect("made above");
    let first = accessors.len();
    let as_f32 = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32];
    accessors.push(json!({ "bufferView": views[0], "componentType": 5126, "count": count, "type": "VEC3", "min": as_f32(low), "max": as_f32(high) }));
    accessors.push(json!({ "bufferView": views[1], "componentType": 5126, "count": count, "type": "VEC3" }));
    accessors.push(json!({ "bufferView": views[2], "componentType": 5126, "count": count, "type": "VEC2" }));
    accessors.push(json!({ "bufferView": views[3], "componentType": 5123, "count": count, "type": "VEC4" }));
    accessors.push(json!({ "bufferView": views[4], "componentType": 5126, "count": count, "type": "VEC4" }));
    accessors.push(json!({ "bufferView": views[5], "componentType": 5125, "count": indices.len(), "type": "SCALAR" }));
    let materials = glb.json["materials"].as_array_mut().expect("made above");
    materials.push(json!({ "name": options.name, "doubleSided": true, "pbrMetallicRoughness": { "baseColorFactor": [0.42, 0.07, 0.08, 1.0], "metallicFactor": 0.0, "roughnessFactor": 0.85 } }));
    let material = materials.len() - 1;
    let meshes = glb.json["meshes"].as_array_mut().expect("made above");
    meshes.push(json!({
        "name": options.name,
        "primitives": [{
            "attributes": { "POSITION": first, "NORMAL": first + 1, "TEXCOORD_0": first + 2, "JOINTS_0": first + 3, "WEIGHTS_0": first + 4 },
            "indices": first + 5,
            "material": material,
        }],
    }));
    let mesh = meshes.len() - 1;
    let all = glb.json["nodes"].as_array_mut().expect("made above");
    all.push(json!({ "name": options.name, "mesh": mesh, "skin": skin_index }));
    let node = all.len() - 1;
    let scene = glb.json["scene"].as_u64().unwrap_or(0) as usize;
    match glb.json["scenes"].get_mut(scene).and_then(|s| s["nodes"].as_array_mut()) {
        Some(roots) => roots.push(json!(node)),
        None => {
            glb.json["scenes"] = json!([{ "nodes": [node] }]);
            glb.json["scene"] = json!(0);
        }
    }
    let info = CapeInfo {
        vertices: count,
        triangles: indices.len() / 3,
        columns,
        rows,
        width: width * size,
        length: length * size,
        shoulders: (names[left.0].clone(), names[right.0].clone()),
        follows: follows.iter().map(|k| names[*k].clone()).collect(),
        edge,
        body: body.len(),
    };
    Ok((write_glb(&glb)?, info))
}

/// The cloth file a made cape gets: held by its top row, which is on `edge` of its mesh.
/// A cape of more rows gets more solver passes, since a finer one stretches more at its
/// corners in wind with the same number (measured on Jolt in a 5 m/s gusty wind: 37 rows read
/// 27 to 39% at 6 passes and 21% at 12, where 19 rows read 16% at 6).
pub fn cloth_file(mesh: &str, edge: &str, rows: usize) -> String {
    let iterations = ((rows as f64 * 0.3).round() as usize).clamp(6, 16);
    format!(
        r#"# A cape made by `z3d cloth cape`. Put it on the character whose model has its mesh:
#   Cloth {{ file: "cloth/NAME.cloth.toml", mesh: "{mesh}" }}
weight = 0.3           # kilograms a square metre (silk 0.08, cotton 0.2, wool 0.4, leather 0.9)
stretch = 0.005        # how much longer a hanging metre gets under its own weight
bend = 0.6             # 0 stiff as card ... 1 folds freely
damping = 0.4          # how fast it stops swinging
thickness = 0.02       # metres it keeps from the body
iterations = {iterations:<2}        # solver passes a step: more stretch less in wind and fast moves, and each costs the same again

[pin]
edge = "{edge}"{pad}# the side of its mesh that is at the shoulders
amount = 0.002         # the share of its length held there: just its top row (0.1 holds its top tenth)

[collide]
world = true           # the game's physics bodies
body = true            # shapes fitted to the wearer's body (`z3d cloth colliders` shows them)

[wind]
drag = 0.6             # how hard air pushes it: it billows when its wearer runs (1 streams out behind)
lift = 0.2
"#,
        pad = " ".repeat(14usize.saturating_sub(edge.len()))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model with a skeleton and a box for a body: bones at `scale` times their real
    /// places under an armature scaled the other way (as models made in centimetres are),
    /// and a body 0.3 m deep. `lying`: its meshes are modelled Z-up and its armature stands
    /// them up (as models that came through other formats often are).
    fn model(scale: f64, lying: bool, names: [&str; 6]) -> Vec<u8> {
        let own = |p: V3| if lying { [p[0] * scale, -p[2] * scale, p[1] * scale] } else { times(p, scale) };
        // Hips, spine, neck, left and right arms, and a hand that isn't asked about.
        let at: [V3; 6] = [[0.0, 1.0, 0.0], [0.0, 1.25, 0.0], [0.0, 1.55, 0.0], [0.2, 1.45, 0.0], [-0.2, 1.45, 0.0], [0.7, 1.45, 0.0]];
        let mut bin: Vec<u8> = Vec::new();
        for place in at {
            let mut bind = IDENTITY;
            for k in 0..3 {
                bind[12 + k] = -own(place)[k];
            }
            bin.extend(bind.iter().flat_map(|v| (*v as f32).to_le_bytes()));
        }
        let matrices = bin.len();
        // The body: eight corners from the hips to the shoulders, 0.15 m to the back and front.
        let mut corners = 0;
        for x in [-0.18, 0.18] {
            for y in [0.9, 1.5] {
                for z in [-0.15, 0.15] {
                    bin.extend(own([x, y, z]).iter().flat_map(|v| (*v as f32).to_le_bytes()));
                    corners += 1;
                }
            }
        }
        let turn = if lying { [-0.707_106_781_186_547_6, 0.0, 0.0, 0.707_106_781_186_547_6] } else { [0.0, 0.0, 0.0, 1.0] };
        let mut nodes: Vec<Value> = vec![json!({ "name": "Armature", "rotation": turn, "scale": [1.0 / scale, 1.0 / scale, 1.0 / scale], "children": [1] })];
        // Every bone hangs on the hips, at its own place.
        nodes.push(json!({ "name": names[0], "translation": own(at[0]), "children": [2, 3, 4, 5, 6] }));
        for k in 1..6 {
            nodes.push(json!({ "name": names[k], "translation": own(sub(at[k], at[0])) }));
        }
        nodes.push(json!({ "name": "Body", "mesh": 0, "skin": 0 }));
        let json = json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0, 7] }],
            "nodes": nodes,
            "skins": [{ "joints": [1, 2, 3, 4, 5, 6], "inverseBindMatrices": 0 }],
            "meshes": [{ "name": "Body", "primitives": [{ "attributes": { "POSITION": 1 } }] }],
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": matrices }, { "buffer": 0, "byteOffset": matrices, "byteLength": bin.len() - matrices }],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 6, "type": "MAT4" },
                { "bufferView": 1, "componentType": 5126, "count": corners, "type": "VEC3" },
            ],
        });
        write_glb(&Glb { json, bin }).unwrap()
    }

    fn options() -> CapeOptions {
        CapeOptions { length: 1.2, width: None, name: "Cape".into(), spacing: 0.06, left: None, right: None }
    }

    const MIXAMO: [&str; 6] = ["mixamorig:Hips", "mixamorig:Spine", "mixamorig:Neck", "mixamorig:LeftArm", "mixamorig:RightArm", "mixamorig:LeftHand"];

    #[test]
    fn a_cape_hangs_behind_the_shoulders_at_any_scale_and_either_way_up() {
        for (scale, lying) in [(1.0, false), (100.0, false), (1.0, true), (100.0, true)] {
            let (bytes, info) = add_cape(&model(scale, lying, MIXAMO), &options()).unwrap();
            // As wide as the shoulders (0.4 m), 1.2 m long, a vertex every 6 cm.
            assert_eq!((info.columns, info.rows, info.vertices, info.triangles), (7, 20, 8 * 21, 7 * 20 * 2), "{info:?}");
            assert!((info.width - 0.4).abs() < 1.0e-6 && (info.length - 1.2).abs() < 1.0e-6, "{info:?}");
            assert_eq!(info.shoulders, ("mixamorig:LeftArm".to_string(), "mixamorig:RightArm".to_string()));
            assert_eq!(info.follows, ["mixamorig:Spine", "mixamorig:Hips"]);
            assert_eq!((info.edge, info.body), (if lying { "front" } else { "top" }, 8));

            let glb = read_glb(&bytes).unwrap();
            let node = glb.json["nodes"].as_array().unwrap().last().unwrap().clone();
            assert_eq!((node["name"].as_str(), node["skin"].as_u64()), (Some("Cape"), Some(0)));
            assert!(glb.json["scenes"][0]["nodes"].as_array().unwrap().contains(&json!(8)));
            let primitive = &glb.json["meshes"][node["mesh"].as_u64().unwrap() as usize]["primitives"][0];
            let own = floats(&glb, &primitive["attributes"]["POSITION"], 3).unwrap();
            // Where its vertices are in the world: the armature stands a lying model up.
            let places: Vec<V3> = own.chunks_exact(3).map(|p| if lying { [p[0] / scale, p[2] / scale, -p[1] / scale] } else { [p[0] / scale, p[1] / scale, p[2] / scale] }).collect();
            assert_eq!(places.len(), info.vertices);
            // From just above the shoulders (1.45 m) down 1.2 m, behind the body's back
            // (0.15 m behind the spine, the character facing +Z), between the shoulders.
            let (top, hem) = (places[0], places[places.len() - 1]);
            assert!((top[1] - 1.48).abs() < 1.0e-4 && (hem[1] - 0.28).abs() < 1.0e-4, "{top:?} to {hem:?}");
            assert!((top[0] - 0.2).abs() < 1.0e-4 && (hem[0] + 0.2).abs() < 1.0e-4, "{top:?} to {hem:?}");
            for place in &places {
                assert!((place[2] + 0.18).abs() < 1.0e-4, "3 cm off the body's back: {place:?}");
            }
            // Its triangles face back, and what it says about its numbers holds.
            let indices_at = &glb.json["accessors"][primitive["indices"].as_u64().unwrap() as usize];
            let view = &glb.json["bufferViews"][indices_at["bufferView"].as_u64().unwrap() as usize];
            let start = view["byteOffset"].as_u64().unwrap() as usize;
            let index = |k: usize| u32::from_le_bytes(glb.bin[start + k * 4..start + k * 4 + 4].try_into().unwrap()) as usize;
            assert_eq!(indices_at["count"].as_u64(), Some(info.triangles as u64 * 3));
            for triangle in 0..info.triangles {
                let [a, b, c] = [places[index(triangle * 3)], places[index(triangle * 3 + 1)], places[index(triangle * 3 + 2)]];
                assert!(cross(sub(b, a), sub(c, a))[2] < 0.0, "triangle {triangle} faces the body");
            }
            assert_eq!(glb.json["buffers"][0]["byteLength"].as_u64(), Some(glb.bin.len() as u64));
            let said = &glb.json["accessors"][primitive["attributes"]["POSITION"].as_u64().unwrap() as usize];
            for k in 0..3 {
                let (low, high) = own.chunks_exact(3).fold((f64::MAX, f64::MIN), |(low, high), p| (low.min(p[k]), high.max(p[k])));
                assert!((said["min"][k].as_f64().unwrap() - low).abs() < 1.0e-3 && (said["max"][k].as_f64().unwrap() - high).abs() < 1.0e-3);
            }
            // Its top row follows the highest bone of the spine alone; the hem, the hips.
            let weights = floats(&glb, &primitive["attributes"]["WEIGHTS_0"], 4).unwrap();
            assert_eq!((&weights[..4], &weights[weights.len() - 4..]), (&[1.0, 0.0, 0.0, 0.0][..], &[1.0, 0.0, 0.0, 0.0][..]));
            let joints_at = &glb.json["accessors"][primitive["attributes"]["JOINTS_0"].as_u64().unwrap() as usize];
            let view = &glb.json["bufferViews"][joints_at["bufferView"].as_u64().unwrap() as usize];
            let start = view["byteOffset"].as_u64().unwrap() as usize;
            let joint = |vertex: usize| u16::from_le_bytes(glb.bin[start + vertex * 8..start + vertex * 8 + 2].try_into().unwrap());
            assert_eq!((joint(0), joint(info.vertices - 1)), (1, 0));
            // A small skeleton before the body's (hair, say) is passed over.
            let mut two = read_glb(&model(scale, lying, MIXAMO)).unwrap();
            let body = two.json["skins"][0].clone();
            two.json["skins"] = json!([{ "joints": [3] }, body]);
            two.json["nodes"][7]["skin"] = json!(1);
            let (with_two, other) = add_cape(&write_glb(&two).unwrap(), &options()).unwrap();
            assert_eq!((other.vertices, other.body, &other.shoulders), (info.vertices, 8, &info.shoulders));
            assert_eq!(read_glb(&with_two).unwrap().json["nodes"][8]["skin"].as_u64(), Some(1));
            // A second one needs another name.
            assert!(add_cape(&bytes, &options()).unwrap_err().contains("already has a mesh named"));
            let (_, second) = add_cape(&bytes, &CapeOptions { name: "Cloak".into(), ..options() }).unwrap();
            // The first cape is on the skeleton now, so the second hangs behind it.
            assert_eq!(second.body, 8 + info.vertices);
        }
    }

    #[test]
    fn shoulders_are_found_by_many_names_or_said() {
        for names in [
            ["Hips", "Spine", "Neck", "upperarm_l", "upperarm_r", "hand_l"],
            ["pelvis", "spine_01", "neck_01", "UpperArm.L", "UpperArm.R", "Hand.L"],
            ["Bip01 Pelvis", "Bip01 Spine", "Bip01 Neck", "Bip01 L UpperArm", "Bip01 R UpperArm", "Bip01 L Hand"],
            ["root", "DEF-spine", "DEF-neck", "DEF-upper_arm.L", "DEF-upper_arm.R", "DEF-hand.L"],
            ["hip", "abdomen", "neck", "lShldr", "rShldr", "lHand"],
            ["Hips", "Spine", "Neck", "ArmL", "ArmR", "HandL"],
        ] {
            let (_, info) = add_cape(&model(1.0, false, names), &options()).unwrap();
            assert_eq!(info.shoulders, (names[3].to_string(), names[4].to_string()), "{names:?}");
        }
        assert_eq!([side_of("mixamorig:RightArm"), side_of("Spine"), side_of("Bip01 L Hand"), side_of("thigh_r"), side_of("lArm"), side_of("Lower"), side_of("pelvis")], [-1, 0, 1, -1, 1, 0, 0]);
        // Collar bones are nearer the neck than the shoulders are: the arms that hang on them
        // are used, and without any the cape is wider than the bones are apart.
        let collars = ["pelvis", "spine_01", "neck_01", "Shoulder.L", "Shoulder.R", "Hand.L"];
        let (_, info) = add_cape(&model(1.0, false, collars), &options()).unwrap();
        assert!((info.width - 0.96).abs() < 1.0e-6 && info.shoulders.0 == "Shoulder.L", "{info:?}");
        // Names that say nothing: the answer lists the bones, and they can be given.
        let odd = ["root", "back", "top", "wing1", "wing2", "claw"];
        let error = add_cape(&model(1.0, false, odd), &options()).unwrap_err();
        assert!(error.contains("--left and --right") && error.contains("wing1"), "{error}");
        let said = CapeOptions { left: Some("wing1".into()), right: Some("WING2".into()), width: Some(0.8), ..options() };
        let (_, info) = add_cape(&model(1.0, false, odd), &said).unwrap();
        assert_eq!((info.shoulders.0.as_str(), info.columns), ("wing1", 14));
        assert!(add_cape(&model(1.0, false, odd), &CapeOptions { left: Some("nothing".into()), right: Some("wing2".into()), ..options() }).unwrap_err().contains("no bone named"));
        assert!(add_cape(&model(1.0, false, odd), &CapeOptions { left: Some("wing1".into()), ..options() }).unwrap_err().contains("go together"));
        assert!(add_cape(b"{\"asset\":{}}", &options()).unwrap_err().contains("isn't a .glb"));
    }

    #[test]
    fn matrices_turn_back() {
        let node = json!({ "translation": [1.0, 2.0, 3.0], "rotation": [0.0, 0.7071068, 0.0, 0.7071068], "scale": [2.0, 2.0, 2.0] });
        let matrix = local_of(&node);
        let back = mul(&matrix, &inverse(&matrix).unwrap());
        for k in 0..16 {
            assert!((back[k] - IDENTITY[k]).abs() < 1.0e-6, "{back:?}");
        }
        // A quarter turn round Y takes X to -Z, twice the size.
        assert!((matrix[2] + 2.0).abs() < 1.0e-6 && matrix[0].abs() < 1.0e-6, "{matrix:?}");
        let file = cloth_file("Cloak", "front", 20);
        assert!(file.contains("mesh: \"Cloak\"") && file.contains("edge = \"front\"         # the side") && file.contains("iterations = 6         # solver"), "{file}");
        // A finer cape gets more passes, up to 16.
        assert!(cloth_file("Cape", "top", 37).contains("iterations = 11 ") && cloth_file("Cape", "top", 160).contains("iterations = 16 "));
    }
}
