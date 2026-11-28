//! The graph's rules: what may connect, what stops a graph from running, what a run asks for, and
//! what may go wrong once it runs. The SDK's `rules.ts` (itself the backend's `graphProblems` /
//! `runInputProblems` / `parseGraph` merged with the web editor's copies), so nothing the server
//! would refuse is missed and nothing the editor allows is refused.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::Value;

use super::catalogue::{self, input_port, is_node_kind, is_seed, output_type};
use super::js;
use super::request::{Context, incoming_type, node_problems, with_requests};
use super::settings::{effective_settings, setting_notes, with_known_rig_spec_request};
use super::tools::SMART_UV_MAX_TRIANGLES;
use super::{Edge, GRAPH_VERSION, Graph, MAX_BATCH_SEEDS, MAX_LABEL, MAX_NODE_ID, MAX_STEPS, Map, Node, Problem, VIEW_TYPES};

/// Node ids in an order where every node comes after the one feeding it. None when there's a loop.
pub fn topological_order(graph: &Graph) -> Option<Vec<String>> {
    let mut incoming: HashMap<&str, usize> = graph.nodes.iter().map(|n| (n.id.as_str(), 0)).collect();
    for e in &graph.edges {
        if let Some(n) = incoming.get_mut(e.target.as_str()) {
            *n += 1;
        }
    }
    let mut queue: VecDeque<String> = graph.nodes.iter().filter(|n| incoming.get(n.id.as_str()) == Some(&0)).map(|n| n.id.clone()).collect();
    let mut order = Vec::new();
    while let Some(id) = queue.pop_front() {
        for e in graph.edges.iter().filter(|e| e.source == id) {
            if let Some(n) = incoming.get_mut(e.target.as_str()) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    queue.push_back(e.target.clone());
                }
            }
        }
        order.push(id);
    }
    (order.len() == graph.nodes.len()).then_some(order)
}

// The commands don't need it; it is kept, with its SDK test, so the port stays whole.
#[cfg(test)]
/// Where each step comes in a run, 1 first, the seed uncounted. A loop falls back to node order.
pub fn step_positions(graph: &Graph) -> Vec<(String, usize)> {
    let order = topological_order(graph).unwrap_or_else(|| graph.nodes.iter().map(|n| n.id.clone()).collect());
    order.into_iter().filter(|id| graph.node(id).is_some_and(|n| !(is_node_kind(&n.kind) && is_seed(&n.kind)))).enumerate().map(|(i, id)| (id, i + 1)).collect()
}

// The commands don't need it; it is kept, with its SDK test, so the port stays whole.
#[cfg(test)]
/// The steps that run once per part: everything downstream of an Isolate Parts `each`.
pub fn fan_out_nodes(graph: &Graph) -> HashSet<String> {
    let mut result = HashSet::new();
    let mut stack: Vec<String> = graph.edges.iter().filter(|e| e.source_handle == "each").map(|e| e.target.clone()).collect();
    while let Some(id) = stack.pop() {
        if result.insert(id.clone()) {
            stack.extend(graph.edges.iter().filter(|e| e.source == id).map(|e| e.target.clone()));
        }
    }
    result
}

/// The step feeding this one's input.
pub fn source_of<'a>(graph: &'a Graph, node_id: &str, handle: &str) -> Option<&'a Node> {
    let edge = graph.edges.iter().find(|e| e.target == node_id && e.target_handle == handle)?;
    graph.node(&edge.source)
}

// The commands don't need it; it is kept, with its SDK test, so the port stays whole.
#[cfg(test)]
fn reaches(graph: &Graph, from: &str, to: &str) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![from.to_string()];
    while let Some(id) = stack.pop() {
        if id == to {
            return true;
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        stack.extend(graph.edges.iter().filter(|e| e.source == id).map(|e| e.target.clone()));
    }
    false
}

// The commands don't need it; it is kept, with its SDK test, so the port stays whole.
#[cfg(test)]
/// Whether a connection from this output into that input would be allowed: the types match and it
/// makes no loop.
pub fn can_connect(graph: &Graph, source: &str, source_handle: &str, target: &str, target_handle: &str) -> bool {
    if source == target {
        return false;
    }
    let (Some(s), Some(t)) = (graph.node(source), graph.node(target)) else { return false };
    let (Some(carries), Some(port)) = (output_type(&s.kind, source_handle), input_port(&t.kind, target_handle)) else { return false };
    port.accepts.contains(&carries) && !reaches(graph, target, source)
}

