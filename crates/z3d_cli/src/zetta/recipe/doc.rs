//! The friendly recipe: what a person or an agent writes instead of a raw graph (the SDK's
//! `doc.ts` and `step-settings.ts`).
//!
//! ```yaml
//! version: 1
//! title: Picture to rigged character
//! steps:
//!   photo: { kind: seed_picture }
//!   clean: { kind: remove_background, from: photo }
//!   model: { kind: generate_3d, from: clean, engine: n25, quality: high, output: textured }
//!   rig:   { kind: rigging, from: model, rigType: biped, rigSpec: standard, format: fbx }
//! ```
//!
//! Each step is keyed by its id. `from` names the step (and, where it has several, the output) it
//! follows. Settings are written inline in the catalogue's friendly names; anything not named keeps
//! the editor's default. `compile_pipeline` turns a recipe into a graph (positions laid out, edges
//! wired to the right handles, `settings` filled and `request` built) and `decompile_pipeline`
//! turns a graph back into a recipe, keeping whatever it can't say in friendly names under
//! `settings`.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::catalogue::{self, SettingSpec, input_port, is_node_kind, is_seed, output_type, setting_by_key};
use super::data::Data;
use super::form;
use super::js::{self, deep_equal};
use super::request::with_requests;
use super::rules::{ValidateOptions, graph_warnings, run_input_problems, topological_order, validate_graph, with_multi_view_steps};
use super::settings::{RIG_SPEC_REPLACED_MESSAGE, default_settings, is_generate_kind, setting_notes, to_friendly_value, to_raw_value, with_known_rig_spec, with_known_rig_spec_request};
use super::tools::DEFAULT_RIG_SPEC;
use super::{Edge, GRAPH_VERSION, Graph, MAX_LABEL, MAX_TITLE, Map, Node, Problem};

/// The horizontal and vertical spacing of the automatic layout (the in-app agent's).
pub const LAYOUT_SPACING: (f64, f64) = (300.0, 200.0);

const RESERVED_FIELDS: [&str; 5] = ["kind", "from", "label", "settings", "request"];
const DOC_FIELDS: [&str; 4] = ["version", "title", "steps", "layout"];

fn say(id: &str, message: &str) -> String {
    format!("Step \"{id}\": {message}")
}

/// A step id: letters, digits, `_` and `-`, 1 to 64 of them.
pub fn is_step_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/* ---------------------------------------------------------------------------- step settings */

/// The settings a step's friendly fields make.
pub struct StepSettings {
    pub settings: Map,
    /// Fields that couldn't be used: unknown names, values a setting doesn't take.
    pub problems: Vec<Problem>,
    /// Things worth saying: a value the engine's rules changed, a bone naming replaced.
    pub notes: Vec<String>,
}

/// Generate fields in the order a person would set them.
const GENERATE_STAGES: [&str; 3] = ["model", "quality", "polygonType"];

fn describe(spec: &SettingSpec, raw: Option<&Value>) -> String {
    match raw.and_then(|r| to_friendly_value(spec, r)) {
        None => "another value".into(),
        Some(Value::Array(items)) => items.iter().map(|i| js::string(Some(i))).collect::<Vec<_>>().join(", "),
        Some(v) => js::string(Some(&v)),
    }
}

