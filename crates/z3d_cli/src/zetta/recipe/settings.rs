//! A step's settings: the editor's defaults for each kind, and the conversion between the recipe's
//! friendly values and the raw values the graph stores (the SDK's `settings.ts`). Messages never
//! repeat a refused value: a value this version doesn't know could be anything.

use serde_json::{Value, json};

use super::catalogue::{self, Choice, SettingSpec, SettingType};
use super::js;
use super::{Map, VIEW_TYPES, form, tools};

/// The settings a new step of this kind opens on (the editor's `defaultSettings`).
pub fn default_settings(kind: &str) -> Map {
    match kind {
        "seed_picture" => obj(json!({ "source": null })),
        "ai_edit" => obj(json!({ "prompt": "", "model": null, "for3D": true })),
        "draw_views" => obj(json!({ "views": ["back", "left", "right"] })),
        "isolate_parts" => tools::isolate_defaults(),
        // A spread, not a patch: the count stays the form's 200,000, which reads as a custom count on
        // Zetta N2.5, exactly as a new node in the web editor does.
        "generate_3d" | "generate_3d_multiview" => {
            let mut f = form::default_form();
            f.insert("model".into(), json!("n25"));
            f
        }
        "generate_smart_3d" | "generate_smart_3d_multiview" => form::apply_form_patch(&form::default_form(), &obj(json!({ "model": "np1" }))),
        "generate_splat" => {
            let mut s = tools::splat_defaults();
            s.insert("title".into(), json!(""));
            s
        }
        "retopology" => tools::retopology_defaults(),
        "segmentation" => tools::segment_defaults(),
        "smart_segmentation" => {
            let mut s = tools::segment_defaults();
            s.insert("mode".into(), json!("smart"));
            s
        }
        "texture" => {
            let mut s = tools::texture_defaults();
            s.insert("prompt".into(), json!(""));
            s
        }
        "texture_multiview" => {
            let mut s = tools::texture_defaults();
            s.insert("prompt".into(), json!(""));
            s.insert("referenceViews".into(), json!({}));
            s
        }
        "smart_uv" => tools::smart_uv_defaults(),
        "rigging" => tools::auto_rig_defaults(),
        "export" => obj(json!({ "format": "glb" })),
        _ => Map::new(),
    }
}

fn obj(v: Value) -> Map {
    v.as_object().cloned().unwrap_or_default()
}

/// The four generate steps, which share the Studio's Generate form.
pub fn is_generate_kind(kind: &str) -> bool {
    matches!(kind, "generate_3d" | "generate_smart_3d" | "generate_3d_multiview" | "generate_smart_3d_multiview")
}

/// Settings that name only what they change, over the editor's defaults (how the editor opens a
/// graph the in-app agent drafted). The generate form goes through `apply_form_patch`, so a named
/// engine settles its coupled options as picking it does.
pub fn settings_with_defaults(kind: &str, settings: Option<&Map>) -> Map {
    let defaults = default_settings(kind);
    let Some(settings) = settings else { return defaults };
    if is_generate_kind(kind) {
        return form::apply_form_patch(&defaults, settings);
    }
    js::spread(&defaults, settings)
}

/// A step's settings as its request builder reads them: the defaults under whatever it holds.
pub fn effective_settings(kind: &str, settings: Option<&Map>) -> Map {
    match settings {
        Some(s) => js::spread(&default_settings(kind), s),
        None => default_settings(kind),
    }
}

/* ---------------------------------------------------------------- friendly <-> raw values */

fn choice_for<'a>(spec: &'a SettingSpec, value: &str) -> Option<&'a Choice> {
    let wanted = value.to_lowercase();
    spec.choices.iter().find(|c| c.value.to_lowercase() == wanted || c.stored().to_lowercase() == wanted || c.aliases.iter().any(|a| a.to_lowercase() == wanted))
}

fn choice_for_raw<'a>(spec: &'a SettingSpec, raw: &Value) -> Option<&'a Choice> {
    let raw = raw.as_str()?;
    spec.choices.iter().find(|c| c.stored() == raw)
}

/// The friendly values a choice setting offers (a retired engine is still read, but not offered).
pub fn choice_values(spec: &SettingSpec) -> Vec<&'static str> {
    spec.choices.iter().filter(|c| !c.retired).map(|c| c.value).collect()
}

