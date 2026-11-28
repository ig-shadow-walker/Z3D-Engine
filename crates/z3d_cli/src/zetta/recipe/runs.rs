//! A run's copy of the recipe: the web editor's `forNewRun` / `withoutRunInput` and load
//! normalisation, and what the server copies for a run when it's sent no graph
//! (`withoutTextureInput`), as the SDK's `runs.ts` ports them.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::catalogue::is_seed;
use super::js;
use super::request::with_requests;
use super::rules::set_on_each_run;
use super::{Graph, Map, Node};

/// A step set on each run, with the input a run gives it taken out.
pub fn without_run_input(node: &Node) -> Node {
    if !set_on_each_run(&node.kind, node.settings.as_ref()) {
        return node.clone();
    }
    let mut out = node.clone();
    let mut settings = node.settings.clone().unwrap_or_default();
    match node.kind.as_str() {
        "ai_edit" => {
            settings.insert("prompt".into(), json!(""));
        }
        "texture" => {
            settings.insert("prompt".into(), json!(""));
            settings.insert("reference".into(), Value::Null);
            settings.insert("referenceViews".into(), json!({}));
        }
        "texture_multiview" => {
            settings.insert("referenceViews".into(), json!({}));
        }
        _ => return out,
    }
    out.settings = Some(settings);
    out
}

/// The recipe as a new run's copy: a step set on each run starts empty, so the run asks for its own input.
pub fn for_new_run(graph: &Graph) -> Graph {
    Graph { nodes: graph.nodes.iter().map(without_run_input).collect(), ..graph.clone() }
}

/// The graph the web editor sends for a new batch of draft runs (`withRequests(forNewRun(graph))`).
pub fn new_run_graph(graph: &Graph, allows_custom_face_count: bool) -> Graph {
    with_requests(&for_new_run(graph), allows_custom_face_count)
}

/// The graph new runs of a saved pipeline should copy: its requests rebuilt from its settings, and,
/// for draft runs, what is set on each run left empty. A run started straight away keeps what the
/// recipe holds (a texture description kept in it is used), as the server does.
pub fn run_graph_for(stored: &Graph, draft: bool, allows_custom_face_count: bool) -> Graph {
    if draft { new_run_graph(stored, allows_custom_face_count) } else { with_requests(stored, allows_custom_face_count) }
}

/// What the server copies for each new run when it's sent no graph: the pipeline as saved, and for
/// a draft its AI texturing emptied, so the run asks for its own description or pictures.
pub fn server_run_copy(stored: &Graph, draft: bool) -> Graph {
    if !draft {
        return stored.clone();
    }
    let mut out = stored.clone();
    for node in &mut out.nodes {
        if node.kind != "texture" && node.kind != "texture_multiview" {
            continue;
        }
        let mut request = node.request.clone().unwrap_or_default();
        for key in ["prompt", "referenceUploadKey", "referenceImageId", "referenceViews"] {
            request.remove(key);
        }
        node.request = Some(request);
        if let Some(settings) = &mut node.settings {
            settings.insert("prompt".into(), json!(""));
            settings.insert("reference".into(), Value::Null);
            settings.insert("referenceViews".into(), json!({}));
        }
    }
    out
}

/// A request as the engine reads it: no pictures of each side reads the same as an empty list.
fn engine_view(request: Option<&Map>) -> Map {
    let mut r = request.cloned().unwrap_or_default();
    if r.get("referenceViews").and_then(Value::as_array).is_some_and(Vec::is_empty) {
        r.remove("referenceViews");
    }
    r
}

/// The steps a run's graph would change. Starting runs with a `graph` saves it onto the pipeline
/// first, which an API key may not do (403 PIPELINE_EDIT_NOT_ALLOWED); so a graph is worth sending
/// only when what the engine reads (each step's kind and request, and the wires) differs from what
/// the server copies without one. Empty: send no graph. Seeds aren't compared: each run's seed
/// replaces the seed's request.
pub fn run_graph_changes(stored: &Graph, wanted: &Graph, draft: bool) -> Vec<String> {
    let server = server_run_copy(stored, draft);
    let mut changed = Vec::new();
    let theirs: HashMap<&str, &Node> = server.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let ours: HashMap<&str, &Node> = wanted.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    for node in &wanted.nodes {
        let other = theirs.get(node.id.as_str());
        let same_step = other.is_some_and(|o| o.kind == node.kind && o.label.as_deref().unwrap_or("") == node.label.as_deref().unwrap_or(""));
        let Some(other) = other.filter(|_| same_step) else {
            changed.push(node.id.clone());
            continue;
        };
        if is_seed(&node.kind) {
            continue;
        }
        if !js::maps_equal(&engine_view(node.request.as_ref()), &engine_view(other.request.as_ref())) {
            changed.push(node.id.clone());
        }
    }
    for node in &server.nodes {
        if !ours.contains_key(node.id.as_str()) {
            changed.push(node.id.clone());
        }
    }
    let wires = |g: &Graph| {
        let mut w: Vec<String> = g.edges.iter().map(super::Edge::wire).collect();
        w.sort();
        w
    };
    if wires(&server) != wires(wanted) {
        changed.push("(connections)".into());
    }
    changed
}

// The commands don't need it; it is kept, with its SDK test, so the port stays whole.
#[cfg(test)]
/// A saved graph as the web editor opens it: a generation fed views as its multi-view step, each
/// step's settings over the editor's defaults, no picture or model in the seed, no per-run input
/// kept, no wire into an input a step no longer has, and a bone naming the Studio doesn't offer
/// replaced by standard. Requests are rebuilt from the settings. Gives (graph, warnings).
pub fn normalize_graph(graph: &Graph, allows_custom_face_count: bool) -> (Graph, Vec<String>) {
    use super::catalogue::{input_port, is_node_kind};
    use super::rules::with_multi_view_steps;
    use super::settings::{RIG_SPEC_REPLACED_MESSAGE, default_settings, settings_with_defaults, with_known_rig_spec};
    let mut warnings = Vec::new();
    let converted = with_multi_view_steps(graph);
    for (node, before) in converted.nodes.iter().zip(&graph.nodes) {
        if node.kind != before.kind {
            warnings.push(format!("Step \"{}\": {} is now {}, the step for pictures of each side.", node.id, before.kind, node.kind));
        }
    }
    let nodes: Vec<Node> = converted
        .nodes
        .iter()
        .map(|node| {
            if !is_node_kind(&node.kind) {
                return node.clone();
            }
            if is_seed(&node.kind) {
                return Node { settings: Some(default_settings(&node.kind)), request: Some(Map::new()), ..node.clone() };
            }
            let (settings, replaced) = with_known_rig_spec(&node.kind, node.settings.as_ref());
            if replaced {
                warnings.push(format!("Step \"{}\": {RIG_SPEC_REPLACED_MESSAGE}", node.id));
            }
            without_run_input(&Node { settings: Some(settings_with_defaults(&node.kind, settings.as_ref())), ..node.clone() })
        })
        .collect();
    let edges = converted
        .edges
        .iter()
        .filter(|edge| {
            let target = converted.node(&edge.target);
            let keep = match target {
                Some(t) if is_node_kind(&t.kind) => input_port(&t.kind, &edge.target_handle).is_some_and(|p| !p.legacy),
                _ => true,
            };
            if !keep {
                warnings.push(format!("Step \"{}\": a wire into an input it no longer has (\"{}\") was dropped.", edge.target, edge.target_handle));
            }
            keep
        })
        .cloned()
        .collect();
    (with_requests(&Graph { nodes, edges, ..converted.clone() }, allows_custom_face_count), warnings)
}