/// The settings a step's friendly fields (and raw `settings`) make, over `base`: the kind's defaults
/// for a new step, or a step's current settings for a change. The generate form is patched in the
/// order a person would click it (engine, rung, topology, the rest, then the polygon count), so each
/// change settles its coupled options as it does in the Studio, and an explicit count always wins.
/// Raw `settings` are applied last, as they are.
pub fn build_step_settings(kind: &str, fields: &[(String, Value)], raw: Option<&Map>, base: Option<Map>) -> StepSettings {
    let base = base.unwrap_or_else(|| default_settings(kind));
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    let mut patch = Map::new();
    let mut asked: Vec<(&SettingSpec, Value)> = Vec::new();

    for (name, value) in fields {
        let Some(spec) = catalogue::setting(kind, name) else {
            let names: Vec<&str> = catalogue::spec(kind).map(|s| s.settings.iter().map(|x| x.name).collect()).unwrap_or_default();
            let message = if names.is_empty() { format!("{kind} has no settings.") } else { format!("{kind} has no setting \"{name}\". Its settings: {}.", names.join(", ")) };
            problems.push(Problem::new("UNKNOWN_SETTING", message).field(name));
            continue;
        };
        match to_raw_value(spec, value) {
            Ok(v) => {
                patch.insert(spec.key.into(), v.clone());
                asked.push((spec, v));
            }
            Err(_) if kind == "rigging" && spec.key == "spec" => {
                // Any bone naming but those the Studio offers is treated as standard: never refused,
                // never repeated.
                patch.insert(spec.key.into(), json!(DEFAULT_RIG_SPEC));
                notes.push(RIG_SPEC_REPLACED_MESSAGE.to_string());
            }
            Err(message) => problems.push(Problem::new("SETTING_INVALID", message).field(name)),
        }
    }

    let mut settings = if is_generate_kind(kind) {
        let mut f = base;
        let mut remaining = patch;
        for key in GENERATE_STAGES {
            if let Some(v) = remaining.remove(key) {
                let mut part = Map::new();
                part.insert(key.into(), v);
                f = form::apply_form_patch(&f, &part);
            }
        }
        let count = remaining.remove("polygonCount");
        if !remaining.is_empty() {
            f = form::apply_form_patch(&f, &remaining);
        }
        if let Some(count) = count {
            let mut part = Map::new();
            part.insert("polygonCount".into(), count);
            f = form::apply_form_patch(&f, &part);
        }
        f
    } else {
        js::spread(&base, &patch)
    };

    if let Some(raw) = raw {
        let (known, replaced) = with_known_rig_spec(kind, Some(raw));
        if replaced {
            notes.push(RIG_SPEC_REPLACED_MESSAGE.to_string());
        }
        settings = js::spread(&settings, &known.unwrap_or_default());
    }

    // Say where the Studio's rules moved a value away from what was asked.
    for (spec, value) in &asked {
        if raw.is_some_and(|r| r.contains_key(spec.key)) {
            continue;
        }
        let last = settings.get(spec.key);
        if !deep_equal(last, Some(value)) {
            let engine = if is_generate_kind(kind) { form::capabilities_of(settings.get("model")).map(|c| c.label) } else { None };
            let whose = engine.map_or_else(|| "the tool’s".to_string(), |e| format!("{e}'s"));
            notes.push(format!("{} is {}, not {}: {whose} rules changed it, as the Studio does.", spec.name, describe(spec, last), describe(spec, Some(value))));
        }
    }
    StepSettings { settings, problems, notes }
}

/* ---------------------------------------------------------------------------------- layout */

/// Positions left to right by depth from the seed, one row per sibling (the in-app agent's layout).
pub fn auto_layout(graph: &Graph) -> HashMap<String, (f64, f64)> {
    let order = topological_order(graph).unwrap_or_else(|| graph.nodes.iter().map(|n| n.id.clone()).collect());
    let mut depth: HashMap<String, usize> = HashMap::new();
    for id in &order {
        let mut level = depth.get(id).copied().unwrap_or(0);
        for e in graph.edges.iter().filter(|e| &e.target == id) {
            if let Some(d) = depth.get(&e.source) {
                level = level.max(d + 1);
            }
        }
        depth.insert(id.clone(), level);
    }
    let mut rows: HashMap<usize, usize> = HashMap::new();
    let mut positions = HashMap::new();
    for node in &graph.nodes {
        if positions.contains_key(&node.id) {
            continue;
        }
        let level = depth.get(&node.id).copied().unwrap_or(0);
        let row = rows.entry(level).or_insert(0);
        positions.insert(node.id.clone(), (level as f64 * LAYOUT_SPACING.0, *row as f64 * LAYOUT_SPACING.1));
        *row += 1;
    }
    positions
}