/// A picture given in a recipe or on the command line, as the graph stores it, or None.
fn picture_value(value: &Value, extra: &[&str]) -> Option<Value> {
    let record = value.as_object()?;
    let allowed = |key: &str, own: &str| key == own || key == "name" || extra.contains(&key);
    let name = record.get("name");
    if name.is_some_and(|n| !n.is_string()) {
        return None;
    }
    let with_name = |mut v: Value| {
        if let Some(n) = name {
            v["name"] = n.clone();
        }
        v
    };
    if let Some(key) = record.get("uploadKey").and_then(Value::as_str).filter(|k| !k.is_empty()) {
        return record.keys().all(|k| allowed(k, "uploadKey")).then(|| with_name(json!({ "uploadKey": key })));
    }
    if let Some(id) = js::int_of(record.get("gen2dPostId")).filter(|id| *id > 0)
        && record.get("gen2dPostId").is_some_and(Value::is_number)
    {
        return record.keys().all(|k| allowed(k, "gen2dPostId")).then(|| with_name(json!({ "gen2dPostId": id })));
    }
    None
}

/// Pictures of each side as the editor stores them (`{ front: { uploadKey, name? }, back: … }`):
/// known sides only, each a picture, the front required unless the set is empty.
fn view_set_value(spec: &SettingSpec, value: &Value, stored: bool) -> Result<Value, String> {
    let shape = format!("{} is {{ front: picture, back?, left?, right? }} — each {{ uploadKey, name? }} or {{ gen2dPostId }} — with a front.", spec.name);
    let Some(record) = value.as_object() else { return Err(shape) };
    let mut out = Map::new();
    for (side, picture) in record {
        if !VIEW_TYPES.contains(&side.as_str()) {
            return Err(format!("{} names sides {} only.", spec.name, VIEW_TYPES.join(", ")));
        }
        // The editor keeps a preview next to each picture; it's never sent, nor written in a recipe.
        let extra: &[&str] = if stored { &["thumbnail"] } else { &[] };
        let Some(parsed) = picture_value(picture, extra) else { return Err(shape) };
        out.insert(side.clone(), parsed);
    }
    if !out.is_empty() && !out.contains_key("front") {
        return Err(format!("{} needs a front picture.", spec.name));
    }
    Ok(Value::Object(out))
}

/// A friendly value as the graph stores it, or why it isn't one this setting takes.
pub fn to_raw_value(spec: &SettingSpec, value: &Value) -> Result<Value, String> {
    if value.is_null() {
        return if spec.nullable { Ok(Value::Null) } else { Err(format!("{} cannot be null.", spec.name)) };
    }
    let name = spec.name;
    match spec.kind {
        SettingType::Boolean => value.as_bool().map(Value::Bool).ok_or(format!("{name} must be true or false.")),
        SettingType::String | SettingType::Text => {
            let Some(text) = value.as_str() else { return Err(format!("{name} must be a string.")) };
            if spec.max_length.is_some_and(|max| js::length(text) > max) {
                return Err(format!("{name} is longer than {} characters.", spec.max_length.unwrap_or(0)));
            }
            Ok(value.clone())
        }
        SettingType::Integer => {
            let Some(n) = js::int_of(Some(value)) else { return Err(format!("{name} must be a whole number.")) };
            if spec.min.is_some_and(|m| n < m) || spec.max.is_some_and(|m| n > m) {
                let range = match spec.max {
                    Some(max) => format!("between {} and {max}", spec.min.unwrap_or(0)),
                    None => format!("at least {}", spec.min.unwrap_or(0)),
                };
                return Err(format!("{name} must be {range}."));
            }
            Ok(if spec.raw_as_string { json!(n.to_string()) } else { json!(n) })
        }
        SettingType::Enum => {
            let found = value.as_str().and_then(|v| choice_for(spec, v));
            found.map(|c| json!(c.stored())).ok_or_else(|| format!("{name} must be one of: {}.", choice_values(spec).join(", ")))
        }
        SettingType::EnumList => {
            let wrong = || format!("{name} must be a list of: {}.", choice_values(spec).join(", "));
            let Some(items) = value.as_array() else { return Err(wrong()) };
            let mut raw: Vec<&str> = Vec::new();
            for item in items {
                let Some(c) = item.as_str().and_then(|v| choice_for(spec, v)) else { return Err(wrong()) };
                if !raw.contains(&c.stored()) {
                    raw.push(c.stored());
                }
            }
            Ok(json!(raw))
        }
        SettingType::StringList => {
            let Some(items) = value.as_array().filter(|a| a.iter().all(Value::is_string)) else { return Err(format!("{name} must be a list of strings.")) };
            if let Some(max) = spec.max_items.filter(|m| items.len() > *m) {
                return Err(format!("{name} holds at most {max} entries."));
            }
            if let Some(max) = spec.max_length.filter(|m| items.iter().any(|i| js::length(i.as_str().unwrap_or("")) > *m)) {
                return Err(format!("Each of {name} is at most {max} characters."));
            }
            Ok(value.clone())
        }
        SettingType::Picture => picture_value(value, &[]).ok_or(format!("{name} must be {{ uploadKey, name? }} or {{ gen2dPostId }}.")),
        SettingType::ViewSet => view_set_value(spec, value, false),
    }
}