fn multi_view_of(kind: &str) -> Option<&'static str> {
    match kind {
        "generate_3d" => Some("generate_3d_multiview"),
        "generate_smart_3d" => Some("generate_smart_3d_multiview"),
        _ => None,
    }
}

fn one_picture_of(kind: &str) -> Option<&'static str> {
    match kind {
        "generate_3d_multiview" => Some("generate_3d"),
        "generate_smart_3d_multiview" => Some("generate_smart_3d"),
        _ => None,
    }
}

fn label(kind: &str) -> &'static str {
    catalogue::spec(kind).map_or("", |s| s.label)
}

/// Why a connection's types don't match, in the server's words: a one-picture generation fed views
/// names its multi-view step, and the other way round.
pub fn mismatch_message(kind: &str, carries: &str, accepts: &[&str]) -> String {
    if let Some(multi) = multi_view_of(kind).filter(|_| carries == "views") {
        return format!("{} takes one picture. For pictures of each side, use {}.", label(kind), label(multi));
    }
    if let Some(single) = one_picture_of(kind).filter(|_| carries == "picture") {
        return format!("{} takes pictures of each side — connect a Multi-view seed or Draw views, or use {} for one picture.", label(kind), label(single));
    }
    format!("This input takes a {}, not a {carries}.", accepts.join(" or "))
}

/// A generation fed views becomes its multi-view step: the server's `withMultiViewSteps`, applied
/// when it reads any graph, so a graph made before the multi-view steps existed keeps working. AI
/// texturing in its first multi-view mode (`referenceMode: multi-view`) becomes Multi-view - AI
/// texturing.
pub fn with_multi_view_steps(graph: &Graph) -> Graph {
    let kinds: HashMap<&str, &str> = graph.nodes.iter().map(|n| (n.id.as_str(), n.kind.as_str())).collect();
    let fed_views: HashSet<&str> = graph
        .edges
        .iter()
        .filter(|e| e.target_handle == "in" && kinds.get(e.source.as_str()).is_some_and(|k| output_type(k, &e.source_handle) == Some("views")))
        .map(|e| e.target.as_str())
        .collect();
    let multi_view_texture = |n: &Node| {
        n.kind == "texture" && [n.request.as_ref(), n.settings.as_ref()].iter().any(|m| m.is_some_and(|m| js::is(m.get("referenceMode"), "multi-view")))
    };
    let mut out = graph.clone();
    for node in &mut out.nodes {
        if let Some(multi) = multi_view_of(&node.kind).filter(|_| fed_views.contains(node.id.as_str())) {
            node.kind = multi.to_string();
        } else if multi_view_texture(node) {
            node.kind = "texture_multiview".into();
        }
    }
    out
}

/// Whether a step's input is given on each run rather than kept in the pipeline: AI texturing (one
/// picture or pictures of each side) always, as the editor treats it; AI edit when its `askAtRun`
/// is on. `per_run_in` also knows the graph.
pub fn set_on_each_run(kind: &str, settings: Option<&Map>) -> bool {
    kind == "texture" || kind == "texture_multiview" || (kind == "ai_edit" && settings.is_some_and(|s| s.get("askAtRun") == Some(&Value::Bool(true))))
}

/// `set_on_each_run`, knowing the graph: Multi-view - AI texturing with views wired in asks nothing
/// of a run.
pub fn per_run_in(graph: &Graph, node: &Node) -> bool {
    if node.kind == "texture_multiview" && graph.edges.iter().any(|e| e.target == node.id && e.target_handle == "views") {
        return false;
    }
    set_on_each_run(&node.kind, node.settings.as_ref())
}

/// The sides of a multi-view set as the server reads it (`readViews`): known, placed, each once.
fn read_views(value: Option<&Value>) -> Vec<String> {
    let mut seen = Vec::new();
    for entry in value.and_then(Value::as_array).into_iter().flatten() {
        let side = entry.get("viewType").and_then(Value::as_str).unwrap_or("");
        if !VIEW_TYPES.contains(&side) || seen.iter().any(|s| s == side) {
            continue;
        }
        if !entry.get("uploadKey").is_some_and(Value::is_string) && !entry.get("gen2dPostId").is_some_and(Value::is_number) {
            continue;
        }
        seen.push(side.to_string());
    }
    seen
}

