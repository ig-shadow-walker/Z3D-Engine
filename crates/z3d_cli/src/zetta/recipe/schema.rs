//! The recipe format, described (the SDK's `doc-schema.ts`): a JSON Schema an agent can be shown,
//! and four worked examples. The envelope is written out here; each kind's step is spelt from the
//! catalogue, so a setting added there is described here too and the two can't disagree.

use serde_json::{Map as JsonMap, Value, json};

use super::catalogue::{self, ALL_NODE_KINDS, KindSpec, SettingSpec, SettingType};
use super::data::Data;
use super::{MAX_STEPS, VIEW_TYPES};

fn choices_text(spec: &SettingSpec) -> String {
    let described: Vec<String> = spec
        .choices
        .iter()
        .filter(|c| !c.retired && (c.description.is_some() || c.label != c.value))
        .map(|c| format!("{} — {}{}", c.value, c.label, c.description.map(|d| format!(": {d}")).unwrap_or_default()))
        .collect();
    if described.is_empty() { String::new() } else { format!(" Values: {}.", described.join("; ")) }
}

fn setting_schema(spec: &SettingSpec) -> Value {
    let description = format!("{}{}{}", spec.description, choices_text(spec), if spec.nullable { " null: not chosen." } else { "" });
    let offered: Vec<Value> = spec.choices.iter().filter(|c| !c.retired).map(|c| json!(c.value)).collect();
    let mut schema = match spec.kind {
        SettingType::Boolean => json!({ "type": "boolean", "description": description }),
        SettingType::String | SettingType::Text => {
            let mut s = json!({ "type": if spec.nullable { json!(["string", "null"]) } else { json!("string") }, "description": description });
            if let Some(n) = spec.max_length {
                s["maxLength"] = json!(n);
            }
            s
        }
        SettingType::Integer => {
            let mut s = json!({ "type": "integer", "description": description });
            if let Some(n) = spec.min {
                s["minimum"] = json!(n);
            }
            if let Some(n) = spec.max {
                s["maximum"] = json!(n);
            }
            s
        }
        SettingType::Enum => {
            let mut values = offered;
            if spec.nullable {
                values.push(Value::Null);
            }
            json!({ "enum": values, "description": description })
        }
        SettingType::EnumList => json!({ "type": "array", "items": { "enum": offered }, "uniqueItems": true, "description": description }),
        SettingType::StringList => {
            let mut items = json!({ "type": "string" });
            if let Some(n) = spec.max_length {
                items["maxLength"] = json!(n);
            }
            let mut s = json!({ "type": "array", "items": items, "description": description });
            if let Some(n) = spec.max_items {
                s["maxItems"] = json!(n);
            }
            s
        }
        SettingType::Picture => {
            let mut options = vec![json!({ "$ref": "#/$defs/picture" })];
            if spec.nullable {
                options.push(json!({ "type": "null" }));
            }
            // A picture's default is never written: it has none.
            return json!({ "anyOf": options, "description": description });
        }
        SettingType::ViewSet => json!({ "$ref": "#/$defs/viewSet", "description": description }),
    };
    if let Some(d) = &spec.default {
        schema["default"] = d.clone();
    }
    schema
}

