//! `z3d model <file>`: what's in a glTF model (.glb or .gltf), read without running the game:
//! its scenes, animation clips with their lengths, meshes, skeletons, and how big it is.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::engine::Result;

/// The JSON part of a .glb or .gltf file.
fn gltf_json(bytes: &[u8]) -> Result<Value> {
    let json_bytes = if bytes.starts_with(b"glTF") {
        // Binary glTF: a 12-byte header, then chunks of (length, kind, data); the first is JSON.
        if bytes.len() < 20 {
            return Err("the file is too short to be a .glb".into());
        }
        let length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let kind = &bytes[16..20];
        if kind != b"JSON" || bytes.len() < 20 + length {
            return Err("the .glb has no JSON chunk first".into());
        }
        &bytes[20..20 + length]
    } else {
        bytes
    };
    serde_json::from_slice(json_bytes).map_err(|e| format!("it isn't a glTF model: {e}"))
}

fn vec3(value: &Value) -> Option<[f64; 3]> {
    let a = value.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
}

/// The model's description, as JSON.
pub fn describe(bytes: &[u8]) -> Result<Value> {
    let gltf = gltf_json(bytes)?;
    let empty = Vec::new();
    let list = |key: &str| gltf[key].as_array().unwrap_or(&empty).clone();
    let accessors = list("accessors");

    let clips: Vec<Value> = list("animations")
        .iter()
        .enumerate()
        .map(|(i, animation)| {
            // A clip lasts as long as its longest channel: each sampler's input accessor's max.
            let length = animation["samplers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| accessors.get(s["input"].as_u64()? as usize)?["max"].get(0)?.as_f64())
                .fold(0.0, f64::max);
            let name = animation["name"].as_str().map_or_else(|| format!("Animation{i}"), str::to_string);
            json!({ "name": name, "index": i, "seconds": (length * 1000.0).round() / 1000.0 })
        })
        .collect();

    // The meshes' bounds as stored, then scaled by the scale of the nodes that hold them
    // (the first one found for each mesh, with its parents'), which is how big it is in the game.
    let nodes = list("nodes");
    let mut parent = vec![None; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        for child in node["children"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
            if let Some(slot) = parent.get_mut(child as usize) {
                *slot = Some(i);
            }
        }
    }
    let scale_of = |mut node: usize| {
        let mut scale = [1.0; 3];
        let mut guard = 0;
        loop {
            if let Some(s) = vec3(&nodes[node]["scale"]) {
                for k in 0..3 {
                    scale[k] *= s[k];
                }
            }
            // A matrix's scale is the length of its first three columns.
            if let Some(m) = nodes[node]["matrix"].as_array().filter(|m| m.len() == 16) {
                let m: Vec<f64> = m.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect();
                for k in 0..3 {
                    scale[k] *= (m[k * 4].powi(2) + m[k * 4 + 1].powi(2) + m[k * 4 + 2].powi(2)).sqrt();
                }
            }
            guard += 1;
            match parent[node] {
                Some(p) if guard < 64 => node = p,
                _ => return scale,
            }
        }
    };
    let (mut min, mut max) = ([f64::MAX; 3], [f64::MIN; 3]);
    for (mesh_index, mesh) in list("meshes").iter().enumerate() {
        let scale = nodes.iter().position(|n| n["mesh"].as_u64() == Some(mesh_index as u64)).map_or([1.0; 3], scale_of);
        for primitive in mesh["primitives"].as_array().into_iter().flatten() {
            let Some(accessor) = primitive["attributes"]["POSITION"].as_u64().and_then(|a| accessors.get(a as usize)) else { continue };
            if let (Some(lo), Some(hi)) = (vec3(&accessor["min"]), vec3(&accessor["max"])) {
                for k in 0..3 {
                    min[k] = min[k].min(lo[k] * scale[k]).min(hi[k] * scale[k]);
                    max[k] = max[k].max(hi[k] * scale[k]).max(lo[k] * scale[k]);
                }
            }
        }
    }
    let size = (min[0] <= max[0]).then(|| {
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        json!({
            "size": [round(max[0] - min[0]), round(max[1] - min[1]), round(max[2] - min[2])],
            "min": [round(min[0]), round(min[1]), round(min[2])],
            "max": [round(max[0]), round(max[1]), round(max[2])],
        })
    });

    let scenes: Vec<Value> = list("scenes")
        .iter()
        .enumerate()
        .map(|(i, s)| json!({ "index": i, "name": s["name"], "asset": format!("#Scene{i}") }))
        .collect();
    Ok(json!({
        "scenes": scenes,
        "clips": clips,
        "meshes": list("meshes").len(),
        "materials": list("materials").len(),
        "skins": list("skins").len(),
        "nodes": nodes.len(),
        "bounds": size,
    }))
}

/// `z3d model <file>`.
pub fn command(path: &Path, glb: Option<&Path>, json: bool) -> Result<u8> {
    let mut bytes = fs::read(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    // An FBX is read as the GLB it becomes on import (`crate::fbx`).
    if crate::fbx::is_fbx(&bytes) {
        let converted = crate::fbx::to_glb(path).map_err(|e| format!("{}: {e}", path.display()))?;
        for note in &converted.notes {
            eprintln!("{note}");
        }
        bytes = converted.glb;
        if let Some(out) = glb {
            fs::write(out, &bytes).map_err(|e| format!("Couldn't write {}: {e}", out.display()))?;
            eprintln!("Wrote {} ({} KB).", out.display(), bytes.len() / 1024);
        }
    } else if glb.is_some() {
        return Err(format!("{} isn't an FBX: --glb is for turning an FBX into a GLB", path.display()).into());
    }
    let info = describe(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    if json {
        println!("{info}");
        return Ok(0);
    }
    let file = path.display();
    println!("{file}");
    let scenes = info["scenes"].as_array().cloned().unwrap_or_default();
    for scene in &scenes {
        println!("  scene {}{}", scene["asset"].as_str().unwrap_or(""), scene["name"].as_str().map(|n| format!(" ({n})")).unwrap_or_default());
    }
    if let Some(bounds) = info["bounds"].as_object() {
        let n = |v: &Value, k: usize| v[k].as_f64().unwrap_or(0.0);
        let (size, min, max) = (&bounds["size"], &bounds["min"], &bounds["max"]);
        println!(
            "  size {} × {} × {} (x × y × z, from {},{},{} to {},{},{}), in the game's units (metres)",
            n(size, 0), n(size, 1), n(size, 2), n(min, 0), n(min, 1), n(min, 2), n(max, 0), n(max, 1), n(max, 2)
        );
        let largest = (0..3).map(|k| n(size, k)).fold(0.0, f64::max);
        if largest > 20.0 {
            println!("  That's big for metres: it may be in centimetres (`Transform::from_scale(Vec3::splat(0.01))` makes it {:.2} m).", largest / 100.0);
        }
    }
    println!("  glTF models stand with +Y up and face +Z (Bevy's `Transform::looking_to` faces -Z: turn them 180° to face where an entity looks).");
    println!(
        "  {} mesh{}, {} material{}, {} skeleton{}",
        info["meshes"], if info["meshes"] == 1 { "" } else { "es" },
        info["materials"], if info["materials"] == 1 { "" } else { "s" },
        info["skins"], if info["skins"] == 1 { "" } else { "s" }
    );
    let clips = info["clips"].as_array().cloned().unwrap_or_default();
    if clips.is_empty() {
        println!("  no animation clips");
    } else {
        println!("  animation clips:");
        for clip in &clips {
            println!("    {:<24} {} s", clip["name"].as_str().unwrap_or(""), clip["seconds"]);
        }
    }
    Ok(0)
}