/// Whether a multi-view set, as the server reads it, has its front.
pub fn has_front(views: Option<&Value>) -> bool {
    read_views(views).iter().any(|s| s == "front")
}

fn text(v: Option<&Value>) -> bool {
    js::str_of(v).is_some_and(|s| !s.trim().is_empty())
}

/* ---------------------------------------------------------------------------- validation */

#[derive(Clone, Copy, Debug)]
pub struct ValidateOptions {
    pub allows_custom_face_count: bool,
    /// Ask for the seed's own picture or model too, for a run on the graph's own seed. Off by
    /// default: a batch gives each run its seed.
    pub require_seed_asset: bool,
}

impl Default for ValidateOptions {
    fn default() -> Self {
        ValidateOptions { allows_custom_face_count: true, require_seed_asset: false }
    }
}

/// Everything that stops a graph from running, each said once and pinned to its step. AN EMPTY
/// LIST MEANS RUNNABLE (given its seeds, and the per-run inputs `run_input_problems` names).
/// Requests are rebuilt from settings first, as the editor does before saving.
pub fn validate_graph(graph: &Graph, options: ValidateOptions) -> Vec<Problem> {
    let built = with_requests(graph, options.allows_custom_face_count);
    let mut problems = Vec::new();
    let by_id: HashMap<&str, &Node> = built.nodes.iter().map(|n| (n.id.as_str(), n)).collect();

    if built.nodes.len() > MAX_STEPS {
        problems.push(Problem::new("GRAPH_TOO_LARGE", "A pipeline holds at most 200 steps."));
    }
    let mut ids = HashSet::new();
    for node in &built.nodes {
        if !is_node_kind(&node.kind) {
            problems.push(Problem::new("UNKNOWN_KIND", "This step is not one Zetta runs.").at(&node.id));
        }
        if !ids.insert(node.id.as_str()) {
            problems.push(Problem::new("DUPLICATE_ID", "Two steps share one id.").at(&node.id));
        }
    }

    let seeds: Vec<&Node> = built.nodes.iter().filter(|n| is_node_kind(&n.kind) && is_seed(&n.kind)).collect();
    if seeds.is_empty() {
        problems.push(Problem::new("NO_SEED", "Add a seed — the picture or model the pipeline starts from."));
    }
    for seed in seeds.iter().skip(1) {
        problems.push(Problem::new("EXTRA_SEED", "A pipeline starts from one seed.").at(&seed.id));
    }

    let mut filled = HashSet::new();
    for edge in &built.edges {
        let (source, target) = (by_id.get(edge.source.as_str()), by_id.get(edge.target.as_str()));
        let (Some(source), Some(target)) = (source.filter(|n| is_node_kind(&n.kind)), target.filter(|n| is_node_kind(&n.kind))) else {
            problems.push(Problem::new("EDGE_DANGLING", "A connection points at a step that is gone."));
            continue;
        };
        let (Some(carries), Some(port)) = (output_type(&source.kind, &edge.source_handle), input_port(&target.kind, &edge.target_handle)) else {
            problems.push(Problem::new("UNKNOWN_HANDLE", "A connection uses a socket this step does not have.").at(&target.id));
            continue;
        };
        if !port.accepts.contains(&carries) {
            problems.push(Problem::new("PORT_MISMATCH", mismatch_message(&target.kind, carries, port.accepts)).at(&target.id));
        }
        if !filled.insert(format!("{}:{}", edge.target, edge.target_handle)) {
            problems.push(Problem::new("INPUT_TAKEN", "An input takes one connection.").at(&target.id));
        }
    }

    for node in built.nodes.iter() {
        let Some(spec) = catalogue::spec(&node.kind) else { continue };
        for port in &spec.inputs {
            if port.required && !filled.contains(&format!("{}:{}", node.id, port.handle)) {
                problems.push(Problem::new("INPUT_NOT_CONNECTED", "Connect this step to the one before it.").at(&node.id));
            }
        }
    }

    if topological_order(&built).is_none() {
        problems.push(Problem::new("CYCLE", "The pipeline loops back on itself."));
    }

    let empty = Map::new();
    for node in &built.nodes {
        let Some(spec) = catalogue::spec(&node.kind) else { continue };
        let request = node.request.as_ref().unwrap_or(&empty);
        if is_seed(&node.kind) {
            if !options.require_seed_asset {
                continue;
            }
            if node.kind == "seed_picture" && !(request.get("uploadKey").is_some_and(Value::is_string) || request.get("gen2dPostId").is_some_and(Value::is_number)) {
                problems.push(Problem::new("SEED_NOT_CHOSEN", "Choose the picture this pipeline starts from.").at(&node.id));
            }
            if node.kind == "seed_model" && !request.get("gen3dPostId").is_some_and(Value::is_number) {
                problems.push(Problem::new("SEED_NOT_CHOSEN", "Choose the model this pipeline starts from.").at(&node.id));
            }
            if node.kind == "seed_views" && !has_front(request.get("views")) {
                problems.push(Problem::new("SEED_NOT_CHOSEN", "Choose the pictures this run starts from — a front one at least.").at(&node.id));
            }
            continue;
        }
        if node.kind == "ai_edit" && !set_on_each_run(&node.kind, node.settings.as_ref()) && !text(request.get("prompt")) {
            problems.push(Problem::new("PROMPT_MISSING", "Say how to change the picture — or set it on each run.").at(&node.id).field("prompt"));
        } else if spec.engine_choice && !request.get("model").is_some_and(Value::is_string) {
            problems.push(Problem::new("ENGINE_MISSING", "Choose an engine.").at(&node.id).field("engine"));
        } else if node.kind == "export" && !request.get("format").is_some_and(Value::is_string) {
            problems.push(Problem::new("FORMAT_MISSING", "Choose a file format.").at(&node.id).field("format"));
        }
        if node.settings.is_some() {
            let ctx = Context { incoming: incoming_type(&built, &node.id), allows_custom_face_count: options.allows_custom_face_count };
            for (field, message) in node_problems(&node.kind, node.settings.as_ref(), ctx) {
                problems.push(Problem::new("SETTING_INVALID", message).at(&node.id).field(field));
            }
        }
    }
    problems
}

