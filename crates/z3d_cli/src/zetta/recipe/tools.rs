//! The Studio tools' settings as data: the web's `*-settings-value.ts` (retopology, segment,
//! texture, Smart UV, auto rig, splat) and `postProcessRequestBody`, as the SDK's
//! `tool-settings.ts` ports them, without `origin` or `sourcePostId` (the server adds those). Each
//! tool has its defaults and the one mapping from its settings to a request, so a step sends what
//! the Studio panel sends.

use serde_json::{Value, json};

use super::Map;
use super::js::{self, is, str_of, truthy};

pub const SMART_TOPOLOGY: &str = "smart_topology";
pub const AI_SEGMENTATION: &str = "ai_segmentation";
pub const SMART_SEGMENTATION: &str = "smart_segmentation";
pub const RETEXTURE: &str = "retexture";
pub const AUTO_RIGGING: &str = "auto_rigging";
pub const SMART_UV: &str = "smart_uv";
pub const SPLAT_BASE: &str = "gaussian_splat";
pub const SPLAT_MODEL: &str = "n25";

/// Smart UV refuses meshes over this many triangles.
pub const SMART_UV_MAX_TRIANGLES: f64 = 80_000.0;

/// The bone namings the Studio offers; anything else is treated as `standard`, and a naming
/// applies to a humanoid (`biped`) only.
pub const RIG_SPEC_VALUES: [&str; 6] = ["standard", "mixamo", "unity", "unreal", "vrm", "actorcore"];
pub const HUMANOID_RIG_TYPE: &str = "biped";
pub const DEFAULT_RIG_TYPE: &str = "biped";
pub const DEFAULT_RIG_SPEC: &str = "standard";
pub const DEFAULT_RIG_OUT_FORMAT: &str = "glb";

pub fn is_known_rig_spec(v: Option<&Value>) -> bool {
    str_of(v).is_some_and(|s| RIG_SPEC_VALUES.contains(&s))
}

fn object(v: Value) -> Map {
    v.as_object().cloned().unwrap_or_default()
}

pub fn retopology_defaults() -> Map {
    object(json!({ "engine": "r1", "faceLevel": "medium", "polygonType": "triangle", "faces": 8000, "bake": true, "unwrapUvs": false }))
}

pub fn segment_defaults() -> Map {
    object(json!({ "mode": "segment", "granularity": "balanced", "splitByConnectivity": true, "hint": "" }))
}

pub fn texture_defaults() -> Map {
    object(json!({ "tier": RETEXTURE, "alignment": "original_image", "bake": true, "pbr": true, "fast": false, "delight": true, "removeBg": true }))
}

pub fn smart_uv_defaults() -> Map {
    object(json!({ "bake": true, "orientation": "as-is", "compress": false }))
}

pub fn auto_rig_defaults() -> Map {
    object(json!({ "rigType": DEFAULT_RIG_TYPE, "spec": DEFAULT_RIG_SPEC, "outFormat": DEFAULT_RIG_OUT_FORMAT }))
}

pub fn splat_defaults() -> Map {
    object(json!({ "subject": "object", "engine": SPLAT_MODEL, "removeBackground": true, "ratio": "16:9", "resolution": "1K" }))
}

pub fn isolate_defaults() -> Map {
    object(json!({ "identify": true, "sensitivity": "low", "maxParts": 6, "pose": "t", "extraParts": [], "model": null }))
}

/// A post-process tool's own fields, as its settings build them (`PostProcessSettingsRequest`).
/// `None` is "undefined": the field isn't sent.
#[derive(Default)]
pub struct PostProcess {
    pub code: String,
    pub prompt: Option<String>,
    pub model: Option<String>,
    pub face_count: Option<Value>,
    pub segment_granularity: Option<String>,
    pub split_by_connectivity: Option<bool>,
    pub polygon_type: Option<String>,
    pub rig_type: Option<String>,
    pub rig_spec: Option<String>,
    pub rig_out_format: Option<String>,
    pub export_orientation: Option<String>,
    pub compress_geometry: bool,
    pub texture_alignment: Option<String>,
    pub bake: Option<bool>,
    pub unwrap_uvs: bool,
    pub enable_pbr: Option<Value>,
    pub texture_fast: bool,
    pub delight: Option<Value>,
}

fn string_of(v: Option<&Value>) -> Option<String> {
    str_of(v).map(str::to_string)
}

