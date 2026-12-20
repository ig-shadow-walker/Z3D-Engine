//! A dressed character's outfit config (`zetta-outfit`, written by the Studio's Outfit tab): how
//! its garments' cloth moves. `z3d zetta import` finds it with the model and puts it inside the
//! GLB (its scene's extras, `zettaOutfit`), measured for the model as it's placed, and writes it
//! beside the GLB too (`<name>.outfit.json`). Both engines' games then run the cloth by Zetta's own
//! solver as soon as the model is spawned, with nothing to set up.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::bring::Glb;
use super::client::Client;

/// The key an outfit is kept under in a GLB's scene extras (the engine's `outfit::EXTRAS_KEY`).
pub const EXTRAS_KEY: &str = "zettaOutfit";

/// An outfit found for a model, and where it was found (for the import's result).
#[derive(Clone, Debug)]
pub struct Found {
    pub config: Value,
    pub from: String,
}

/// Whether `value` is an outfit config this z3d reads.
pub fn is_outfit(value: &Value) -> bool {
    value["format"] == "zetta-outfit" && value["version"].as_u64().is_some_and(|v| v <= 1)
}

/// The outfit already inside a GLB.
pub fn embedded(glb: &Glb) -> Option<Value> {
    let scene = glb.json["scene"].as_u64().unwrap_or(0) as usize;
    let config = &glb.json["scenes"][scene]["extras"][EXTRAS_KEY];
    is_outfit(config).then(|| config.clone())
}

/// Every name a node or mesh has in the GLB.
fn names(glb: &Glb) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for list in ["nodes", "meshes"] {
        for item in glb.json[list].as_array().map_or(&[][..], Vec::as_slice) {
            if let Some(name) = item["name"].as_str() {
                out.insert(name.to_string());
            }
        }
    }
    out
}

/// Whether an outfit is for this model: every garment it dresses is found in it, by its mesh or a
/// part's.
pub fn fits(config: &Value, glb: &Glb) -> bool {
    let have = names(glb);
    let garments = config["garments"].as_array().map_or(&[][..], Vec::as_slice);
    !garments.is_empty()
        && garments.iter().all(|g| {
            g["mesh"].as_str().is_some_and(|m| have.contains(m)) || g["parts"].as_array().is_some_and(|parts| parts.iter().any(|p| p["mesh"].as_str().is_some_and(|m| have.contains(m))))
        })
}

/// The outfit beside a model file: `<stem>.outfit.json`, or else the one `.outfit.json` in its
/// folder whose garments are all in the model.
pub fn beside(path: &Path, glb: &Glb) -> Option<Found> {
    let read = |p: &Path| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(is_outfit);
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let own = folder.join(format!("{stem}.outfit.json"));
    if let Some(config) = read(&own) {
        return Some(Found { config, from: own.display().to_string() });
    }
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(folder).ok()?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.to_string_lossy().ends_with(".outfit.json")).collect();
    candidates.sort();
    let fitting: Vec<(PathBuf, Value)> = candidates.into_iter().filter_map(|p| read(&p).filter(|c| fits(c, glb)).map(|c| (p, c))).collect();
    // Two that both fit: no telling which, so neither (the import says how to pick).
    match fitting.as_slice() {
        [(p, c)] => Some(Found { config: c.clone(), from: p.display().to_string() }),
        _ => None,
    }
}

/// The outfit saved with a model in the Zetta 3D library: the account's own, or a shared model's.
pub fn from_library(client: &Client, anonymous: &Client, id: u64) -> Option<Found> {
    if let Ok(v) = client.get(&format!("/outfits/by-post/{id}"))
        && is_outfit(&v["config"])
    {
        return Some(Found { config: v["config"].clone(), from: format!("the Zetta 3D library (#{id})") });
    }
    let v = anonymous.get(&format!("/3d/public/outfits/by-post/{id}")).ok()?;
    is_outfit(&v["config"]).then(|| Found { config: v["config"].clone(), from: format!("the Zetta 3D library (#{id}, shared)") })
}

/// The outfit measured for the model as the import placed it: its root scaled by `scale` and
/// moved up `lift` (in the model's new units). The colliders are on bones and need nothing.
pub fn rescale(config: &mut Value, scale: f64, lift: f64) {
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    if let Some(m) = config["metersPerUnit"].as_f64() {
        config["metersPerUnit"] = json!(m / scale);
    }
    if let Some(g) = config["physics"]["ground"].as_f64() {
        config["physics"]["ground"] = json!(lift + g * scale);
    }
    for garment in config["garments"].as_array_mut().map_or(&mut [][..], Vec::as_mut_slice) {
        if let Some(d) = garment["cloth"]["maxDistance"].as_f64() {
            garment["cloth"]["maxDistance"] = json!(d * scale);
        }
    }
}

/// Puts an outfit into a GLB's scene extras.
pub fn embed(glb: &mut Glb, config: &Value) {
    let scene = glb.json["scene"].as_u64().unwrap_or(0) as usize;
    let extras = &mut glb.json["scenes"][scene]["extras"];
    if !extras.is_object() {
        *extras = json!({});
    }
    extras[EXTRAS_KEY] = config.clone();
}

/// How many of an outfit's garments are cloth.
pub fn cloths(config: &Value) -> usize {
    config["garments"].as_array().map_or(0, |g| g.iter().filter(|g| g["attach"] == "cloth" && g["cloth"].is_object()).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Value {
        json!({
            "format": "zetta-outfit", "version": 1, "metersPerUnit": 1.8,
            "garments": [{ "name": "Robe", "mesh": "Robe", "attach": "cloth", "parts": [{ "mesh": "Robe_0", "pinnedVertices": [] }], "cloth": { "maxDistance": 0.1 } }],
            "physics": { "gravity": 9.81, "ground": 0.0 },
        })
    }

    fn glb(nodes: &[&str]) -> Glb {
        Glb { json: json!({ "scene": 0, "scenes": [{ "nodes": [0] }], "nodes": nodes.iter().map(|n| json!({ "name": n })).collect::<Vec<_>>() }), rest: Vec::new() }
    }

    #[test]
    fn an_outfit_is_measured_for_the_model_as_placed() {
        let mut c = config();
        rescale(&mut c, 0.5, 0.2);
        assert_eq!(c["metersPerUnit"], 3.6);
        assert_eq!(c["physics"]["ground"], 0.2);
        assert_eq!(c["garments"][0]["cloth"]["maxDistance"], 0.05);
    }

    #[test]
    fn an_outfit_goes_inside_the_glb_and_is_read_back() {
        let mut g = glb(&["Body", "Robe_0"]);
        assert!(embedded(&g).is_none());
        assert!(fits(&config(), &g));
        assert!(!fits(&config(), &glb(&["Body"])));
        embed(&mut g, &config());
        assert_eq!(embedded(&g), Some(config()));
        assert_eq!(cloths(&config()), 1);
    }

    #[test]
    fn the_outfit_beside_a_file_is_found_by_its_garments() {
        let dir = std::env::temp_dir().join(format!("z3d-outfit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Dressed.outfit.json"), config().to_string()).unwrap();
        std::fs::write(dir.join("Other.outfit.json"), json!({ "format": "zetta-outfit", "version": 1, "garments": [{ "mesh": "Hat" }] }).to_string()).unwrap();
        let found = beside(&dir.join("witch.glb"), &glb(&["Robe_0"])).unwrap();
        assert!(found.from.ends_with("Dressed.outfit.json"));
        assert!(beside(&dir.join("witch.glb"), &glb(&["Body"])).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