/* ---------------------------------------------------------------------------------- compile */

#[derive(Clone, Copy, Debug)]
pub struct CompileOptions {
    pub allows_custom_face_count: bool,
    pub require_seed_asset: bool,
    /// Refuse a graph `validate_graph` finds problems with. False compiles a work in progress.
    pub validate: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        CompileOptions { allows_custom_face_count: true, require_seed_asset: false, validate: true }
    }
}

/// What compiling gives: the graph, its title and warnings (what was changed or assumed), or the
/// problems that refuse the recipe.
#[derive(Debug)]
pub enum Compiled {
    Ok { graph: Graph, title: Option<String>, warnings: Vec<String> },
    Refused { problems: Vec<Problem> },
}

fn seed_gives(kind: &str) -> &'static str {
    match kind {
        "seed_picture" => "picture",
        "seed_model" => "model",
        "seed_views" => "pictures of each side",
        _ => "seed",
    }
}

/// The output a bare step reference means: its one output, or None when it has several.
fn default_output(kind: &str) -> Option<&'static str> {
    let spec = catalogue::spec(kind)?;
    (spec.outputs.len() == 1 && spec.dynamic_outputs.is_none()).then(|| spec.outputs[0].handle)
}

fn output_names(kind: &str) -> Vec<String> {
    let Some(spec) = catalogue::spec(kind) else { return Vec::new() };
    let mut names: Vec<String> = spec.outputs.iter().map(|o| o.handle.to_string()).collect();
    if let Some((prefix, _, _)) = spec.dynamic_outputs {
        names.push(format!("{prefix}<key>"));
    }
    names
}

fn finite_number(d: Option<&Data>) -> Option<f64> {
    match d {
        Some(Data::Num(n)) => n.as_f64().filter(|f| f.is_finite()),
        _ => None,
    }
}