fn named(node: &Node, fallback: &str) -> String {
    node.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| fallback.to_string())
}

/// What a run needs from the person before it can start (the server's own rule): AI texturing a
/// description or a reference picture, Multi-view - AI texturing its pictures of each side (unless
/// views are wired in), AI edit an instruction. A draft run is made without them; its Start is
/// refused (`RUN_NEEDS_INPUT`) until each is given.
pub fn run_input_problems(graph: &Graph) -> Vec<Problem> {
    let built = with_requests(graph, true);
    let mut problems = Vec::new();
    let empty = Map::new();
    for node in &built.nodes {
        let request = node.request.as_ref().unwrap_or(&empty);
        if node.kind == "ai_edit" && !text(request.get("prompt")) {
            problems.push(Problem::new("AI_EDIT_PROMPT_MISSING", format!("{}: say how to change the picture.", named(node, "AI edit"))).at(&node.id).field("prompt"));
        }
        if node.kind == "texture" {
            let wired = built.edges.iter().any(|e| e.target == node.id && e.target_handle == "reference");
            let given = wired || text(request.get("prompt")) || request.get("referenceUploadKey").is_some_and(Value::is_string) || request.get("referenceImageId").is_some_and(Value::is_number);
            if !given {
                problems.push(Problem::new("TEXTURE_INPUT_MISSING", format!("{}: describe the texture or add a reference picture.", named(node, "AI texturing"))).at(&node.id).field("prompt"));
            }
        }
        if node.kind == "texture_multiview" {
            let wired = built.edges.iter().any(|e| e.target == node.id && e.target_handle == "views");
            if !wired && !has_front(request.get("referenceViews")) {
                problems.push(Problem::new("VIEWS_INPUT_MISSING", format!("{}: add the pictures of each side — a front one at least.", named(node, "Multi-view - AI texturing"))).at(&node.id).field("views"));
            }
        }
    }
    problems
}

