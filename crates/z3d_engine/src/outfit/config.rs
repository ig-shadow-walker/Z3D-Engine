//! The Zetta outfit config (`<model>.outfit.json`, format `zetta-outfit`, version 1), read the way
//! Zetta's own loader reads it (`config.ts › parseOutfitConfig` in the platform's frontend): every
//! field is checked, broken values fall back to the defaults, and a file that isn't an outfit config,
//! or comes from a newer version, is refused.
//!
//! Only what a game needs is kept: the Studio's re-editing fields (`fit`, `fromBody`,
//! `sourcePostId`, `pin`, `hideCovered`) aren't read.

use serde_json::Value;

pub const FORMAT: &str = "zetta-outfit";
pub const VERSION: f64 = 1.0;

/// How a garment is worn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attach {
    /// Hung whole from one bone.
    Rigid,
    /// Moved by the GLB's own skinning.
    Skinned,
    /// Simulated.
    Cloth,
}

/// A cloth garment's fabric: every value 0–1 but `mass` (kg) and `max_distance` (the GLB's units).
#[derive(Clone, Debug, PartialEq)]
pub struct ClothSettings {
    pub mass: f64,
    pub stiffness: f64,
    pub bending: f64,
    pub damping: f64,
    pub friction: f64,
    pub gravity: f64,
    pub max_distance: f64,
}