/// A recipe as a graph. Problems with the recipe (an unknown kind, a setting a step doesn't have, a
/// value it doesn't take, a `from` that names nothing) refuse it; so, unless `validate` is off, does
/// anything `validate_graph` finds. Warnings say what was changed or assumed.
pub fn compile_pipeline(doc: &Data, options: CompileOptions) -> Compiled {
    let mut problems: Vec<Problem> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    if !doc.is_map() {
        problems.push(Problem::new("DOC_INVALID", "A pipeline document is an object with `steps`."));
        return Compiled::Refused { problems };
    }
    if let Some(v) = doc.get("version")
        && finite_number(Some(v)) != Some(1.0)
    {
        problems.push(Problem::new("VERSION_UNSUPPORTED", "This version reads pipeline documents of version 1."));
    }
    if let Some(t) = doc.get("title")
        && t.as_str().is_none_or(|t| js::length(t) > MAX_TITLE)
    {
        problems.push(Problem::new("TITLE_INVALID", "title is a string of at most 200 characters."));
    }
    for (key, _) in doc.entries() {
        if !DOC_FIELDS.contains(&key.as_str()) {
            warnings.push(format!("\"{key}\" is not part of a pipeline document and was ignored."));
        }
    }
    let steps = match doc.get("steps") {
        Some(s @ Data::Map(entries)) if !entries.is_empty() => s,
        _ => {
            problems.push(Problem::new("STEPS_INVALID", "steps is an object of steps keyed by id, e.g. { photo: { kind: seed_picture } }."));
            return Compiled::Refused { problems };
        }
    };

    let entries = steps.entries();
    let step_ids: HashSet<&str> = entries.iter().map(|(id, _)| id.as_str()).collect();
    let mut kinds: HashMap<String, &'static str> = HashMap::new();
    let mut nodes: Vec<Node> = Vec::new();
    let mut explicit_requests: HashMap<String, Map> = HashMap::new();

    for (id, step) in entries {
        if !is_step_id(id) {
            problems.push(Problem::new("STEP_ID_INVALID", "A step id is 1 to 64 letters, digits, \"_\" or \"-\".").at(id));
            continue;
        }
        if !step.is_map() {
            problems.push(Problem::new("STEP_INVALID", "A step is an object with a `kind`.").at(id));
            continue;
        }
        let Some(spec) = step.get("kind").and_then(Data::as_str).and_then(catalogue::spec) else {
            problems.push(Problem::new("UNKNOWN_KIND", format!("kind must be one of: {}.", catalogue::offered_kinds().join(", "))).at(id).field("kind"));
            continue;
        };
        let kind = spec.kind;
        kinds.insert(id.clone(), kind);

        if let Some(l) = step.get("label")
            && l.as_str().is_none_or(|l| js::length(l) > MAX_LABEL)
        {
            problems.push(Problem::new("LABEL_INVALID", "label is a string of at most 80 characters.").at(id).field("label"));
        }
        if step.get("settings").is_some_and(|s| !s.is_map()) {
            problems.push(Problem::new("SETTINGS_INVALID", "settings is an object of raw editor settings.").at(id).field("settings"));
        }
        if step.get("request").is_some_and(|r| !r.is_map()) {
            problems.push(Problem::new("REQUEST_INVALID", "request is an object (a raw API request).").at(id).field("request"));
        }

        let fields: Vec<(String, Value)> = step.entries().iter().filter(|(k, _)| !RESERVED_FIELDS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.to_value())).collect();

        if is_seed(kind) && !fields.is_empty() {
            for (name, _) in &fields {
                problems.push(Problem::new("UNKNOWN_SETTING", format!("{kind} has no settings: each run is given its {} as a seed.", seed_gives(kind))).at(id).field(name));
            }
            continue;
        }

        let raw = step.get("settings").filter(|s| s.is_map()).map(|s| s.to_value().as_object().cloned().unwrap_or_default());
        let request = step.get("request").filter(|r| r.is_map()).map(|r| r.to_value().as_object().cloned().unwrap_or_default());
        let has_settings = !fields.is_empty() || raw.is_some() || request.is_none();
        let built = build_step_settings(kind, &fields, raw.as_ref(), None);
        for p in built.problems {
            problems.push(p.at(id));
        }
        for note in &built.notes {
            warnings.push(say(id, note));
        }

        let mut node = Node::new(id, kind);
        if has_settings {
            node.settings = Some(built.settings);
        }
        if let Some(l) = step.get("label").and_then(Data::as_str).filter(|l| !l.is_empty()) {
            node.label = Some(l.to_string());
        }
        if let Some(request) = request {
            let (known, replaced) = with_known_rig_spec_request(kind, Some(&request));
            if replaced {
                warnings.push(say(id, RIG_SPEC_REPLACED_MESSAGE));
            }
            let known = known.unwrap_or_default();
            explicit_requests.insert(id.clone(), known.clone());
            node.request = Some(known);
            if has_settings {
                warnings.push(say(id, "request is used as it is; the settings are kept for the editor but do not build it."));
            }
        }
        nodes.push(node);
    }

    // Wires, once every step is known.
    let mut edges: Vec<Edge> = Vec::new();
    for (id, step) in entries {
        let (Some(kind), Some(from)) = (kinds.get(id).copied(), step.get("from")) else { continue };
        let inputs = &catalogue::spec(kind).map(|s| s.inputs.clone()).unwrap_or_default();
        let handles = || inputs.iter().map(|i| i.handle).collect::<Vec<_>>().join(", ");
        if inputs.is_empty() {
            problems.push(Problem::new("FROM_INVALID", format!("{kind} starts the pipeline and follows no step.")).at(id).field("from"));
            continue;
        }
        let mut wanted: Vec<(&str, &Data)> = Vec::new();
        match from {
            Data::Str(_) => wanted.push((inputs[0].handle, from)),
            Data::List(refs) => {
                if refs.len() > inputs.len() {
                    let takes = if inputs.len() == 1 { "one input".to_string() } else { format!("{} inputs ({})", inputs.len(), handles()) };
                    problems.push(Problem::new("FROM_INVALID", format!("{kind} takes {takes}.")).at(id).field("from"));
                    continue;
                }
                for (i, r) in refs.iter().enumerate() {
                    wanted.push((inputs[i].handle, r));
                }
            }
            Data::Map(by_input) => {
                for (handle, refs) in by_input {
                    let Some(port) = input_port(kind, handle) else {
                        problems.push(Problem::new("UNKNOWN_INPUT", format!("{kind} has no input \"{handle}\". Its inputs: {}.", handles())).at(id).field("from"));
                        continue;
                    };
                    match refs {
                        Data::List(list) => wanted.extend(list.iter().map(|r| (port.handle, r))),
                        one => wanted.push((port.handle, one)),
                    }
                }
            }
            _ => {
                problems.push(Problem::new("FROM_INVALID", "from is a step id, \"step.output\", a list of them, or an object by input.").at(id).field("from"));
                continue;
            }
        }

        for (handle, r) in wanted {
            let Some(r) = r.as_str().filter(|r| !r.is_empty()) else {
                problems.push(Problem::new("FROM_INVALID", "from names a step: \"photo\" or \"iso.each\".").at(id).field("from"));
                continue;
            };
            let mut source_id = r.to_string();
            let mut source_handle: Option<String> = None;
            if !step_ids.contains(r)
                && let Some(dot) = r.rfind('.').filter(|d| *d > 0)
            {
                source_id = r[..dot].to_string();
                source_handle = Some(r[dot + 1..].to_string());
            }
            let Some(source_kind) = kinds.get(&source_id).copied() else {
                if !step_ids.contains(source_id.as_str()) {
                    problems.push(Problem::new("UNKNOWN_STEP", format!("from names no step \"{source_id}\".")).at(id).field("from"));
                }
                continue;
            };
            let source_handle = match source_handle {
                None => match default_output(source_kind) {
                    Some(h) => h.to_string(),
                    None => {
                        let names: Vec<String> = output_names(source_kind).iter().map(|n| format!("{source_id}.{n}")).collect();
                        problems.push(Problem::new("OUTPUT_AMBIGUOUS", format!("{source_id} ({source_kind}) has several outputs: write {}.", names.join(", "))).at(id).field("from"));
                        continue;
                    }
                },
                Some(h) => {
                    if output_type(source_kind, &h).is_none() {
                        problems.push(Problem::new("UNKNOWN_OUTPUT", format!("{source_id} ({source_kind}) has no output \"{h}\". Its outputs: {}.", output_names(source_kind).join(", "))).at(id).field("from"));
                        continue;
                    }
                    h
                }
            };
            edges.push(Edge::new(&format!("e{}", edges.len() + 1), &source_id, &source_handle, id, handle));
        }
    }

    // Positions.
    let mut placed: HashMap<String, (f64, f64)> = HashMap::new();
    if let Some(layout) = doc.get("layout") {
        if !layout.is_map() {
            problems.push(Problem::new("LAYOUT_INVALID", "layout is an object of { x, y } by step id.").field("layout"));
        } else {
            for (id, position) in layout.entries() {
                let (x, y) = (finite_number(position.get("x")), finite_number(position.get("y")));
                match (position.is_map(), x, y) {
                    (true, Some(x), Some(y)) => {
                        if kinds.contains_key(id) {
                            placed.insert(id.clone(), (x, y));
                        } else {
                            warnings.push(format!("layout names no step \"{id}\"; it was ignored."));
                        }
                    }
                    _ => problems.push(Problem::new("LAYOUT_INVALID", "A layout entry is { x, y }, two numbers.").at(id).field("layout")),
                }
            }
        }
    }

    if !problems.is_empty() {
        return Compiled::Refused { problems };
    }

    let graph = Graph { version: GRAPH_VERSION, nodes, edges };
    // A one-picture generation fed views is its multi-view step, as the server reads it.
    let converted = with_multi_view_steps(&graph);
    for (node, before) in converted.nodes.iter().zip(&graph.nodes) {
        if node.kind != before.kind {
            warnings.push(say(&node.id, &format!("{} takes one picture; fed pictures of each side it is {} — write that kind.", before.kind, node.kind)));
        }
    }
    let mut graph = converted;
    let auto = auto_layout(&graph);
    for node in &mut graph.nodes {
        node.position = placed.get(&node.id).or_else(|| auto.get(&node.id)).copied().unwrap_or((0.0, 0.0));
    }
    let mut graph = with_requests(&graph, options.allows_custom_face_count);
    for node in &mut graph.nodes {
        if let Some(r) = explicit_requests.get(&node.id) {
            node.request = Some(r.clone());
        }
    }

    for w in graph_warnings(&graph) {
        if w.code == "RIG_SPEC_REPLACED" {
            continue; // already said
        }
        warnings.push(match &w.node_id {
            Some(n) => say(n, &w.message),
            None => w.message.clone(),
        });
    }
    for needed in run_input_problems(&graph) {
        warnings.push(say(needed.node_id.as_deref().unwrap_or(""), &format!("each run must give it — {}", needed.message)));
    }

    if options.validate {
        let found = validate_graph(&graph, ValidateOptions { allows_custom_face_count: options.allows_custom_face_count, require_seed_asset: options.require_seed_asset });
        if !found.is_empty() {
            return Compiled::Refused { problems: found };
        }
    }
    Compiled::Ok { graph, title: doc.get("title").and_then(Data::as_str).map(str::to_string), warnings }
}