/// "Generate 3d multiview" from `generate_3d_multiview`, as the SDK names a step without a label.
fn kind_words(kind: &str) -> String {
    let spaced = kind.replace('_', " ");
    let mut chars = spaced.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// The triangle budget arriving at a step: the nearest step upstream that sets one (quads count
/// twice): (that step's name, triangles).
fn polygon_budget_before(graph: &Graph, node_id: &str) -> Option<(String, f64)> {
    let mut seen = HashSet::new();
    let mut current = node_id.to_string();
    while seen.insert(current.clone()) {
        let source = source_of(graph, &current, "in")?;
        let settings = effective_settings(&source.kind, source.settings.as_ref());
        let name = source.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| kind_words(&source.kind));
        let quads = if js::is(settings.get("polygonType"), "quadrilateral") { 2.0 } else { 1.0 };
        if source.kind == "retopology" {
            let faces = settings.get("faces").and_then(Value::as_f64).filter(|_| js::is(settings.get("engine"), "r1"))?;
            return Some((name, faces * quads));
        }
        if matches!(source.kind.as_str(), "generate_3d" | "generate_smart_3d") || catalogue::is_multi_view_generate(&source.kind) {
            let count = js::number(settings.get("polygonCount"));
            if !count.is_finite() || count <= 0.0 {
                return None;
            }
            return Some((name, count * quads));
        }
        if source.kind == "seed_model" {
            return None;
        }
        current = source.id.clone();
    }
    None
}

/// What may go wrong once it runs, or what the graph holds that this version reads with care. None
/// of these stops a run.
pub fn graph_warnings(graph: &Graph) -> Vec<Problem> {
    let mut warnings = Vec::new();
    for node in &graph.nodes {
        let Some(spec) = catalogue::spec(&node.kind) else { continue };
        if spec.legacy {
            warnings.push(Problem::new("LEGACY_KIND", format!("{} is no longer offered by the editor; the step still runs.", spec.label)).at(&node.id));
        }
        for note in setting_notes(&node.kind, node.settings.as_ref()) {
            warnings.push(Problem::new(note.code, note.message).at(&node.id).field(note.field));
        }
        if node.settings.is_none() && with_known_rig_spec_request(&node.kind, node.request.as_ref()).1 {
            warnings.push(Problem::new("RIG_SPEC_REPLACED", "Unknown bone-naming value replaced with standard.").at(&node.id).field("rigSpec"));
        }
        if node.kind == "draw_views" && effective_settings(&node.kind, node.settings.as_ref()).get("views").and_then(Value::as_array).is_some_and(Vec::is_empty) {
            warnings.push(Problem::new("NO_VIEWS", "No views chosen: only the front picture goes on.").at(&node.id).field("views"));
        }
        let named = |key: &str| match &node.settings {
            Some(s) => s.get(key).cloned(),
            None => node.request.as_ref().and_then(|r| r.get("model")).cloned(),
        };
        if matches!(node.kind.as_str(), "generate_3d" | "generate_3d_multiview") && js::is(named("model").as_ref(), "n1") {
            warnings.push(Problem::new("ENGINE_RETIRED", "Zetta N1 has been retired: the server refuses it, so this step fails when it runs. Use engine n25.").at(&node.id).field("engine"));
        }
        if node.kind == "retopology" && js::is(named("engine").as_ref(), "n1") {
            warnings.push(Problem::new("ENGINE_RETIRED", "Zetta N1 has been retired: this step runs on Zetta R1, to its polygon count (faces).").at(&node.id).field("engine"));
        }
        if node.kind == "smart_uv"
            && let Some((from, triangles)) = polygon_budget_before(graph, &node.id).filter(|(_, t)| *t > SMART_UV_MAX_TRIANGLES)
        {
            warnings.push(
                Problem::new(
                    "SMART_UV_TRIANGLES",
                    format!("{from} can make about {} triangles — over Smart UV’s {}. Add Retopology before it, or lower the polygon count.", js::format_count(triangles), js::format_count(SMART_UV_MAX_TRIANGLES)),
                )
                .at(&node.id),
            );
        }
    }
    for edge in &graph.edges {
        let Some(target) = graph.node(&edge.target) else { continue };
        if input_port(&target.kind, &edge.target_handle).is_some_and(|p| p.legacy) {
            warnings.push(Problem::new("LEGACY_INPUT", "The editor no longer has this input and drops the connection when the pipeline is opened there; the server still follows it.").at(&target.id));
        }
    }
    warnings
}

