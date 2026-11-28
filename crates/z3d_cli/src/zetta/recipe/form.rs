//! The Generate 3D form: the Studio's form rules (`gen3d-request.ts`, `model-capabilities.ts`,
//! `generate-options.ts`), as the SDK's `generate-form.ts` ports them, limited to what a pipeline's
//! generate steps use. The form holds the controls as designed (Quality, Output, the polygon
//! count…); `derive_spec` turns them into the priced spec and `build_create_request` into the API's
//! fields. A step sends exactly what the Studio would for the same choices, so every rule here is
//! the Studio's, quirks included. The form is kept as a JSON object (the step's `settings`), so keys
//! it doesn't know and values of the wrong type survive, as they do in the SDK.

use serde_json::{Value, json};

use super::Map;
use super::js::{self, is, string_or_empty, truthy};

/// What an engine can do.
#[derive(Debug)]
pub struct Caps {
    pub label: &'static str,
    pub pbr: bool,
    pub custom_face_count: bool,
    pub low_poly: bool,
    pub extreme_texture: bool,
    pub face_range: Option<(i64, i64)>,
    pub quad_face_range: Option<(i64, i64)>,
    /// Per rung: low-poly, high-res, ultra.
    pub ceiling_by_quality: Option<[i64; 3]>,
    pub floor_by_quality: Option<[i64; 3]>,
    pub quad_ceiling_by_quality: Option<[i64; 3]>,
    pub quad_floor_by_quality: Option<[i64; 3]>,
    pub hd_texture: bool,
    pub image_tuning: bool,
    pub parts: bool,
    pub quad_any_base: bool,
    pub bare_low_poly: bool,
}

const NONE: Caps = Caps {
    label: "",
    pbr: false,
    custom_face_count: false,
    low_poly: false,
    extreme_texture: false,
    face_range: None,
    quad_face_range: None,
    ceiling_by_quality: None,
    floor_by_quality: None,
    quad_ceiling_by_quality: None,
    quad_floor_by_quality: None,
    hd_texture: false,
    image_tuning: false,
    parts: false,
    quad_any_base: false,
    bare_low_poly: false,
};

static N1: Caps = Caps { label: "Zetta N1", low_poly: true, pbr: true, custom_face_count: true, ..NONE };
static N25: Caps = Caps {
    label: "Zetta N2.5",
    low_poly: true,
    pbr: true,
    custom_face_count: true,
    ceiling_by_quality: Some([20_000, 1_000_000, 2_000_000]),
    floor_by_quality: Some([1_000, 1_000, 1_000]),
    quad_ceiling_by_quality: Some([10_000, 150_000, 150_000]),
    quad_floor_by_quality: Some([500, 1_000, 1_000]),
    hd_texture: true,
    image_tuning: true,
    parts: true,
    quad_any_base: true,
    bare_low_poly: true,
    ..NONE
};
static NP1: Caps = Caps { label: "Zetta Np1", pbr: true, custom_face_count: true, hd_texture: true, extreme_texture: true, image_tuning: true, face_range: Some((48, 20_000)), ..NONE };
static NP15: Caps = Caps {
    label: "Zetta Np1.5",
    pbr: true,
    custom_face_count: true,
    hd_texture: true,
    extreme_texture: true,
    image_tuning: true,
    quad_any_base: true,
    face_range: Some((48, 50_000)),
    quad_face_range: Some((48, 25_000)),
    ..NONE
};
static R1: Caps = Caps { label: "Zetta R1", ..NONE };
static ZS2: Caps = Caps { label: "Zetta Splat 2", ..NONE };
static ZS21: Caps = Caps { label: "Zetta Splat 2.1", ..NONE };

pub const MULTI_VIEW_MODIFIER: &str = "multi_view";
pub const FACE_COUNT_MODIFIER: &str = "custom_face_count";
pub const PBR_MODIFIER: &str = "pbr";
pub const DETAILED_GEOMETRY_MODIFIER: &str = "detailed_geometry";
pub const DETAILED_TEXTURE_MODIFIER: &str = "detailed_texture";
pub const EXTREME_TEXTURE_MODIFIER: &str = "extreme_texture";
pub const GENERATE_PARTS_MODIFIER: &str = "generate_parts";
pub const GEOMETRY_BASE: &str = "geometry_only";
pub const TEXTURED_BASE: &str = "textured";
pub const LOWPOLY_BASE: &str = "lowpoly";