/* -------------------------------------------------------------------------------- decompile */

/// A step's settings as friendly fields, plus the raw settings they can't say.
fn friendly_settings(kind: &str, original: &Map) -> (Data, Map) {
    let spec = catalogue::spec(kind).expect("a known kind");
    let mut original = original.clone();
    if kind == "texture" && original.get("referenceViews").and_then(Value::as_object).is_some_and(Map::is_empty) {
        // What a new run's copy empties on AI texturing; AI texturing itself never reads it.
        original.remove("referenceViews");
    }
    let full = js::spread(&default_settings(kind), &original);
    let mut fields = Data::map();
    for s in &spec.settings {
        if s.derived {
            continue;
        }
        let Some(raw) = full.get(s.key) else { continue };
        if let Some(friendly) = to_friendly_value(s, raw)
            && !deep_equal(Some(&friendly), s.default.as_ref())
        {
            fields.set(s.name, Data::from_value(&friendly));
        }
    }

    let mut residue = Map::new();
    let differences = |candidate: &Data, residue: &Map| -> Vec<String> {
        let list: Vec<(String, Value)> = candidate.entries().iter().map(|(k, v)| (k.clone(), v.to_value())).collect();
        let built = build_step_settings(kind, &list, (!residue.is_empty()).then_some(residue), None).settings;
        original.keys().filter(|k| !deep_equal(built.get(*k), original.get(*k))).cloned().collect()
    };
    // Friendly fields first; only what they can't reproduce is carried raw.
    for _ in 0..12 {
        let differing = differences(&fields, &residue);
        if differing.is_empty() {
            break;
        }
        let mut changed = false;
        for key in &differing {
            let Some(s) = setting_by_key(kind, key) else { continue };
            if residue.contains_key(key) {
                continue;
            }
            let Some(friendly) = original.get(key).and_then(|raw| to_friendly_value(s, raw)) else { continue };
            if !deep_equal(fields.get(s.name).map(Data::to_value).as_ref(), Some(&friendly)) {
                fields.set(s.name, Data::from_value(&friendly));
                changed = true;
            }
        }
        if !changed {
            for key in &differing {
                residue.insert(key.clone(), original.get(key).cloned().unwrap_or(Value::Null));
            }
        }
    }

    // Leave out what the rest implies (a count that moves the rung, a key carried raw).
    let names: Vec<String> = fields.entries().iter().map(|(k, _)| k.clone()).rev().collect();
    for name in names {
        let mut without = fields.clone();
        without.remove(&name);
        if differences(&without, &residue).is_empty() {
            fields = without;
        }
    }
    (fields, residue)
}