/// The problems and the warnings together.
pub fn check_graph(graph: &Graph, options: ValidateOptions) -> (Vec<Problem>, Vec<Problem>) {
    (validate_graph(graph, options), graph_warnings(graph))
}

/* ----------------------------------------------------------------------------------- seeds */

/// What a pipeline's runs start from: picture, model, views, or None when it has no seed.
pub fn seed_type(graph: &Graph) -> Option<&'static str> {
    let seed = graph.nodes.iter().find(|n| is_seed(&n.kind))?;
    Some(match seed.kind.as_str() {
        "seed_model" => "model",
        "seed_views" => "views",
        _ => "picture",
    })
}

fn is_placed(v: &Value) -> bool {
    v.get("uploadKey").and_then(Value::as_str).is_some_and(|k| !k.is_empty()) || js::int_of(v.get("gen2dPostId")).is_some_and(|n| n > 0)
}

/// What's wrong with one multi-view seed: known sides, each once and placed, the front among them.
fn view_seed_problem(value: &Value) -> Option<String> {
    let views = value.get("views").and_then(Value::as_array).filter(|v| !v.is_empty());
    let Some(views) = views else { return Some("a multi-view pipeline takes { views: [{ viewType, uploadKey | gen2dPostId }], name? }.".into()) };
    let mut seen: Vec<&str> = Vec::new();
    for view in views {
        let side = view.get("viewType").and_then(Value::as_str).unwrap_or("");
        if !VIEW_TYPES.contains(&side) {
            return Some(format!("each view is one of {}.", VIEW_TYPES.join(", ")));
        }
        if seen.contains(&side) {
            return Some(format!("the {side} picture is given twice."));
        }
        if !is_placed(view) {
            return Some(format!("the {side} picture needs an uploadKey or a gen2dPostId."));
        }
        seen.push(side);
    }
    (!seen.contains(&"front")).then(|| "a front picture is required.".into())
}

/// Whether these seeds can each start a run of this graph (`POST /pipelines/:id/batch`): 1 to 20,
/// each the kind the seed step takes.
pub fn validate_seeds(graph: &Graph, seeds: &[Value]) -> Vec<Problem> {
    let mut problems = Vec::new();
    if seeds.is_empty() || seeds.len() > MAX_BATCH_SEEDS {
        problems.push(Problem::new("SEEDS_COUNT", "A batch takes 1 to 20 seeds — split a longer list."));
    }
    let Some(kind) = seed_type(graph) else {
        problems.push(Problem::new("NO_SEED", "Add a seed — the picture or model the pipeline starts from."));
        return problems;
    };
    for (i, seed) in seeds.iter().enumerate() {
        if kind == "views" {
            if let Some(p) = view_seed_problem(seed) {
                problems.push(Problem::new("SEED_INVALID", format!("Seed {}: {p}", i + 1)).field(format!("seeds[{i}]")));
            }
            continue;
        }
        let fits = if kind == "picture" { seed.get("uploadKey").and_then(Value::as_str).is_some_and(|k| !k.is_empty()) || seed.get("gen2dPostId").is_some_and(Value::is_number) } else { seed.get("gen3dPostId").is_some_and(Value::is_number) };
        if !fits {
            let message = if kind == "picture" { format!("Seed {}: a picture pipeline takes {{ uploadKey, name? }} or {{ gen2dPostId }}.", i + 1) } else { format!("Seed {}: a model pipeline takes {{ gen3dPostId }}.", i + 1) };
            problems.push(Problem::new("SEED_INVALID", message).field(format!("seeds[{i}]")));
        }
    }
    problems
}

/* --------------------------------------------------------------------- server's problems */