/// The polygon bounds where an engine has no table of its own.
pub const POLYGON_MIN: i64 = 3_100;
pub const POLYGON_MAX: i64 = 1_480_000;
/// What each rung fills the polygon count with on an engine whose rungs are counts.
pub const QUALITY_POLYGONS: [i64; 3] = [9_000, 200_000, 1_000_000];
const LOW_POLY_CEILING: f64 = 15_000.0;
const ULTRA_FLOOR: f64 = 1_000_000.0;
const MAX_IMAGE_URL: usize = 2048;

/// An engine's capabilities, or None for an id this version doesn't know.
pub fn capabilities_of(model: Option<&Value>) -> Option<&'static Caps> {
    match js::str_of(model)? {
        "n1" => Some(&N1),
        "n25" => Some(&N25),
        "np1" => Some(&NP1),
        "np15" => Some(&NP15),
        "r1" => Some(&R1),
        "zs2" => Some(&ZS2),
        "zs21" => Some(&ZS21),
        _ => None,
    }
}

fn rung(quality: Option<&Value>) -> Option<usize> {
    match js::str_of(quality)? {
        "low-poly" => Some(0),
        "high-res" => Some(1),
        "ultra" => Some(2),
        _ => None,
    }
}

/// The Studio's own form defaults.
pub fn default_form() -> Map {
    let v = json!({
        "quality": "high-res",
        "output": "textured",
        "pbrMaterials": true,
        "polygonCount": QUALITY_POLYGONS[1].to_string(),
        "polygonType": "triangle",
        "textureQuality": "standard",
        "segmentParts": false,
        "realWorldScale": false,
        "textureAlignment": "geometry",
        "delight": false,
        "availability": null,
        "autofixImage": false,
        "compressGeometry": false,
        "exportUv": true,
        "imageFromPrompt": false,
        "removeBackground": true,
        "controlMode": true,
        "model": "n1",
        "imageUrl": "",
        "prompt": "",
        "title": "",
    });
    v.as_object().cloned().unwrap_or_default()
}

/// Which rung a polygon count implies on an engine whose rungs are counts, or None when it
/// shouldn't move it.
pub fn quality_for_polygons(raw: Option<&Value>) -> Option<&'static str> {
    let text = string_or_empty(raw);
    let parsed = js::parse_number(&text);
    if text.trim().is_empty() || !js::is_integer(parsed) {
        return None;
    }
    if parsed < POLYGON_MIN as f64 || parsed > POLYGON_MAX as f64 {
        return None;
    }
    Some(if parsed >= ULTRA_FLOOR {
        "ultra"
    } else if parsed > LOW_POLY_CEILING {
        "high-res"
    } else {
        "low-poly"
    })
}

/// The most and fewest polygons this form may ask for.
pub fn polygon_bounds(form: &Map) -> (i64, i64) {
    let Some(caps) = capabilities_of(form.get("model")) else { return (POLYGON_MIN, POLYGON_MAX) };
    let quads = is(form.get("polygonType"), "quadrilateral");
    if let Some(range) = caps.face_range {
        return if quads { caps.quad_face_range.unwrap_or(range) } else { range };
    }
    let (ceilings, floors) = if quads { (caps.quad_ceiling_by_quality, caps.quad_floor_by_quality) } else { (caps.ceiling_by_quality, caps.floor_by_quality) };
    let at = rung(form.get("quality"));
    (floors.zip(at).map_or(POLYGON_MIN, |(t, i)| t[i]), ceilings.zip(at).map_or(POLYGON_MAX, |(t, i)| t[i]))
}

/// The count a rung fills the field with, and so the count that isn't custom.
pub fn default_polygon_count(form: &Map) -> i64 {
    let caps = capabilities_of(form.get("model"));
    if caps.is_some_and(|c| c.face_range.is_some() || c.ceiling_by_quality.is_some()) {
        return polygon_bounds(form).1;
    }
    rung(form.get("quality")).map_or(QUALITY_POLYGONS[1], |i| QUALITY_POLYGONS[i])
}

/// Whether the count is a custom one (paid for), rather than the one the rung fills in.
pub fn has_custom_polygon_count(form: &Map, may_choose: bool) -> bool {
    if !may_choose || !capabilities_of(form.get("model")).is_some_and(|c| c.custom_face_count) {
        return false;
    }
    let raw = string_or_empty(form.get("polygonCount"));
    let raw = raw.trim();
    if raw.is_empty() {
        return false;
    }
    let parsed = js::parse_number(raw);
    !(js::is_integer(parsed) && parsed == default_polygon_count(form) as f64)
}