/// A stored value as the recipe writes it, or None when it isn't one this setting knows.
pub fn to_friendly_value(spec: &SettingSpec, raw: &Value) -> Option<Value> {
    if raw.is_null() {
        return spec.nullable.then_some(Value::Null);
    }
    match spec.kind {
        SettingType::Boolean => raw.is_boolean().then(|| raw.clone()),
        SettingType::String | SettingType::Text => raw.is_string().then(|| raw.clone()),
        SettingType::Integer => {
            if spec.raw_as_string {
                // Only a plain whole number written as one: '9000', not '1e4', ' 9000' or ''.
                let text = raw.as_str()?;
                let parsed = js::parse_number(text);
                return (js::is_integer(parsed) && js::number_string(parsed) == text).then(|| js::number_value(parsed));
            }
            js::int_of(Some(raw)).filter(|_| raw.is_number()).map(|n| json!(n))
        }
        SettingType::Enum => choice_for_raw(spec, raw).map(|c| json!(c.value)),
        SettingType::EnumList => {
            let items = raw.as_array()?;
            let mut values = Vec::new();
            for item in items {
                values.push(json!(choice_for_raw(spec, item)?.value));
            }
            Some(Value::Array(values))
        }
        SettingType::StringList => raw.as_array().filter(|a| a.iter().all(Value::is_string)).map(|_| raw.clone()),
        SettingType::Picture => {
            let record = raw.as_object()?;
            let name = record.get("name").filter(|n| n.is_string());
            let mut v = match record.get("uploadKey").and_then(Value::as_str).filter(|k| !k.is_empty()) {
                Some(key) => json!({ "uploadKey": key }),
                None => json!({ "gen2dPostId": record.get("gen2dPostId").filter(|i| i.is_number())? }),
            };
            if let Some(n) = name {
                v["name"] = n.clone();
            }
            Some(v)
        }
        SettingType::ViewSet => view_set_value(spec, raw, true).ok(),
    }
}

/* -------------------------------------------------------------------- loaded settings */

pub const RIG_SPEC_REPLACED_MESSAGE: &str = "Unknown bone-naming value replaced with standard.";

/// A warning about a loaded setting: (code, friendly field, message).
pub struct SettingNote {
    pub code: &'static str,
    pub field: &'static str,
    pub message: String,
}

/// Whether each stored value is one the setting knows.
pub fn setting_notes(kind: &str, settings: Option<&Map>) -> Vec<SettingNote> {
    let (Some(spec), Some(settings)) = (catalogue::spec(kind), settings) else { return Vec::new() };
    let mut notes = Vec::new();
    for s in &spec.settings {
        let Some(raw) = settings.get(s.key) else { continue };
        if kind == "rigging" && s.key == "spec" {
            if !tools::is_known_rig_spec(Some(raw)) {
                notes.push(SettingNote { code: "RIG_SPEC_REPLACED", field: s.name, message: RIG_SPEC_REPLACED_MESSAGE.into() });
            }
            continue;
        }
        if to_friendly_value(s, raw).is_none() && !(s.raw_as_string && raw.is_string()) {
            notes.push(SettingNote { code: "UNKNOWN_VALUE", field: s.name, message: format!("{} holds a value this version does not know; it is kept as it is.", s.name) });
        }
    }
    notes
}

/// Settings with a bone naming the Studio doesn't offer replaced by `standard`: (settings, replaced).
pub fn with_known_rig_spec(kind: &str, settings: Option<&Map>) -> (Option<Map>, bool) {
    match settings {
        Some(s) if kind == "rigging" && s.contains_key("spec") && !tools::is_known_rig_spec(s.get("spec")) => {
            let mut s = s.clone();
            s.insert("spec".into(), json!(tools::DEFAULT_RIG_SPEC));
            (Some(s), true)
        }
        other => (other.cloned(), false),
    }
}

/// A raw rigging request with a bone naming the Studio doesn't offer taken out (no `rigSpec` is
/// `standard`): (request, replaced).
pub fn with_known_rig_spec_request(kind: &str, request: Option<&Map>) -> (Option<Map>, bool) {
    match request {
        Some(r) if kind == "rigging" && r.contains_key("rigSpec") && !tools::is_known_rig_spec(r.get("rigSpec")) => {
            let mut r = r.clone();
            r.remove("rigSpec");
            (Some(r), true)
        }
        other => (other.cloned(), false),
    }
}