fn step_schema(spec: &KindSpec) -> Value {
    let mut properties = JsonMap::new();
    properties.insert("kind".into(), json!({ "const": spec.kind }));
    if !spec.inputs.is_empty() {
        properties.insert("from".into(), json!({ "$ref": "#/$defs/from" }));
    }
    properties.insert("label".into(), json!({ "type": "string", "maxLength": 80, "description": "A name shown on the canvas." }));
    properties.insert("settings".into(), json!({ "type": "object", "description": "Raw editor settings, applied as they are after the friendly ones. Rarely needed." }));
    properties.insert("request".into(), json!({ "type": "object", "description": "A raw API request used as it is instead of one built from the settings. Rarely needed." }));
    for s in &spec.settings {
        properties.insert(s.name.into(), setting_schema(s));
    }
    let mut outputs: Vec<String> = spec.outputs.iter().map(|o| format!("{} ({}{})", o.handle, o.kind, o.description.map(|d| format!(": {d}")).unwrap_or_default())).collect();
    if let Some((prefix, kind, description)) = spec.dynamic_outputs {
        outputs.push(format!("{prefix}<key> ({kind}: {description})"));
    }
    let inputs: Vec<String> = spec.inputs.iter().filter(|i| !i.legacy).map(|i| format!("{} takes {}", i.handle, i.accepts.join(" or "))).collect();
    let mut description = spec.description.clone();
    if !inputs.is_empty() {
        description.push_str(&format!(" Input: {}.", inputs.join("; ")));
    }
    description.push_str(&format!(" Outputs: {}.", outputs.join("; ")));
    if spec.run_input.0 != "none" {
        description.push_str(&format!(" Per run: {}", spec.run_input.1));
    }
    if spec.legacy {
        description.push_str(" Legacy: still runs, no longer offered — prefer the offered kinds.");
    }
    let mut schema = json!({
        "type": "object",
        "title": spec.label,
        "description": description,
        "required": if spec.inputs.iter().any(|i| i.required) { json!(["kind", "from"]) } else { json!(["kind"]) },
        "properties": properties,
        "additionalProperties": false,
    });
    if spec.legacy {
        schema["deprecated"] = json!(true);
    }
    schema
}

/// A JSON Schema (draft 2020-12) of the friendly recipe.
pub fn json_schema() -> Value {
    let mut defs = JsonMap::new();
    defs.insert(
        "stepRef".into(),
        json!({
            "type": "string",
            "pattern": "^[A-Za-z0-9_-]{1,64}(\\.(out|character|each|part:[^.]+))?$",
            "description": "A step id (\"photo\"), or \"<id>.<output>\" for a step with several outputs: \"iso.character\", \"iso.each\", \"iso.part:sword\".",
        }),
    );
    defs.insert(
        "from".into(),
        json!({
            "description": "The step this one follows: a step reference for its main input, a list for its inputs in order, or an object by input name.",
            "anyOf": [
                { "$ref": "#/$defs/stepRef" },
                { "type": "array", "items": { "$ref": "#/$defs/stepRef" }, "minItems": 1 },
                { "type": "object", "additionalProperties": { "anyOf": [{ "$ref": "#/$defs/stepRef" }, { "type": "array", "items": { "$ref": "#/$defs/stepRef" } }] } },
            ],
        }),
    );
    defs.insert("position".into(), json!({ "type": "object", "required": ["x", "y"], "properties": { "x": { "type": "number" }, "y": { "type": "number" } }, "additionalProperties": false }));
    defs.insert(
        "picture".into(),
        json!({
            "description": "A picture: an upload (the key the upload relay returned) or a picture from the Image library.",
            "oneOf": [
                { "type": "object", "required": ["uploadKey"], "properties": { "uploadKey": { "type": "string", "minLength": 1 }, "name": { "type": "string" } }, "additionalProperties": false },
                { "type": "object", "required": ["gen2dPostId"], "properties": { "gen2dPostId": { "type": "integer", "minimum": 1 }, "name": { "type": "string" } }, "additionalProperties": false },
            ],
        }),
    );
    let sides: JsonMap<String, Value> = VIEW_TYPES.iter().map(|s| ((*s).to_string(), json!({ "$ref": "#/$defs/picture" }))).collect();
    defs.insert("viewSet".into(), json!({ "description": "Pictures of each side, the front at least. Empty ({}) means none given.", "type": "object", "properties": sides, "additionalProperties": false }));
    defs.insert("step".into(), json!({ "description": "One step. `kind` decides which settings it takes.", "oneOf": ALL_NODE_KINDS.iter().map(|k| json!({ "$ref": format!("#/$defs/{k}") })).collect::<Vec<_>>() }));
    for kind in ALL_NODE_KINDS {
        if let Some(spec) = catalogue::spec(kind) {
            defs.insert(kind.into(), step_schema(spec));
        }
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Zetta 3D pipeline",
        "description": "A 3D pipeline: steps keyed by id, each a Studio tool, wired from ONE seed step (seed_picture, seed_model or seed_views). Each step names the step it follows in `from`. Settings are written inline; anything left out keeps the Studio default. The pipeline keeps no seed asset: each run is given its picture, its model, or its pictures of each side. Typical chains: seed_picture → remove_background → generate_3d → retopology → rigging; seed_picture → isolate_parts → (character) draw_views → generate_3d_multiview and (each) generate_smart_3d; seed_views → generate_smart_3d_multiview → texture_multiview (views from the seed); seed_model → retopology → smart_uv → texture. One picture goes to generate_3d / generate_smart_3d; pictures of each side (seed_views, draw_views) only to the *_multiview steps.",
        "type": "object",
        "required": ["steps"],
        "additionalProperties": false,
        "properties": {
            "version": { "const": 1, "description": "The document format version." },
            "title": { "type": "string", "maxLength": 200, "description": "The pipeline’s name." },
            "steps": {
                "type": "object",
                "minProperties": 1,
                "maxProperties": MAX_STEPS,
                "description": "The steps, keyed by id (letters, digits, \"_\" and \"-\"). Exactly one is a seed.",
                "propertyNames": { "pattern": "^[A-Za-z0-9_-]{1,64}$" },
                "additionalProperties": { "$ref": "#/$defs/step" },
            },
            "layout": { "type": "object", "description": "Optional canvas positions by step id; steps not listed are laid out left to right.", "additionalProperties": { "$ref": "#/$defs/position" } },
        },
        "$defs": defs,
    })
}

