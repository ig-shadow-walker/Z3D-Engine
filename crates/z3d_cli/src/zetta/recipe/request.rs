//! What each step sends: the web editor's `requestFor` / `withRequests` / `nodeProblems`
//! (`node-config.ts`), as the SDK's `request.ts` ports them. A step keeps the form's value in
//! `settings` and the request that form builds in `request`, built here by the Studio's own rules.
//! The server reads only `request`, adding the inputs that arrive along the connections.

use serde_json::{Value, json};

use super::js::{self, str_of, truthy};
use super::settings::effective_settings;
use super::tools::{self, PostProcess, post_process_body};
use super::{Graph, Map, VIEW_TYPES, catalogue, form};

/// What a step's request depends on beyond its settings.
#[derive(Clone, Copy, Debug)]
pub struct Context<'a> {
    /// What arrives on the step's main input. Views make a generation multi-view.
    pub incoming: Option<&'a str>,
    /// Whether the account may choose a polygon count. False sends no count and no custom-count
    /// extra (as the editor does for plans without it).
    pub allows_custom_face_count: bool,
}

impl Default for Context<'_> {
    fn default() -> Self {
        Context { incoming: None, allows_custom_face_count: true }
    }
}

/// A picture address the generation builder accepts; the server puts the real picture in its place.
pub const INPUT_PLACEHOLDER: &str = "https://pipeline.input/picture.png";

fn generate_request(settings: &Map, ctx: Context) -> Map {
    let mut f = settings.clone();
    f.insert("imageUrl".into(), json!(INPUT_PLACEHOLDER));
    f.insert("prompt".into(), json!(""));
    f.insert("imageFromPrompt".into(), json!(false));
    let Ok(mut body) = form::build_create_request(&f, ctx.allows_custom_face_count) else {
        let mut only = Map::new();
        if let Some(model) = settings.get("model") {
            only.insert("model".into(), model.clone());
        }
        return only;
    };
    for key in ["imageUrl", "prompt", "imageFromPrompt", "origin"] {
        body.remove(key);
    }
    if ctx.incoming == Some("views") {
        body.insert("spec".into(), form::derive_spec(settings, true, ctx.allows_custom_face_count));
    }
    body.insert("removeBackground".into(), json!(settings.get("removeBackground") == Some(&json!(true))));
    body
}

/// A multi-view set as the server reads it (the editor's `viewsRequest`): each given side once, in
/// the slots' order, with its upload key or library picture, and its name.
pub fn views_request(set: Option<&Value>) -> Value {
    let empty = Map::new();
    let set = set.and_then(Value::as_object).unwrap_or(&empty);
    let mut out = Vec::new();
    for side in VIEW_TYPES {
        let Some(view) = set.get(side).and_then(Value::as_object) else { continue };
        let name = view.get("name").and_then(Value::as_str).filter(|n| !n.is_empty());
        let mut entry = if let Some(key) = view.get("uploadKey").and_then(Value::as_str).filter(|k| !k.is_empty()) {
            json!({ "viewType": side, "uploadKey": key })
        } else if let Some(id) = view.get("gen2dPostId").filter(|i| i.is_number()) {
            json!({ "viewType": side, "gen2dPostId": id })
        } else {
            continue;
        };
        if let Some(n) = name {
            entry["name"] = json!(n);
        }
        out.push(entry);
    }
    Value::Array(out)
}

