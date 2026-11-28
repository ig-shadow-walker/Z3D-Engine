//! The pipeline recipe compiler: the zetta SDK's `pipeline/` (TypeScript) ported to Rust, so z3d
//! can make, change and draft pipelines, and complete draft runs, without the zetta CLI.
//!
//! A pipeline is a graph of steps (the Studio's own tools) wired from one seed. Each step keeps
//! `settings` (the editor's form state, which the engine never reads) and `request` (what that
//! form builds for the API: the only thing the engine reads). People and agents write the friendly
//! recipe instead (`steps:` keyed by id, `from:` wiring, settings in friendly names), which
//! `compile_pipeline` turns into the graph and `decompile_pipeline` turns back.
//!
//! Every rule, default and message is the SDK's, because the server and the web editor read the
//! same graph: a step z3d saves must send exactly what the Studio would. The modules follow the
//! SDK's files: `catalogue` (every kind of step), `form` (the Generate form's rules), `tools` (the
//! other tools' settings), `settings` (defaults and friendly ↔ stored values), `request` (what each
//! step sends), `rules` (what stops a graph running), `runs` (a run's copy of the graph), `doc`
//! (the friendly recipe) and `schema` (the recipe format, described).
//!
//! JavaScript semantics the SDK leans on (truthiness, `Number()`, `===`) are copied in `js`, so a
//! value of the wrong type is read the way the SDK reads it rather than refused.

pub mod catalogue;
pub mod data;
pub mod doc;
pub mod form;
pub mod js;
pub mod request;
pub mod rules;
pub mod runs;
pub mod schema;
pub mod settings;
pub mod tools;

#[cfg(test)]
mod tests;

use serde_json::{Value, json};

pub use data::Data;
pub use doc::{CompileOptions, compile_pipeline, decompile_pipeline, run_node_change};

/// A JSON object, as settings and requests are kept.
pub type Map = serde_json::Map<String, Value>;

/// The graph format version the API stores.
pub const GRAPH_VERSION: i64 = 1;

/// Limits the server enforces.
pub const MAX_STEPS: usize = 200;
pub const MAX_TITLE: usize = 200;
pub const MAX_LABEL: usize = 80;
pub const MAX_NODE_ID: usize = 64;
pub const MAX_BATCH_SEEDS: usize = 20;
pub const MIN_DRAFT_DESCRIPTION: usize = 3;
pub const MAX_DRAFT_DESCRIPTION: usize = 2000;

/// The sides a multi-view set may name; the front is required.
pub const VIEW_TYPES: [&str; 4] = ["front", "back", "left", "right"];

/// The prefix of Isolate Parts' per-part outputs: `part:<key>`.
pub const PART_HANDLE_PREFIX: &str = "part:";

/// One step of a graph.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    /// A kind this version may not know: kept as it came, and `validate_graph` says so.
    pub kind: String,
    pub position: (f64, f64),
    /// The editor form's own state. Never read by the engine.
    pub settings: Option<Map>,
    /// What the form builds for the API, minus its inputs: the only thing the engine reads.
    pub request: Option<Map>,
    /// A name shown on the canvas.
    pub label: Option<String>,
}

impl Node {
    pub fn new(id: &str, kind: &str) -> Node {
        Node { id: id.to_string(), kind: kind.to_string(), position: (0.0, 0.0), settings: None, request: None, label: None }
    }
}

/// One connection: an output of one step into an input of another.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub id: String,
    pub source: String,
    pub source_handle: String,
    pub target: String,
    pub target_handle: String,
}

impl Edge {
    pub fn new(id: &str, source: &str, source_handle: &str, target: &str, target_handle: &str) -> Edge {
        Edge { id: id.into(), source: source.into(), source_handle: source_handle.into(), target: target.into(), target_handle: target_handle.into() }
    }

    /// `source.handle->target.handle`, as wires are compared.
    pub fn wire(&self) -> String {
        format!("{}.{}->{}.{}", self.source, self.source_handle, self.target, self.target_handle)
    }
}

/// A pipeline graph, as the API stores it.
#[derive(Clone, Debug, PartialEq)]
pub struct Graph {
    pub version: i64,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Default for Graph {
    fn default() -> Self {
        Graph { version: GRAPH_VERSION, nodes: Vec::new(), edges: Vec::new() }
    }
}

impl Graph {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The graph as the API takes it.
    pub fn to_value(&self) -> Value {
        let nodes: Vec<Value> = self
            .nodes
            .iter()
            .map(|n| {
                let mut v = json!({ "id": n.id, "kind": n.kind, "position": { "x": js::number_value(n.position.0), "y": js::number_value(n.position.1) } });
                if let Some(s) = &n.settings {
                    v["settings"] = Value::Object(s.clone());
                }
                if let Some(r) = &n.request {
                    v["request"] = Value::Object(r.clone());
                }
                if let Some(l) = &n.label {
                    v["label"] = json!(l);
                }
                v
            })
            .collect();
        let edges: Vec<Value> = self.edges.iter().map(|e| json!({ "id": e.id, "source": e.source, "sourceHandle": e.source_handle, "target": e.target, "targetHandle": e.target_handle })).collect();
        json!({ "version": self.version, "nodes": nodes, "edges": edges })
    }
}

/// Something wrong with a graph, a recipe or a run's inputs. `code` is stable; `message` is for
/// people; `node_id` names the step and `field` the setting (in the recipe's names).
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub code: String,
    pub node_id: Option<String>,
    pub field: Option<String>,
    pub message: String,
}

impl Problem {
    pub fn new(code: &str, message: impl Into<String>) -> Problem {
        Problem { code: code.into(), node_id: None, field: None, message: message.into() }
    }

    pub fn at(mut self, node_id: impl Into<String>) -> Problem {
        self.node_id = Some(node_id.into());
        self
    }

    pub fn field(mut self, field: impl Into<String>) -> Problem {
        self.field = Some(field.into());
        self
    }

    pub fn to_value(&self) -> Value {
        let mut v = json!({ "code": self.code });
        if let Some(n) = &self.node_id {
            v["nodeId"] = json!(n);
        }
        if let Some(f) = &self.field {
            v["field"] = json!(f);
        }
        v["message"] = json!(self.message);
        v
    }

    /// `node: message`, or the message alone, as the CLI prints problems and warnings.
    pub fn line(&self) -> String {
        match &self.node_id {
            Some(n) if !n.is_empty() => format!("{n}: {}", self.message),
            _ => self.message.clone(),
        }
    }
}

pub fn problems_value(problems: &[Problem]) -> Value {
    Value::Array(problems.iter().map(Problem::to_value).collect())
}