/// A worked example: (name, description, recipe as YAML).
const EXAMPLES: [(&str, &str, &str); 4] = [
    (
        "picture-to-rigged-character",
        "A character picture, cut out, made into a textured model on Zetta N2.5, rebuilt at a clean 10,000 polygons and rigged as a humanoid FBX.",
        "version: 1
title: Picture to rigged character
steps:
  photo: { kind: seed_picture }
  clean: { kind: remove_background, from: photo }
  model: { kind: generate_3d, from: clean, engine: n25, quality: high, output: textured, removeBackground: false }
  topo: { kind: retopology, from: model, engine: r1, faces: 10000 }
  rig: { kind: rigging, from: topo, rigType: biped, rigSpec: standard, format: fbx }
",
    ),
    (
        "character-and-props",
        "A character holding props, split apart: the character (A-posed, hands empty) drawn from three sides, made into one multi-view model and rigged for Mixamo; every prop made on its own as a clean low-poly model with a fresh UV layout.",
        "version: 1
title: Character and props
steps:
  photo: { kind: seed_picture }
  split: { kind: isolate_parts, from: photo, sensitivity: low, pose: a, maxParts: 4 }
  views: { kind: draw_views, from: split.character }
  hero: { kind: generate_3d_multiview, from: views, engine: n25, quality: high }
  heroRig: { kind: rigging, from: hero, rigType: biped, rigSpec: mixamo, format: fbx }
  props: { kind: generate_smart_3d, from: split.each, engine: np15, polygonCount: 8000 }
  propsUv: { kind: smart_uv, from: props }
",
    ),
    (
        "remesh-and-retexture",
        "A model from the library rebuilt in quads, given a new UV layout, then retextured in detail — each run describes the texture it wants.",
        "version: 1
title: Remesh and retexture
steps:
  source: { kind: seed_model }
  topo: { kind: retopology, from: source, engine: r1, faces: 8000, polygonType: quad }
  uv: { kind: smart_uv, from: topo }
  paint: { kind: texture, from: uv, tier: detailed }
",
    ),
    (
        "product-from-photos-of-each-side",
        "Each run gives photos of a product from each side (front required; back, left, right as you have them): one clean multi-view model on Zetta Np1.5, retextured in detail from the same photos, with a fresh UV layout.",
        "version: 1
title: Product from photos of each side
steps:
  photos: { kind: seed_views }
  model: { kind: generate_smart_3d_multiview, from: photos, engine: np15, polygonCount: 12000 }
  paint: { kind: texture_multiview, from: { in: model, views: photos }, tier: detailed }
  uv: { kind: smart_uv, from: paint }
",
    ),
];

/// The four examples, each one that compiles and validates: (name, description, recipe).
pub fn examples() -> Vec<(&'static str, &'static str, Data)> {
    EXAMPLES.iter().map(|(name, description, yaml)| (*name, *description, Data::from_yaml(yaml).expect("an example recipe"))).collect()
}