/// The request a step's settings build. Never fails: a form the Studio would refuse gives the engine
/// alone, and `node_problems` says why. Settings missing a field read the editor's default for it.
pub fn request_for(kind: &str, settings: Option<&Map>, ctx: Context) -> Map {
    let s = effective_settings(kind, settings);
    match kind {
        // The seed is chosen for each run, never kept in the pipeline.
        "seed_picture" | "seed_model" | "seed_views" | "remove_background" => Map::new(),
        "ai_edit" => {
            let mut r = Map::new();
            r.insert("prompt".into(), json!(str_of(s.get("prompt")).unwrap_or("")));
            r.insert("for3D".into(), json!(s.get("for3D") != Some(&json!(false))));
            if truthy(s.get("model")) {
                r.insert("model".into(), s["model"].clone());
            }
            r
        }
        "draw_views" => {
            let views = s.get("views").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!(["back", "left", "right"]));
            json_map(json!({ "views": views }))
        }
        "isolate_parts" => {
            let v = js::spread(&tools::isolate_defaults(), &s);
            let mut r = Map::new();
            for key in ["identify", "sensitivity", "maxParts", "pose", "extraParts"] {
                if let Some(x) = v.get(key) {
                    r.insert(key.into(), x.clone());
                }
            }
            if truthy(v.get("model")) {
                r.insert("model".into(), v["model"].clone());
            }
            r
        }
        "generate_3d" | "generate_smart_3d" => generate_request(&s, ctx),
        // Pictures of each side, always: built as the Studio's Multi-View to 3D builds them.
        "generate_3d_multiview" | "generate_smart_3d_multiview" => generate_request(&s, Context { incoming: Some("views"), ..ctx }),
        "generate_splat" => {
            let (model, remove_background) = tools::splat_request(&s);
            let title = str_of(s.get("title")).map(str::trim).unwrap_or("");
            let mut r = json_map(json!({ "spec": { "generation": { "base": tools::SPLAT_BASE, "modifiers": [] } }, "removeBackground": remove_background }));
            if let Some(m) = model {
                r.insert("model".into(), m);
            }
            if !title.is_empty() {
                r.insert("title".into(), json!(title));
            }
            r
        }
        "retopology" => post_process_body(&tools::retopology_request(&s)),
        "segmentation" | "smart_segmentation" => post_process_body(&tools::segment_request(&s)),
        "texture" => {
            let reference = s.get("reference");
            let prompt = str_of(s.get("prompt")).map(str::trim).unwrap_or("");
            // A picture replaces the description, as in the Studio: sending both is refused.
            let input = PostProcess { prompt: (!prompt.is_empty() && !truthy(reference)).then(|| prompt.to_string()), ..tools::texture_request(&s) };
            let mut r = post_process_body(&input);
            // Read by the pipeline, never sent to the 3D API: the step's own reference, and its cut-out.
            let reference = reference.and_then(Value::as_object);
            if let Some(key) = reference.and_then(|r| r.get("uploadKey")).filter(|k| truthy(Some(k))) {
                r.insert("referenceUploadKey".into(), key.clone());
            }
            if let Some(id) = reference.and_then(|r| r.get("gen2dPostId")).filter(|i| i.is_number()) {
                r.insert("referenceImageId".into(), id.clone());
            }
            r.insert("removeReferenceBackground".into(), json!(s.get("removeBg") != Some(&json!(false))));
            r
        }
        // Pictures of each side in place of a description or one picture; views wired in win, on the server.
        "texture_multiview" => {
            let mut r = post_process_body(&tools::texture_request(&s));
            r.insert("referenceViews".into(), views_request(s.get("referenceViews")));
            r.insert("removeReferenceBackground".into(), json!(s.get("removeBg") != Some(&json!(false))));
            r
        }
        "smart_uv" => post_process_body(&tools::smart_uv_request(&s)),
        "rigging" => post_process_body(&tools::auto_rig_request(&s)),
        "export" => {
            let format = s.get("format").filter(|f| !f.is_null()).cloned().unwrap_or_else(|| json!("glb"));
            json_map(json!({ "format": format }))
        }
        _ => Map::new(),
    }
}

fn json_map(v: Value) -> Map {
    v.as_object().cloned().unwrap_or_default()
}

/// What arrives on a step's main input, if it's connected.
pub fn incoming_type(graph: &Graph, node_id: &str) -> Option<&'static str> {
    let edge = graph.edges.iter().find(|e| e.target == node_id && e.target_handle == "in")?;
    let source = graph.node(&edge.source)?;
    catalogue::output_type(&source.kind, &edge.source_handle)
}

/// Every step's request rebuilt from its settings: what the editor does before saving, pricing or
/// starting a run. A step with no settings keeps the request it has (a graph written against the
/// raw API).
pub fn with_requests(graph: &Graph, allows_custom_face_count: bool) -> Graph {
    let mut out = graph.clone();
    for node in &mut out.nodes {
        if let Some(settings) = &node.settings {
            let ctx = Context { incoming: incoming_type(graph, &node.id), allows_custom_face_count };
            // A kind this version doesn't know builds an empty request, as the SDK's does.
            node.request = Some(request_for(&node.kind, Some(settings), ctx));
        }
    }
    out
}

/// What the Studio's form would refuse: (friendly field, message).
pub fn node_problems(kind: &str, settings: Option<&Map>, ctx: Context) -> Vec<(&'static str, String)> {
    let s = effective_settings(kind, settings);
    if kind == "retopology" {
        if !tools::retopology_out_of_range(&s) {
            return Vec::new();
        }
        let (min, max) = tools::retopology_bounds(s.get("polygonType"));
        return vec![("faces", format!("The polygon count must be between {} and {}.", js::format_count(min as f64), js::format_count(max as f64)))];
    }
    if !matches!(kind, "generate_3d" | "generate_smart_3d") && !catalogue::is_multi_view_generate(kind) {
        return Vec::new();
    }
    let mut f = s;
    f.insert("imageUrl".into(), json!(INPUT_PLACEHOLDER));
    f.insert("prompt".into(), json!(""));
    f.insert("imageFromPrompt".into(), json!(false));
    match form::build_create_request(&f, ctx.allows_custom_face_count) {
        Ok(_) => Vec::new(),
        Err(problems) => problems.into_iter().map(|m| ("polygonCount", m)).collect(),
    }
}