/// A change to the form, with the coupled controls kept in step: the engine's legal values, the
/// Low-Poly and Segmented-mesh invariants, and the polygon count following a rung, a topology or
/// an engine change, or moving the rung when typed, where a rung is a count.
pub fn apply_form_patch(current: &Map, patch: &Map) -> Map {
    let mut next = js::spread(current, patch);
    let Some(caps) = capabilities_of(next.get("model")) else { return next };

    if is(next.get("quality"), "low-poly") && !caps.low_poly {
        next.insert("quality".into(), json!("high-res"));
    }
    if is(next.get("textureQuality"), "extreme") && !caps.extreme_texture {
        next.insert("textureQuality".into(), json!("detailed"));
    }
    if is(next.get("polygonType"), "quadrilateral") && !caps.quad_any_base && !caps.low_poly {
        next.insert("polygonType".into(), json!("triangle"));
    }

    if is(next.get("quality"), "low-poly") {
        if !caps.bare_low_poly {
            next.insert("output".into(), json!("textured"));
        }
        next.insert("segmentParts".into(), json!(false));
    } else if truthy(next.get("segmentParts")) {
        next.insert("output".into(), json!("geometry"));
        next.insert("polygonType".into(), json!("triangle"));
    }

    if patch.contains_key("quality") && !js::strict_eq(patch.get("quality"), current.get("quality")) {
        let count = default_polygon_count(&next);
        next.insert("polygonCount".into(), json!(count.to_string()));
        next.insert("polygonCountTyped".into(), json!(false));
        return next;
    }
    if patch.contains_key("polygonType") && !js::strict_eq(patch.get("polygonType"), current.get("polygonType")) && !truthy(next.get("polygonCountTyped")) {
        let count = default_polygon_count(&next);
        next.insert("polygonCount".into(), json!(count.to_string()));
        return next;
    }
    if patch.contains_key("model") && !js::strict_eq(patch.get("model"), current.get("model")) {
        let (min, max) = polygon_bounds(&next);
        let count = js::number(next.get("polygonCount"));
        if !count.is_finite() || count < min as f64 || count > max as f64 {
            let count = default_polygon_count(&next);
            next.insert("polygonCount".into(), json!(count.to_string()));
            return next;
        }
    }
    if patch.contains_key("polygonCount")
        && caps.ceiling_by_quality.is_none()
        && let Some(implied) = quality_for_polygons(patch.get("polygonCount"))
    {
        next.insert("quality".into(), json!(implied));
    }
    next
}

/// The priced spec the form's controls resolve to: `{ generation: { base, modifiers } }`.
pub fn derive_spec(form: &Map, multi_view: bool, may_choose: bool) -> Value {
    let caps = capabilities_of(form.get("model"));
    let quality = form.get("quality");
    let output = form.get("output");
    let base = if is(quality, "low-poly") && caps.is_some_and(|c| c.low_poly) {
        LOWPOLY_BASE
    } else if is(output, "geometry") {
        GEOMETRY_BASE
    } else {
        TEXTURED_BASE
    };
    let mut modifiers: Vec<&str> = Vec::new();
    if multi_view {
        modifiers.push(MULTI_VIEW_MODIFIER);
    }
    if truthy(form.get("pbrMaterials")) && is(output, "textured") && caps.is_some_and(|c| c.pbr) {
        modifiers.push(PBR_MODIFIER);
    }
    if is(quality, "ultra") && caps.is_some_and(|c| c.ceiling_by_quality.is_some()) {
        modifiers.push(DETAILED_GEOMETRY_MODIFIER);
    }
    if truthy(form.get("segmentParts")) && is(output, "geometry") && !is(quality, "low-poly") && caps.is_some_and(|c| c.parts) {
        modifiers.push(GENERATE_PARTS_MODIFIER);
    }
    if is(output, "textured") {
        if is(form.get("textureQuality"), "extreme") && caps.is_some_and(|c| c.extreme_texture) {
            modifiers.push(EXTREME_TEXTURE_MODIFIER);
        } else if is(form.get("textureQuality"), "detailed") && caps.is_some_and(|c| c.hd_texture) {
            modifiers.push(DETAILED_TEXTURE_MODIFIER);
        }
    }
    if has_custom_polygon_count(form, may_choose) {
        modifiers.push(FACE_COUNT_MODIFIER);
    }
    json!({ "generation": { "base": base, "modifiers": modifiers } })
}

/// What the form's parameters alone would be refused for.
pub fn parameter_problems(form: &Map, may_choose: bool) -> Vec<String> {
    let mut problems = Vec::new();
    if has_custom_polygon_count(form, may_choose) {
        let parsed = js::number(form.get("polygonCount"));
        let (min, max) = polygon_bounds(form);
        if !js::is_integer(parsed) {
            problems.push("The polygon count must be a whole number.".to_string());
        } else if parsed < min as f64 || parsed > max as f64 {
            problems.push(format!("The polygon count must be between {} and {}.", js::format_count(min as f64), js::format_count(max as f64)));
        }
    }
    problems
}