#[derive(Default, Clone, Copy)]
pub struct DecompileOptions {
    /// Leave canvas positions out (by default, those that differ from the automatic layout are kept).
    pub no_positions: bool,
}

/// A graph as a friendly recipe, and warnings. Settings are written in friendly names where they
/// differ from the defaults; what friendly names can't say (an editor-only key, a value this
/// version doesn't know) is kept under the step's `settings`, so compiling the recipe gives the
/// same settings back. A step with no settings keeps its raw `request`. Never fails.
pub fn decompile_pipeline(graph: &Graph, title: Option<&str>, options: DecompileOptions) -> (Data, Vec<String>) {
    let mut warnings = Vec::new();
    let ids: HashSet<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
    let mut steps = Data::map();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut kept: Vec<Edge> = Vec::new();

    for node in &graph.nodes {
        if !seen.insert(node.id.as_str()) {
            warnings.push(say(&node.id, "a second step with this id was left out."));
            continue;
        }
        let mut step = Data::map();
        step.set("kind", Data::str(&node.kind));
        if let Some(l) = node.label.as_deref().filter(|l| !l.is_empty()) {
            step.set("label", Data::str(l));
        }

        // What it follows.
        let mut wires: Vec<(String, String)> = Vec::new();
        for edge in graph.edges.iter().filter(|e| e.target == node.id) {
            if !ids.contains(edge.source.as_str()) {
                warnings.push(say(&node.id, "a connection from a step that is gone was left out."));
                continue;
            }
            if is_node_kind(&node.kind) && input_port(&node.kind, &edge.target_handle).is_none() {
                warnings.push(say(&node.id, &format!("a connection into an input it does not have (\"{}\") was left out.", edge.target_handle)));
                continue;
            }
            let source = graph.node(&edge.source).expect("a known step");
            let r = if Some(edge.source_handle.as_str()) == default_output(&source.kind) { edge.source.clone() } else { format!("{}.{}", edge.source, edge.source_handle) };
            wires.push((edge.target_handle.clone(), r));
            kept.push(edge.clone());
        }
        if wires.len() == 1 && wires[0].0 == "in" {
            step.set("from", Data::str(&wires[0].1));
        } else if !wires.is_empty() {
            let mut by_handle = Data::map();
            for (handle, r) in wires {
                let next = match by_handle.get(&handle) {
                    None => Data::str(r),
                    Some(Data::List(list)) => Data::List([list.clone(), vec![Data::str(r)]].concat()),
                    Some(one) => Data::List(vec![one.clone(), Data::str(r)]),
                };
                by_handle.set(&handle, next);
            }
            step.set("from", by_handle);
        }

        if !is_node_kind(&node.kind) {
            warnings.push(say(&node.id, "its kind is not one this version knows; it is kept as it is but will not compile."));
            if let Some(s) = &node.settings {
                step.set("settings", Data::from_value(&Value::Object(s.clone())));
            }
            if let Some(r) = &node.request {
                step.set("request", Data::from_value(&Value::Object(r.clone())));
            }
            steps.set(&node.id, step);
            continue;
        }

        match &node.settings {
            None => {
                let (known, replaced) = with_known_rig_spec_request(&node.kind, node.request.as_ref());
                if replaced {
                    warnings.push(say(&node.id, RIG_SPEC_REPLACED_MESSAGE));
                }
                step.set("request", Data::from_value(&Value::Object(known.unwrap_or_default())));
                warnings.push(say(&node.id, "it has no editor settings, so its raw request is kept as it is."));
            }
            Some(settings) => {
                let (known, replaced) = with_known_rig_spec(&node.kind, Some(settings));
                if replaced {
                    warnings.push(say(&node.id, RIG_SPEC_REPLACED_MESSAGE));
                }
                let original = known.unwrap_or_default();
                for note in setting_notes(&node.kind, Some(&original)) {
                    warnings.push(say(&node.id, &note.message));
                }
                let (fields, residue) = friendly_settings(&node.kind, &original);
                for (k, v) in fields.entries() {
                    step.set(k, v.clone());
                }
                if !residue.is_empty() {
                    step.set("settings", Data::from_value(&Value::Object(residue)));
                }
            }
        }
        steps.set(&node.id, step);
    }

    let mut doc = Data::map();
    doc.set("version", Data::Num(1.into()));
    if let Some(t) = title {
        doc.set("title", Data::str(t));
    }
    doc.set("steps", steps);

    if !options.no_positions {
        let mut unique_ids = HashSet::new();
        let unique: Vec<Node> = graph.nodes.iter().filter(|n| unique_ids.insert(n.id.as_str())).cloned().collect();
        // Laid out as the compiler will lay it out: the same steps, and only the wires the recipe keeps.
        let auto = auto_layout(&Graph { version: GRAPH_VERSION, nodes: unique.clone(), edges: kept });
        let mut layout = Data::map();
        for node in &unique {
            if let Some(expected) = auto.get(&node.id)
                && node.position != *expected
            {
                let mut p = Data::map();
                p.set("x", Data::from_value(&js::number_value(node.position.0)));
                p.set("y", Data::from_value(&js::number_value(node.position.1)));
                layout.set(&node.id, p);
            }
        }
        if !layout.entries().is_empty() {
            doc.set("layout", layout);
        }
    }
    (doc, warnings)
}