/// `postProcessRequestBody` without the fields the server adds.
pub fn post_process_body(input: &PostProcess) -> Map {
    let mut body = Map::new();
    body.insert("spec".into(), json!({ "postProcess": [input.code] }));
    let set = |body: &mut Map, key: &str, value: Option<&String>| {
        if let Some(v) = value.filter(|v| !v.is_empty()) {
            body.insert(key.into(), json!(v));
        }
    };
    if let Some(p) = input.prompt.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        body.insert("prompt".into(), json!(p));
    }
    set(&mut body, "model", input.model.as_ref());
    if input.unwrap_uvs {
        body.insert("unwrapUvs".into(), json!(true));
    }
    if let Some(n) = &input.face_count {
        body.insert("faceCount".into(), n.clone());
    }
    set(&mut body, "segmentGranularity", input.segment_granularity.as_ref());
    if input.split_by_connectivity == Some(false) {
        body.insert("splitByConnectivity".into(), json!(false));
    }
    set(&mut body, "polygonType", input.polygon_type.as_ref());
    set(&mut body, "rigType", input.rig_type.as_ref());
    set(&mut body, "rigSpec", input.rig_spec.as_ref());
    set(&mut body, "rigOutFormat", input.rig_out_format.as_ref());
    set(&mut body, "exportOrientation", input.export_orientation.as_ref());
    if input.compress_geometry {
        body.insert("compressGeometry".into(), json!(true));
    }
    set(&mut body, "textureAlignment", input.texture_alignment.as_ref());
    if input.bake == Some(false) {
        body.insert("bake".into(), json!(false));
    }
    if let Some(v) = &input.enable_pbr {
        body.insert("enablePBR".into(), v.clone());
    }
    if input.texture_fast {
        body.insert("textureFast".into(), json!(true));
    }
    if let Some(v) = &input.delight {
        body.insert("delight".into(), v.clone());
    }
    body
}

/// The polygon range Zetta R1 takes for a topology.
pub fn retopology_bounds(polygon_type: Option<&Value>) -> (i64, i64) {
    if is(polygon_type, "quadrilateral") { (500, 10_000) } else { (500, 20_000) }
}

/// An R1 budget outside the range. Only R1 takes a count.
pub fn retopology_out_of_range(value: &Map) -> bool {
    let (min, max) = retopology_bounds(value.get("polygonType"));
    let faces = value.get("faces").and_then(Value::as_f64);
    is(value.get("engine"), "r1") && faces.is_none_or(|f| !f.is_finite() || f < min as f64 || f > max as f64)
}

/// Zetta R1 takes an exact count (never a level, which the server refuses on it), and may unwrap
/// UVs too.
pub fn retopology_request(value: &Map) -> PostProcess {
    PostProcess {
        code: SMART_TOPOLOGY.into(),
        model: string_of(value.get("engine")),
        polygon_type: string_of(value.get("polygonType")),
        face_count: value.get("faces").filter(|f| f.is_number()).cloned(),
        bake: value.get("bake").and_then(Value::as_bool),
        unwrap_uvs: value.get("unwrapUvs") == Some(&json!(true)),
        ..PostProcess::default()
    }
}

pub fn segment_code(value: &Map) -> &'static str {
    if is(value.get("mode"), "smart") { SMART_SEGMENTATION } else { AI_SEGMENTATION }
}

pub fn segment_request(value: &Map) -> PostProcess {
    let hint = str_of(value.get("hint")).map(str::trim).unwrap_or("");
    let smart = is(value.get("mode"), "smart");
    PostProcess {
        code: segment_code(value).into(),
        segment_granularity: string_of(value.get("granularity")),
        prompt: (smart && !hint.is_empty()).then(|| hint.to_string()),
        split_by_connectivity: (!smart && !truthy(value.get("splitByConnectivity"))).then_some(false),
        ..PostProcess::default()
    }
}

pub fn texture_request(value: &Map) -> PostProcess {
    PostProcess {
        code: js::string(value.get("tier")),
        texture_alignment: string_of(value.get("alignment")),
        enable_pbr: value.get("pbr").cloned(),
        bake: (!truthy(value.get("bake"))).then_some(false),
        texture_fast: truthy(value.get("fast")) && is(value.get("tier"), RETEXTURE),
        delight: value.get("delight").cloned(),
        ..PostProcess::default()
    }
}

pub fn smart_uv_request(value: &Map) -> PostProcess {
    let orientation = str_of(value.get("orientation")).filter(|o| *o != "as-is");
    PostProcess {
        code: SMART_UV.into(),
        bake: (!truthy(value.get("bake"))).then_some(false),
        export_orientation: orientation.map(str::to_string),
        compress_geometry: truthy(value.get("compress")),
        ..PostProcess::default()
    }
}

/// Each choice is sent only when it isn't the default; a bone naming for a humanoid only, and one
/// the Studio doesn't offer never.
pub fn auto_rig_request(value: &Map) -> PostProcess {
    let rig_type = value.get("rigType");
    let spec = value.get("spec");
    PostProcess {
        code: AUTO_RIGGING.into(),
        rig_type: if is(rig_type, DEFAULT_RIG_TYPE) { None } else { string_of(rig_type) },
        rig_spec: (is(rig_type, HUMANOID_RIG_TYPE) && !is(spec, DEFAULT_RIG_SPEC) && is_known_rig_spec(spec)).then(|| string_of(spec)).flatten(),
        rig_out_format: if is(value.get("outFormat"), DEFAULT_RIG_OUT_FORMAT) { None } else { string_of(value.get("outFormat")) },
        ..PostProcess::default()
    }
}

/// The splat engine's cut-out is an object's only, on the first splat engine: (model, removeBackground).
pub fn splat_request(value: &Map) -> (Option<Value>, bool) {
    let offers_cut_out = is(value.get("subject"), "object") && is(value.get("engine"), SPLAT_MODEL);
    (value.get("engine").cloned(), offers_cut_out && value.get("removeBackground") == Some(&json!(true)))
}