impl Default for ClothSettings {
    fn default() -> Self {
        ClothSettings { mass: 1.0, stiffness: 0.85, bending: 0.2, damping: 0.15, friction: 0.3, gravity: 1.0, max_distance: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// The node the part's mesh is (or is under).
    pub mesh: String,
    /// The vertices held to the body, in the GLB's vertex order.
    pub pinned: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Garment {
    pub name: String,
    /// The node the garment's parts are under.
    pub mesh: String,
    pub parts: Vec<Part>,
    pub attach: Attach,
    pub bone: Option<String>,
    /// The `mesh` names of the garments this one is worn over.
    pub over: Vec<String>,
    pub cloth: Option<ClothSettings>,
}

/// A shape on a bone, in that bone's own space.
#[derive(Clone, Debug, PartialEq)]
pub enum Collider {
    Capsule { bone: String, start: [f64; 3], end: [f64; 3], radius: f64 },
    Hull { bone: String, points: Vec<[f64; 3]> },
}

impl Collider {
    pub fn bone(&self) -> &str {
        match self {
            Collider::Capsule { bone, .. } | Collider::Hull { bone, .. } => bone,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutfitConfig {
    /// The GLB's units → metres.
    pub meters_per_unit: f64,
    pub body_meshes: Vec<String>,
    /// The bones that are no part of an arm or a leg (hips to head); `None` in files saved before
    /// 2026-12-15, whose loader tells the trunk by bone names.
    pub trunk: Option<Vec<String>>,
    pub garments: Vec<Garment>,
    pub colliders: Vec<Collider>,
    /// Metres per second², downwards.
    pub gravity: f64,
    pub iterations: u32,
    /// How high the ground is, in the GLB's units up from its origin.
    pub ground: Option<f64>,
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| v.is_finite())
}

fn positive(value: &Value, fallback: f64) -> f64 {
    number(value).filter(|v| *v > 0.0).unwrap_or(fallback)
}

fn clamp01(value: &Value, fallback: f64) -> f64 {
    number(value).map_or(fallback, |v| v.clamp(0.0, 1.0))
}

fn tuple3(value: &Value, fallback: [f64; 3]) -> [f64; 3] {
    match value.as_array() {
        Some(a) if a.len() == 3 && a.iter().all(|v| number(v).is_some()) => [number(&a[0]).unwrap(), number(&a[1]).unwrap(), number(&a[2]).unwrap()],
        _ => fallback,
    }
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().filter_map(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

fn cloth(value: &Value) -> ClothSettings {
    let d = ClothSettings::default();
    ClothSettings {
        mass: positive(&value["mass"], d.mass),
        stiffness: clamp01(&value["stiffness"], d.stiffness),
        bending: clamp01(&value["bending"], d.bending),
        damping: clamp01(&value["damping"], d.damping),
        friction: clamp01(&value["friction"], d.friction),
        gravity: number(&value["gravity"]).map_or(d.gravity, |v| v.max(0.0)),
        max_distance: number(&value["maxDistance"]).map_or(0.0, |v| v.max(0.0)),
    }
}

impl OutfitConfig {
    /// Whether this JSON is an outfit config at all (any version).
    pub fn is_outfit(value: &Value) -> bool {
        value["format"].as_str() == Some(FORMAT)
    }

    pub fn parse(value: &Value) -> Result<OutfitConfig, String> {
        if !Self::is_outfit(value) {
            return Err("not an outfit config".into());
        }
        match number(&value["version"]) {
            Some(v) if v <= VERSION => {}
            v => return Err(format!("outfit config version {} is newer than this loader", v.map_or("?".into(), |v| v.to_string()))),
        }
        let garments = value["garments"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|g| {
                        let mesh = g["mesh"].as_str().filter(|s| !s.is_empty())?.to_string();
                        let item = g["kind"].as_str() == Some("item");
                        let attach = match g["attach"].as_str() {
                            _ if item => Attach::Rigid,
                            Some("rigid") => Attach::Rigid,
                            Some("cloth") => Attach::Cloth,
                            _ => Attach::Skinned,
                        };
                        let parts = g["parts"]
                            .as_array()
                            .map(|parts| {
                                parts
                                    .iter()
                                    .filter_map(|p| {
                                        let mesh = p["mesh"].as_str().filter(|s| !s.is_empty())?.to_string();
                                        let pinned = if attach == Attach::Cloth {
                                            p["pinnedVertices"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64()).map(|v| v as u32).collect()).unwrap_or_default()
                                        } else {
                                            Vec::new()
                                        };
                                        Some(Part { mesh, pinned })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        Some(Garment {
                            name: g["name"].as_str().filter(|s| !s.is_empty()).map_or_else(|| mesh.clone(), str::to_string),
                            parts,
                            attach,
                            bone: g["bone"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
                            over: strings(&g["over"]),
                            cloth: (attach == Attach::Cloth).then(|| cloth(&g["cloth"])),
                            mesh,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let colliders = value["colliders"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|c| {
                        let bone = c["bone"].as_str().filter(|s| !s.is_empty())?.to_string();
                        if c["shape"].as_str() == Some("hull") {
                            let points: Vec<[f64; 3]> = c["points"]
                                .as_array()
                                .map(|a| a.iter().filter(|p| p.as_array().is_some_and(|p| p.len() == 3 && p.iter().all(|v| number(v).is_some()))).map(|p| tuple3(p, [0.0; 3])).collect())
                                .unwrap_or_default();
                            return (points.len() >= 4).then_some(Collider::Hull { bone, points });
                        }
                        let radius = number(&c["radius"]).filter(|r| *r > 0.0)?;
                        Some(Collider::Capsule { bone, start: tuple3(&c["start"], [0.0; 3]), end: tuple3(&c["end"], [0.0; 3]), radius })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let physics = &value["physics"];
        Ok(OutfitConfig {
            meters_per_unit: positive(&value["metersPerUnit"], 1.0),
            body_meshes: value["body"]["meshes"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).map(str::to_string).collect()).unwrap_or_default(),
            trunk: value["body"]["trunk"].as_array().filter(|a| !a.is_empty()).map(|a| a.iter().filter_map(|v| v.as_str()).map(str::to_string).collect()),
            garments,
            colliders,
            gravity: number(&physics["gravity"]).unwrap_or(9.81),
            iterations: physics["iterations"].as_u64().map_or(2, |v| v.clamp(1, 32) as u32),
            ground: number(&physics["ground"]),
        })
    }

    /// The garments that are cloth.
    pub fn cloths(&self) -> impl Iterator<Item = &Garment> {
        self.garments.iter().filter(|g| g.attach == Attach::Cloth && g.cloth.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_config_is_read_with_its_defaults() {
        let config = OutfitConfig::parse(&json!({
            "format": "zetta-outfit", "version": 1, "metersPerUnit": 1.8,
            "body": { "meshes": ["Body"], "trunk": ["Hip", "Spine"] },
            "garments": [
                { "name": "Robe", "mesh": "Robe", "attach": "cloth", "parts": [{ "mesh": "Robe_0", "pinnedVertices": [0, 2, -1, 1.5] }], "cloth": { "stiffness": 2, "damping": 0.5 } },
                { "mesh": "Sword", "kind": "item", "attach": "cloth", "bone": "Hand", "parts": [] },
                { "name": "nothing" }
            ],
            "colliders": [
                { "bone": "Hip", "shape": "capsule", "start": [0, 0, 0], "end": [0, 1, 0], "radius": 0.1 },
                { "bone": "Hip", "shape": "hull", "points": [[0, 0, 0], [1, 0, 0], [0, 1, 0]] },
                { "bone": "Leg", "shape": "capsule", "radius": -1 }
            ],
            "physics": { "gravity": 9.81, "iterations": 99, "ground": 0.0 }
        }))
        .unwrap();
        assert_eq!(config.garments.len(), 2);
        let robe = &config.garments[0];
        assert_eq!(robe.parts[0].pinned, vec![0, 2]);
        let cloth = robe.cloth.as_ref().unwrap();
        assert_eq!((cloth.stiffness, cloth.damping, cloth.bending), (1.0, 0.5, 0.2));
        assert_eq!(config.garments[1].attach, Attach::Rigid);
        assert!(config.garments[1].cloth.is_none());
        // A hull needs four points; a capsule a radius.
        assert_eq!(config.colliders.len(), 1);
        assert_eq!((config.iterations, config.ground), (32, Some(0.0)));
        assert_eq!(config.cloths().count(), 1);
    }

    #[test]
    fn other_files_and_newer_versions_are_refused() {
        assert!(OutfitConfig::parse(&json!({ "format": "something" })).is_err());
        assert!(OutfitConfig::parse(&json!({ "format": "zetta-outfit", "version": 2 })).is_err());
    }
}