/* --------------------------------------------------------------------------- run changes */

/// The body to change a step's settings for one run (`PATCH /pipeline-runs/:runId/nodes/:nodeId`,
/// or a retry), from friendly fields over what the run's copy holds: the new settings and the
/// request rebuilt from them, with warnings; or the problems with the change. For a draft run's
/// per-run inputs as much as for any other setting. A `settings` field is applied raw.
pub fn run_node_change(graph: &Graph, node_id: &str, fields: &[(String, Value)], allows_custom_face_count: bool) -> Result<(Value, Vec<String>), Vec<Problem>> {
    let Some(node) = graph.node(node_id) else {
        return Err(vec![Problem::new("UNKNOWN_STEP", "There is no such step in this run.").at(node_id)]);
    };
    if !is_node_kind(&node.kind) {
        return Err(vec![Problem::new("UNKNOWN_KIND", "This step is not one Zetta runs.").at(node_id)]);
    }
    if is_seed(&node.kind) {
        return Err(vec![Problem::new("STEP_INVALID", "A run’s seed is chosen when it starts.").at(node_id)]);
    }
    let raw = fields.iter().find(|(k, _)| k == "settings").and_then(|(_, v)| v.as_object()).cloned();
    let friendly: Vec<(String, Value)> = fields.iter().filter(|(k, _)| k != "settings").cloned().collect();
    let base = js::spread(&default_settings(&node.kind), &with_known_rig_spec(&node.kind, node.settings.as_ref()).0.unwrap_or_default());
    let built = build_step_settings(&node.kind, &friendly, raw.as_ref(), Some(base));
    if !built.problems.is_empty() {
        return Err(built.problems.into_iter().map(|p| p.at(node_id)).collect());
    }
    let mut next = graph.clone();
    for n in &mut next.nodes {
        if n.id == node_id {
            n.settings = Some(built.settings.clone());
        }
    }
    let request = with_requests(&next, allows_custom_face_count).node(node_id).and_then(|n| n.request.clone()).unwrap_or_default();
    Ok((json!({ "settings": built.settings, "request": request }), built.notes))
}