/// A problem as the server sent it (`{ nodeId, message }`), with a code read from its message.
pub fn problem_from_server(node_id: Option<&str>, message: &str) -> Problem {
    let starts = |p: &str| message.starts_with(p);
    let ends = |p: &str| message.ends_with(p);
    let code = if message == "A pipeline holds at most 200 steps." {
        "GRAPH_TOO_LARGE"
    } else if message == "This step is not one Zetta runs." {
        "UNKNOWN_KIND"
    } else if message == "Two steps share one id." {
        "DUPLICATE_ID"
    } else if starts("Add a seed") {
        "NO_SEED"
    } else if message == "A pipeline starts from one seed." {
        "EXTRA_SEED"
    } else if message == "A connection points at a step that is gone." {
        "EDGE_DANGLING"
    } else if message == "A connection uses a socket this step does not have." {
        "UNKNOWN_HANDLE"
    } else if starts("This input takes a ") || message.contains(" takes one picture. For pictures of each side, use ") || message.contains(" takes pictures of each side — connect a Multi-view seed or Draw views") {
        "PORT_MISMATCH"
    } else if message == "Choose the pictures this run starts from — a front one at least." {
        "SEED_NOT_CHOSEN"
    } else if ends(": add the pictures of each side — a front one at least.") {
        "VIEWS_INPUT_MISSING"
    } else if message == "An input takes one connection." {
        "INPUT_TAKEN"
    } else if message == "Connect this step to the one before it." {
        "INPUT_NOT_CONNECTED"
    } else if message == "The pipeline loops back on itself." {
        "CYCLE"
    } else if message == "Choose the picture this pipeline starts from." || message == "Choose the model this pipeline starts from." {
        "SEED_NOT_CHOSEN"
    } else if message == "Choose a file format." {
        "FORMAT_MISSING"
    } else if message == "Choose an engine." {
        "ENGINE_MISSING"
    } else if starts("Say how to change the picture") {
        "PROMPT_MISSING"
    } else if ends(": say how to change the picture.") {
        "AI_EDIT_PROMPT_MISSING"
    } else if ends(": describe the texture or add a reference picture.") {
        "TEXTURE_INPUT_MISSING"
    } else {
        "SERVER_PROBLEM"
    };
    let mut p = Problem::new(code, message);
    if let Some(n) = node_id.filter(|n| !n.is_empty()) {
        p.node_id = Some(n.to_string());
    }
    p
}

/* --------------------------------------------------------------------------------- parsing */

fn cut(text: &str, max: usize) -> String {
    // JavaScript cuts by UTF-16 units; ids and labels are almost always plain text.
    let units: Vec<u16> = text.encode_utf16().take(max).collect();
    String::from_utf16_lossy(&units)
}

/// Reads untrusted JSON into a graph the way the server does when it saves one: nodes without an
/// id and edges without both ends are dropped, ids and labels are cut to length, missing handles
/// are `out` and `in`, and a generation fed views becomes its multi-view step. A kind is otherwise
/// kept as it came: `validate_graph` says when it isn't one Zetta runs.
pub fn parse_graph(value: &Value) -> Graph {
    let nodes = value.get("nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    let edges = value.get("edges").and_then(Value::as_array).cloned().unwrap_or_default();
    let nodes: Vec<Node> = nodes
        .iter()
        .filter(|n| n.is_object() && n.get("id").is_some_and(Value::is_string))
        .map(|n| {
            let position = n.get("position").filter(|p| p.is_object());
            let coordinate = |key: &str| {
                let f = js::number(position.and_then(|p| p.get(key)));
                if f.is_nan() { 0.0 } else { f }
            };
            Node {
                id: cut(n["id"].as_str().unwrap_or(""), MAX_NODE_ID),
                kind: n.get("kind").and_then(Value::as_str).unwrap_or("").to_string(),
                position: (coordinate("x"), coordinate("y")),
                settings: n.get("settings").and_then(Value::as_object).cloned(),
                request: n.get("request").and_then(Value::as_object).cloned(),
                label: n.get("label").and_then(Value::as_str).map(|l| cut(l, MAX_LABEL)),
            }
        })
        .collect();
    let edges: Vec<Edge> = edges
        .iter()
        .filter(|e| e.is_object() && e.get("source").is_some_and(Value::is_string) && e.get("target").is_some_and(Value::is_string))
        .enumerate()
        .map(|(i, e)| Edge {
            id: e.get("id").and_then(Value::as_str).map_or_else(|| format!("e{i}"), |id| cut(id, MAX_NODE_ID)),
            source: e["source"].as_str().unwrap_or("").to_string(),
            source_handle: e.get("sourceHandle").and_then(Value::as_str).unwrap_or("out").to_string(),
            target: e["target"].as_str().unwrap_or("").to_string(),
            target_handle: e.get("targetHandle").and_then(Value::as_str).unwrap_or("in").to_string(),
        })
        .collect();
    with_multi_view_steps(&Graph { version: GRAPH_VERSION, nodes, edges })
}