/// The wire fields for the engine's own options.
fn engine_fields(form: &Map, spec: &Value) -> Map {
    let caps = capabilities_of(form.get("model"));
    let base = spec["generation"]["base"].as_str().unwrap_or("");
    let parts = spec["generation"]["modifiers"].as_array().is_some_and(|m| m.iter().any(|x| x == GENERATE_PARTS_MODIFIER));
    let quads = is(form.get("polygonType"), "quadrilateral");
    let mut out = Map::new();
    if (base == LOWPOLY_BASE || caps.is_some_and(|c| c.quad_any_base)) && !(parts && quads)
        && let Some(t) = form.get("polygonType")
    {
        out.insert("polygonType".into(), t.clone());
    }
    if base == LOWPOLY_BASE && is(form.get("output"), "geometry") && caps.is_some_and(|c| c.bare_low_poly) {
        out.insert("generationType".into(), json!("Geometry"));
    }
    if truthy(form.get("availability")) {
        out.insert("availability".into(), form["availability"].clone());
    }
    if caps.is_some_and(|c| c.image_tuning) {
        if truthy(form.get("realWorldScale")) {
            out.insert("autoSize".into(), json!(true));
        }
        if !is(form.get("textureAlignment"), "original_image")
            && let Some(t) = form.get("textureAlignment")
        {
            out.insert("textureAlignment".into(), t.clone());
        }
        if truthy(form.get("autofixImage")) {
            out.insert("autofixImage".into(), json!(true));
        }
        if truthy(form.get("compressGeometry")) {
            out.insert("compressGeometry".into(), json!(true));
        }
        if truthy(form.get("delight")) {
            out.insert("delight".into(), json!(true));
        }
        if !truthy(form.get("exportUv")) {
            out.insert("exportUv".into(), json!(false));
        }
    }
    out
}

fn starts_with_http(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// The single-picture (or prompt) create request the Studio sends, or why it would be refused.
pub fn build_create_request(form: &Map, may_choose: bool) -> Result<Map, Vec<String>> {
    let mut problems = parameter_problems(form, may_choose);
    let spec = derive_spec(form, false, may_choose);
    let image_url = string_or_empty(form.get("imageUrl")).trim().to_string();
    let prompt = string_or_empty(form.get("prompt")).trim().to_string();
    let has_image = !image_url.is_empty();
    let has_prompt = !prompt.is_empty();
    let from_prompt = truthy(form.get("imageFromPrompt")) && has_image && has_prompt;

    if has_image && has_prompt && !from_prompt {
        problems.push("Use either a prompt or an image, not both.".into());
    }
    if !has_image && !has_prompt {
        problems.push("Attach an image to generate from.".into());
    }
    if has_image {
        if !starts_with_http(&image_url) {
            problems.push("The image address must start with http:// or https://".into());
        }
        if js::length(&image_url) > MAX_IMAGE_URL {
            problems.push(format!("The image address is longer than {MAX_IMAGE_URL} characters."));
        }
    }

    let raw_count = string_or_empty(form.get("polygonCount"));
    let parsed_count = js::parse_number(&raw_count);
    let requested = (!raw_count.trim().is_empty() && js::is_integer(parsed_count) && problems.is_empty()).then_some(parsed_count);
    let face_count = if may_choose && capabilities_of(form.get("model")).is_some_and(|c| c.custom_face_count) { requested } else { None };

    if !problems.is_empty() {
        return Err(problems);
    }

    let title = string_or_empty(form.get("title")).trim().to_string();
    let mut input = Map::new();
    input.insert("spec".into(), spec.clone());
    if from_prompt {
        input.insert("imageUrl".into(), json!(image_url));
        input.insert("prompt".into(), json!(prompt));
        input.insert("imageFromPrompt".into(), json!(true));
    } else if has_image {
        input.insert("imageUrl".into(), json!(image_url));
    } else {
        input.insert("prompt".into(), json!(prompt));
    }
    if let Some(count) = face_count {
        input.insert("faceCount".into(), js::number_value(count));
    }
    input.extend(engine_fields(form, &spec));
    if !title.is_empty() {
        input.insert("title".into(), json!(title));
    }
    if truthy(form.get("controlMode")) {
        input.insert("advanceControl".into(), json!(true));
    }
    if let Some(model) = form.get("model") {
        input.insert("model".into(), model.clone());
    }
    input.insert("origin".into(), json!("studio"));
    Ok(input)
}
