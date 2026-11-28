//! Pipelines: multi-step recipes (a seed, then steps such as generate, retopology, texturing,
//! rigging), run once or on a batch of seeds, and their runs.
//!
//! The same commands, flags and JSON as the zetta CLI's `pipeline` and `run`: recipes are written
//! in the friendly YAML format (`pipeline schema`), checked here (`pipeline validate`), saved
//! (`pipeline create|update`) or drafted from a description (`pipeline draft`); runs can be made as
//! drafts (`--draft`) whose per-run inputs are given with `run set-input`, and a failed step retried
//! with changed settings (`run step-retry --set`). The recipe compiler is in `recipe`.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::Subcommand;
use serde_json::{Value, json};

use super::client::{self, Client, Req};
use super::jobs;
use super::recipe::doc::{Compiled, DecompileOptions};
use super::recipe::rules::{self, ValidateOptions};
use super::recipe::{self, CompileOptions, Data, Graph, Problem, catalogue, runs, schema};
use super::spend::{self, Decision, SpendArgs};
use super::uploads;
use super::{Out, ZResult, ZettaError, exit, pretty};

/// A batch takes at most this many seeds; more are sent in several batches.
const BATCH_SEEDS: usize = 20;
const VIEW_SIDES: [&str; 4] = ["front", "back", "left", "right"];
const PICTURES: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const TERMINAL_RUNS: [&str; 3] = ["done", "failed", "cancelled"];

const MAKE_ONE: &str = "Make one with `z3d zetta pipeline draft \"<what it should do>\"` or `z3d zetta pipeline create --file recipe.yaml` (the format: `z3d zetta pipeline schema`).";

#[derive(clap::Args, Clone, Debug, Default)]
pub struct WaitArgs {
    /// Wait for the runs to finish (or need the person) before returning.
    #[arg(long)]
    pub wait: bool,
    /// Stop waiting after this long (90s, 10m): exit code 10, the runs go on.
    #[arg(long)]
    pub timeout: Option<String>,
    /// When done, download the final models into this folder (waits).
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// When downloading: only these formats (glb, fbx, ...; repeat).
    #[arg(long = "format")]
    pub formats: Vec<String>,
}

/// `--output text` prints for a person even when piped (to save a recipe to a file); `json` always
/// prints JSON.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct OutputArg {
    /// text (a recipe as YAML, even when piped into a file) or json.
    #[arg(long, value_parser = ["text", "json"])]
    pub output: Option<String>,
}

impl OutputArg {
    fn apply(&self, out: Out) -> Out {
        match self.output.as_deref() {
            Some("text") => Out { json: false },
            Some("json") => Out { json: true },
            _ => out,
        }
    }
}

#[derive(Subcommand, Clone, Debug)]
pub enum PipelineCommand {
    /// The account's pipelines: steps, last run and run counts.
    List,
    /// One pipeline as an editable recipe (YAML for a person). Save it with `--output text`
    /// redirected into recipe.yaml, edit, then `pipeline update <id> --file recipe.yaml`.
    Get {
        id: u64,
        /// The stored graph instead of the recipe.
        #[arg(long)]
        raw: bool,
        #[command(flatten)]
        output: OutputArg,
    },
    /// The recipe format: its JSON Schema, every step kind with its settings, and examples. Free;
    /// needs no connection.
    Schema {
        #[command(flatten)]
        output: OutputArg,
    },
    /// Describe a recipe in your own words: an AI drafts it (or changes one) and prints it as a
    /// recipe. Uses AI tokens and needs a paid plan (at most 10 a minute). Nothing is saved unless
    /// --create or --update.
    Draft {
        /// What the recipe should do, or what to change (3–2,000 characters).
        description: String,
        /// Change this recipe instead of drafting a new one: a pipeline id or a recipe file.
        #[arg(long)]
        from: Option<String>,
        /// Save the drafted recipe as a new pipeline.
        #[arg(long)]
        create: bool,
        /// Save the drafted recipe over this pipeline (also the recipe changed, unless --from says
        /// otherwise).
        #[arg(long, value_name = "ID")]
        update: Option<u64>,
        /// The title --create or --update saves (default: the drafted title; --update keeps a
        /// pipeline's own title).
        #[arg(long)]
        title: Option<String>,
        #[command(flatten)]
        output: OutputArg,
    },
    /// Check a recipe file (or a saved pipeline) without saving or spending anything: here, and
    /// priced on the server when connected. Exit 2 when it isn't runnable.
    Validate {
        /// A recipe file (.yaml or .json; - reads stdin) or a pipeline id.
        target: Option<String>,
        /// The recipe file (the same as giving it as the target).
        #[arg(long)]
        file: Option<String>,
    },
    /// Price one run of a pipeline or a recipe file, step by step (free).
    Estimate {
        /// A pipeline id or a recipe file.
        target: String,
        /// Multiply by this many runs (seeds, or sets of pictures of each side).
        #[arg(long)]
        seeds: Option<u64>,
    },
    /// Save a new pipeline from a recipe file (see `pipeline schema`).
    Create {
        /// The recipe (.yaml or .json): the friendly format, or a raw graph. - reads stdin.
        #[arg(long)]
        file: String,
        /// The title (instead of the file's).
        #[arg(long)]
        title: Option<String>,
    },
    /// Replace a pipeline's steps from a recipe file, or rename it.
    Update {
        id: u64,
        /// The recipe with the new steps (- reads stdin).
        #[arg(long)]
        file: Option<String>,
        /// The new title.
        #[arg(long)]
        title: Option<String>,
    },
    /// A pipeline's recent runs.
    Runs { id: u64 },
    /// Run a pipeline on one seed: a picture file, image:<id>, an asset id or a .glb, or pictures of
    /// each side (--views, or a folder holding front.png …). Paid, unless --draft.
    Run {
        id: u64,
        /// The seed.
        seed: Option<String>,
        /// For a pipeline that starts from pictures of each side: front=a.png,back=b.png,... (front
        /// first; image:<id> works too).
        #[arg(long)]
        views: Vec<String>,
        /// auto runs every step; manual waits for each step to be run.
        #[arg(long, default_value = "auto", value_parser = ["auto", "manual"])]
        mode: String,
        /// Make the run as a draft: give its per-run inputs (`run set-input`), then `run start`.
        #[arg(long)]
        draft: bool,
        #[command(flatten)]
        spend: SpendArgs,
        #[command(flatten)]
        wait: WaitArgs,
    },
    /// Run a pipeline once per seed: pictures, folders, asset ids, image:<id>, or sets of pictures
    /// of each side (repeat --views, or a folder of folders holding front.png). Over 20 seeds go in
    /// several batches; the total price is checked first. Paid, unless --draft.
    Batch {
        id: u64,
        /// The seeds.
        seeds: Vec<String>,
        /// Sets of pictures of each side: --views front=a.png,back=b.png (repeat; a new front
        /// starts the next set).
        #[arg(long)]
        views: Vec<String>,
        #[arg(long, default_value = "auto", value_parser = ["auto", "manual"])]
        mode: String,
        /// Make the runs as drafts: give per-run inputs (`run set-input`), then `run start`.
        #[arg(long)]
        draft: bool,
        #[command(flatten)]
        spend: SpendArgs,
        #[command(flatten)]
        wait: WaitArgs,
    },
    /// Copy a pipeline.
    Duplicate { id: u64 },
    /// Delete a pipeline (its finished models stay in the library).
    Delete {
        id: u64,
        /// Delete without asking.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand, Clone, Debug)]
pub enum RunCommand {
    /// A run: every step, its status and its asset, and what (if anything) waits on the person.
    Get { id: u64 },
    /// Wait until a run finishes or needs the person (a parts review, a manual step, a draft's
    /// inputs). Exit 0 when done or waiting on them, 9 if it failed, 10 when --timeout passed first.
    Wait {
        id: u64,
        /// Stop waiting after this long (90s, 10m).
        #[arg(long)]
        timeout: Option<String>,
        /// When done, download its final models into this folder.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Download every model a run made.
    Outputs {
        id: u64,
        /// The folder to save into (default: here).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Only these formats (glb, fbx, ...; repeat).
        #[arg(long = "format")]
        formats: Vec<String>,
        /// Only the last step of each branch.
        #[arg(long)]
        final_only: bool,
    },
    /// Start a draft run, after its per-run inputs are set. Paid (the rest of its estimate).
    Start {
        id: u64,
        #[command(flatten)]
        spend: SpendArgs,
    },
    /// Pause a run after the steps already running.
    Pause { id: u64 },
    /// Resume a paused run. Paid (the rest of its estimate).
    Resume {
        id: u64,
        #[command(flatten)]
        spend: SpendArgs,
    },
    /// Manual mode: run every step that is ready. Paid.
    Continue {
        id: u64,
        #[command(flatten)]
        spend: SpendArgs,
    },
    /// Cancel a run (steps not started aren't charged).
    Cancel { id: u64 },
    /// Switch a run between auto and manual.
    Mode {
        id: u64,
        #[arg(value_parser = ["auto", "manual"])]
        mode: String,
    },
    /// Set a step's per-run input or settings before it runs (a draft's texture description, an
    /// edit instruction, pictures of each side), in the recipe's setting names.
    SetInput {
        id: u64,
        /// The step's id, as in the recipe.
        step: String,
        /// The instruction or description for this run (AI edit, AI texturing).
        #[arg(long)]
        prompt: Option<String>,
        /// A reference picture for this run (AI texturing): a file or image:<id>.
        #[arg(long)]
        reference: Option<String>,
        /// Pictures of each side for this run (Multi-view - AI texturing):
        /// front=a.png,back=b.png,left=c.png,right=d.png; front required, image:<id> works too.
        #[arg(long)]
        views: Vec<String>,
        /// Any other setting as key=value, in the recipe's names (repeat).
        #[arg(long)]
        set: Vec<String>,
    },
    /// Manual mode: run one waiting step. Paid.
    StepRun {
        id: u64,
        /// The step's numeric id (from `z3d zetta run get`).
        step_id: u64,
        #[command(flatten)]
        spend: SpendArgs,
    },
    /// Retry a failed step, as it was or with changed settings. Paid.
    StepRetry {
        id: u64,
        /// The failed step's numeric id.
        step_id: u64,
        /// A changed setting as key=value, in the recipe's names (repeat): quality=ultra.
        #[arg(long)]
        set: Vec<String>,
        #[command(flatten)]
        spend: SpendArgs,
    },
    /// Choose which isolated parts to keep (an Isolate Parts review).
    ConfirmParts {
        id: u64,
        /// The Isolate Parts step's numeric id.
        step_id: u64,
        /// Part keys to keep (shown in the step's review; repeat or comma-separate, at most 16).
        #[arg(long, value_delimiter = ',')]
        keys: Vec<String>,
        /// Extra parts to ask for, by name (at most 16).
        #[arg(long, value_delimiter = ',')]
        extra: Vec<String>,
    },
    /// Delete a finished, cancelled or draft run (its models stay in the library).
    Delete {
        id: u64,
        #[arg(long)]
        yes: bool,
    },
}

fn seed_words(kind: &str) -> &'static str {
    match kind {
        "model" => "a model",
        "views" => "pictures of each side",
        _ => "a picture",
    }
}

/* ---------------------------------------------------------------------------- recipes */

/// A recipe as read from a file: its graph, its title, and what compiling it assumed or changed.
pub struct Recipe {
    pub graph: Graph,
    pub title: Option<String>,
    pub warnings: Vec<String>,
}

/// Problems as one error (PIPELINE_NOT_RUNNABLE, exit 2), each pinned to its step.
pub fn problems_error(problems: &[Problem], what: &str) -> ZettaError {
    let lines: Vec<String> = problems.iter().map(Problem::line).collect();
    ZettaError::new("PIPELINE_NOT_RUNNABLE", format!("{what}: {}", lines.join(" "))).details(json!({ "problems": recipe::problems_value(problems) }))
}

/// Reads a recipe: the friendly format (`steps:`) or a raw graph (`nodes:`/`edges:`), YAML or
/// JSON, from a file or (`-`) stdin. A raw graph is read as the server reads one.
pub fn read_recipe(path: &str) -> ZResult<Recipe> {
    let (name, text, is_json) = if path == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        ("stdin".to_string(), text, false)
    } else {
        let full = Path::new(path);
        if !full.is_file() {
            return Err(ZettaError::new("FILE_NOT_FOUND", format!("No such file: {path}")));
        }
        let text = std::fs::read_to_string(full)?;
        (file_name(path), text, path.to_ascii_lowercase().ends_with(".json"))
    };
    let data = if is_json { Data::from_json(&text) } else { Data::from_yaml(&text) }.map_err(|e| ZettaError::usage(format!("{name} is not valid {}: {e}", if is_json { "JSON" } else { "YAML" })))?;
    if data.get("nodes").is_some() {
        return Ok(Recipe { graph: rules::parse_graph(&data.to_value()), title: None, warnings: Vec::new() });
    }
    match recipe::compile_pipeline(&data, CompileOptions { validate: false, ..CompileOptions::default() }) {
        Compiled::Ok { graph, title, warnings } => Ok(Recipe { graph, title, warnings }),
        Compiled::Refused { problems, .. } => Err(problems_error(&problems, &format!("{name} is not a valid pipeline"))),
    }
}

/// A pipeline id (`12`), or None for a recipe file.
fn pipeline_id(target: &str) -> Option<u64> {
    (!target.is_empty() && target.chars().all(|c| c.is_ascii_digit())).then(|| target.parse().ok()).flatten()
}

/// A pipeline's graph by id, or a recipe file's (with its warnings).
fn graph_of(client: Option<&Client>, target: &str) -> ZResult<(Graph, Vec<String>)> {
    match pipeline_id(target) {
        Some(id) => {
            let client = client.ok_or_else(|| ZettaError::new("NOT_CONNECTED", "Z3D isn't connected to a Zetta 3D account.").hint("Ask the person to run `z3d connect zetta`, or check a recipe file instead."))?;
            Ok((rules::parse_graph(&client.get(&format!("/pipelines/{id}"))?["graph"]), Vec::new()))
        }
        None => read_recipe(target).map(|r| (r.graph, r.warnings)),
    }
}

/// What each run of a graph gives it: its seed, and the steps set on each run.
pub fn each_run_gives(graph: &Graph) -> Vec<String> {
    let mut gives = Vec::new();
    if let Some(seed) = rules::seed_type(graph) {
        gives.push(if seed == "views" { "pictures of each side, a front one at least (the seed)".to_string() } else { format!("a {seed} (the seed)") });
    }
    for node in graph.nodes.iter().filter(|n| rules::per_run_in(graph, n)) {
        let what = match node.kind.as_str() {
            "texture_multiview" => "pictures of each side",
            "texture" => "a texture description or reference picture",
            _ => "an edit instruction",
        };
        gives.push(format!("{}: {what} (on a draft run: z3d zetta run set-input)", node.id));
    }
    gives
}

fn strings(items: &[String]) -> Data {
    Data::List(items.iter().map(Data::str).collect())
}

/// A pipeline as `pipeline get` shows it: its recipe (`doc`), what it starts from and what each run
/// gives it.
fn summarize_pipeline(record: &Value) -> Data {
    let graph = rules::parse_graph(&record["graph"]);
    let (doc, _) = recipe::decompile_pipeline(&graph, record["title"].as_str(), DecompileOptions::default());
    let mut v = Data::map();
    v.set("id", Data::from_value(&record["id"]));
    v.set("title", Data::from_value(&record["title"]));
    v.set("steps", Data::Num(record["graph"]["nodes"].as_array().map_or(0, Vec::len).into()));
    v.set("seed", rules::seed_type(&graph).map_or(Data::Null, Data::str));
    v.set("eachRunGives", strings(&each_run_gives(&graph)));
    v.set("problems", Data::from_value(record.get("problems").filter(|p| !p.is_null()).unwrap_or(&json!([]))));
    v.set("doc", doc);
    v.set("updatedAt", Data::from_value(&record["updatedAt"]));
    v
}

fn yaml(d: Option<&Data>) -> String {
    d.map(Data::to_yaml).unwrap_or_default().trim_end().to_string()
}

fn render_pipeline(v: &Data) -> String {
    let title = v.get("title").and_then(Data::as_str).map(|t| format!(" — {t}")).unwrap_or_default();
    let starts = v.get("seed").and_then(Data::as_str).map_or("nothing", seed_words);
    let mut lines = vec![format!("# Pipeline #{}{title} ({} steps, starts from {starts})", v.get("id").map(Data::to_json).unwrap_or_default(), v.get("steps").map(Data::to_json).unwrap_or_default())];
    let problems: Vec<String> = v.get("problems").map(Data::to_value).and_then(|p| p.as_array().cloned()).unwrap_or_default().iter().map(|p| p["message"].as_str().unwrap_or("").to_string()).collect();
    if !problems.is_empty() {
        lines.push(format!("# problems: {}", problems.join("; ")));
    }
    lines.push(yaml(v.get("doc")));
    lines.join("\n")
}

/// Prices one run of a pipeline (by id) or a recipe file.
pub fn estimate(client: &Client, target: &str, seeds: Option<u64>) -> ZResult<Value> {
    let (graph, _) = graph_of(Some(client), target)?;
    let e = client.post("/pipelines/estimate", Req::body(json!({ "graph": graph.to_value() })))?;
    let runs = seeds.unwrap_or(1).max(1);
    let per = e["credits"].as_u64().unwrap_or(0);
    Ok(json!({ "creditsPerRun": per, "runs": runs, "totalCredits": per * runs, "startsFrom": rules::seed_type(&graph), "lines": e["lines"], "perPart": e["perPart"], "problems": e.get("problems").cloned().unwrap_or(json!([])) }))
}

/// `pipeline validate`: the recipe's problems found here and, when connected, on the server (which
/// also prices it). Exit 2 when it isn't runnable.
fn validate(client: Option<&Client>, target: &str, out: Out) -> ZResult<u8> {
    let (graph, recipe_warnings) = graph_of(client, target)?;
    let (local, warnings) = rules::check_graph(&graph, ValidateOptions::default());
    let mut problems = local;
    let mut credits = Value::Null;
    match client {
        Some(client) => {
            let server = client.post("/pipelines/estimate", Req::body(json!({ "graph": graph.to_value() })))?;
            credits = server["credits"].clone();
            for p in server["problems"].as_array().into_iter().flatten() {
                problems.push(rules::problem_from_server(p["nodeId"].as_str(), p["message"].as_str().unwrap_or("")));
            }
        }
        None => out.note("Checked here only: connect (`z3d connect zetta`) to check it on the server and price it too."),
    }
    let mut unique: Vec<Problem> = Vec::new();
    for p in problems {
        if !unique.iter().any(|q| q.message == p.message && q.node_id == p.node_id) {
            unique.push(p);
        }
    }
    let all_warnings: Vec<String> = recipe_warnings.into_iter().chain(warnings.iter().map(Problem::line)).collect();
    let mut v = Data::map();
    v.set("valid", Data::Bool(unique.is_empty()));
    v.set("problems", Data::from_value(&recipe::problems_value(&unique)));
    v.set("warnings", strings(&all_warnings));
    v.set("creditsPerRun", Data::from_value(&credits));
    v.set("startsFrom", rules::seed_type(&graph).map_or(Data::Null, Data::str));
    v.set("eachRunGives", strings(&each_run_gives(&graph)));
    if !unique.is_empty() {
        v.set("exitCode", Data::Num(exit::USAGE.into()));
    }
    out.result_raw(&v.to_json(), || {
        let mut lines = vec![if !unique.is_empty() {
            "Not runnable:".to_string()
        } else if credits.is_null() {
            "Valid.".to_string()
        } else {
            format!("Valid. About {credits} credits per run.")
        }];
        lines.extend(unique.iter().map(|p| format!("  ✗ {}", p.line())));
        lines.extend(all_warnings.iter().map(|w| format!("  ! {w}")));
        lines.extend(each_run_gives(&graph).iter().map(|g| format!("  each run gives: {g}")));
        lines.join("\n")
    });
    Ok(if unique.is_empty() { exit::OK } else { exit::USAGE })
}

/// `pipeline schema`: the recipe format, every offered step kind and the examples.
fn schema_value() -> Data {
    let mut v = Data::map();
    v.set("schema", Data::from_value(&schema::json_schema()));
    v.set("steps", Data::List(catalogue::offered_kinds().into_iter().filter_map(catalogue::spec).map(|s| Data::from_value(&s.to_value())).collect()));
    let examples = schema::examples()
        .into_iter()
        .map(|(name, description, doc)| {
            let mut e = Data::map();
            e.set("name", Data::str(name));
            e.set("description", Data::str(description));
            e.set("doc", doc);
            e
        })
        .collect();
    v.set("examples", Data::List(examples));
    v
}

fn render_schema() -> String {
    let mut lines = vec!["Recipe format (the full JSON Schema and every step kind: z3d zetta pipeline schema --json). Steps:".to_string()];
    for group in ["seed", "picture", "make", "refine"] {
        let kinds: Vec<String> = catalogue::all().iter().filter(|s| s.offered && s.group == group).map(|s| format!("{} ({})", s.kind, s.label)).collect();
        lines.push(format!("  {group}: {}", kinds.join(", ")));
    }
    lines.push("One picture goes to generate_3d / generate_smart_3d; pictures of each side (seed_views, draw_views) to the *_multiview steps.".into());
    lines.push("Examples:".into());
    for (name, description, doc) in schema::examples() {
        lines.push(format!("\n# {name}: {description}\n{}", yaml(Some(&doc))));
    }
    lines.join("\n")
}

fn warn_all(out: Out, warnings: &[String]) {
    for w in warnings {
        out.note(&format!("Note: {w}"));
    }
}

/// `pipeline create` and `pipeline update`: the recipe compiled, checked, then saved.
fn save_recipe(client: &Client, id: Option<u64>, file: Option<&str>, title: Option<String>, out: Out) -> ZResult<Data> {
    let recipe = file.map(read_recipe).transpose()?;
    if let Some(r) = &recipe {
        warn_all(out, &r.warnings);
        let problems = rules::validate_graph(&r.graph, ValidateOptions::default());
        if !problems.is_empty() {
            return Err(problems_error(&problems, "The recipe is not runnable yet"));
        }
    }
    let mut body = json!({});
    if let Some(t) = title.or_else(|| recipe.as_ref().and_then(|r| r.title.clone())).filter(|t| !t.is_empty()) {
        if recipe::js::length(&t) > recipe::MAX_TITLE {
            return Err(ZettaError::usage("A title is at most 200 characters."));
        }
        body["title"] = json!(t);
    }
    if let Some(r) = &recipe {
        body["graph"] = r.graph.to_value();
    }
    let record = match id {
        Some(id) => client.patch(&format!("/pipelines/{id}"), Req::body(body))?,
        None => client.post("/pipelines", Req::body(body).once())?,
    };
    Ok(summarize_pipeline(&record))
}

fn is_untitled(title: Option<&str>) -> bool {
    title.is_none_or(|t| t.trim().is_empty() || t == "Untitled pipeline")
}

/// The draft request's input.
pub struct DraftInput {
    pub description: String,
    pub from: Option<String>,
    pub create: bool,
    pub update: Option<u64>,
    pub title: Option<String>,
}

/// `pipeline draft`: an AI drafts a recipe from a description (or changes one) on the server; it
/// comes back naming only what each step changes, so the Studio's defaults fill the rest and the
/// requests are built here, as the editor does. Charges AI tokens (not credits; there's no price
/// to show first, as in the zetta CLI); saves only with --create or --update.
pub fn draft(client: &Client, input: DraftInput, out: Out) -> ZResult<Data> {
    if input.create && input.update.is_some() {
        return Err(ZettaError::usage("Give --create or --update, not both."));
    }
    if input.title.is_some() && !input.create && input.update.is_none() {
        return Err(ZettaError::usage("--title names the pipeline that --create or --update saves."));
    }
    let length = recipe::js::length(&input.description);
    if length < recipe::MIN_DRAFT_DESCRIPTION || input.description.trim().chars().count() < recipe::MIN_DRAFT_DESCRIPTION {
        return Err(ZettaError::usage("Describe the recipe in at least 3 characters."));
    }
    if length > recipe::MAX_DRAFT_DESCRIPTION {
        return Err(ZettaError::usage("Describe the recipe in at most 2,000 characters."));
    }
    let description = input.description.trim().to_string();

    // The recipe being changed, if any: a saved pipeline or a recipe file.
    let from = input.from.clone().or_else(|| input.update.map(|id| id.to_string()));
    let mut base: Option<(Graph, Option<String>, String)> = None;
    if let Some(from) = &from {
        base = Some(match pipeline_id(from) {
            Some(id) => {
                let record = client.get(&format!("/pipelines/{id}"))?;
                (rules::parse_graph(&record["graph"]), record["title"].as_str().map(str::to_string), format!("pipeline #{id}"))
            }
            None => {
                let r = read_recipe(from)?;
                warn_all(out, &r.warnings);
                (r.graph, r.title, file_name(from))
            }
        });
    }
    // A recipe with nothing but its seed is drafted afresh, as the Studio does.
    let editing = base.as_ref().filter(|(g, _, _)| g.nodes.iter().any(|n| !catalogue::is_seed(&n.kind)));
    out.note(&match editing {
        Some((_, _, label)) => format!("Changing {label}..."),
        None => "Drafting the recipe...".to_string(),
    });
    let mut body = json!({ "description": description });
    if let Some((g, _, _)) = editing {
        body["graph"] = g.to_value();
    }
    let drafted = client.post("/pipelines/draft", Req::body(body).once().timeout(180))?;
    let drafted_title = drafted["title"].as_str().unwrap_or("").to_string();

    // The server names only what each step changes: the Studio's defaults fill the rest, then the
    // requests are built.
    let mut parsed = rules::parse_graph(&drafted["graph"]);
    for node in &mut parsed.nodes {
        if catalogue::is_node_kind(&node.kind) {
            node.settings = Some(recipe::settings::settings_with_defaults(&node.kind, node.settings.as_ref()));
        }
    }
    let graph = recipe::request::with_requests(&parsed, true);
    let (problems, warnings) = rules::check_graph(&graph, ValidateOptions::default());
    let (doc, doc_warnings) = recipe::decompile_pipeline(&graph, Some(&drafted_title), DecompileOptions::default());

    let mut saved: Option<(Value, &str)> = None;
    if input.create {
        let title = input.title.clone().unwrap_or_else(|| drafted_title.clone());
        let record = client.post("/pipelines", Req::body(json!({ "title": title, "graph": graph.to_value() })).once())?;
        saved = Some((record, "created"));
    } else if let Some(id) = input.update {
        let current = match base.as_ref().filter(|_| from.as_deref() == Some(&id.to_string())) {
            Some((_, title, _)) => title.clone(),
            None => client.get(&format!("/pipelines/{id}"))?["title"].as_str().map(str::to_string),
        };
        let title = input.title.clone().or_else(|| is_untitled(current.as_deref()).then(|| drafted_title.clone()));
        let mut body = json!({ "graph": graph.to_value() });
        if let Some(t) = title.filter(|t| !t.is_empty()) {
            body["title"] = json!(t);
        }
        let record = client.patch(&format!("/pipelines/{id}"), Req::body(body))?;
        saved = Some((record, "updated"));
    }
    if !problems.is_empty() {
        let lines: Vec<String> = problems.iter().map(Problem::line).collect();
        out.note(&format!("Note: the drafted recipe has {} thing(s) to fix before it can run: {}", problems.len(), lines.join(" ")));
    }

    let mut v = Data::map();
    v.set("title", Data::str(&drafted_title));
    v.set("summary", Data::from_value(drafted.get("summary").unwrap_or(&Value::Null)));
    if let Some((_, _, label)) = editing {
        v.set("editedFrom", Data::str(label));
    }
    v.set("recipe", doc);
    v.set("problems", Data::from_value(&recipe::problems_value(&problems)));
    let all_warnings: Vec<String> = warnings.iter().map(Problem::line).chain(doc_warnings).collect();
    v.set("warnings", strings(&all_warnings));
    v.set("eachRunGives", strings(&each_run_gives(&graph)));
    let next = match &saved {
        Some((record, action)) => {
            let mut p = Data::map();
            p.set("id", Data::from_value(&record["id"]));
            p.set("title", Data::from_value(&record["title"]));
            p.set("action", Data::str(*action));
            v.set("pipeline", p);
            format!("z3d zetta pipeline estimate {}", record["id"])
        }
        None => "save it (z3d zetta pipeline draft … --output text, into recipe.yaml), then z3d zetta pipeline create --file recipe.yaml — or run the draft again with --create".to_string(),
    };
    v.set("next", Data::str(next));
    Ok(v)
}

fn render_draft(v: &Data) -> String {
    let text = |key: &str| v.get(key).and_then(Data::as_str).unwrap_or("").to_string();
    let mut lines = vec![format!("# {}{}", text("title"), v.get("editedFrom").and_then(Data::as_str).map(|f| format!(" (changed from {f})")).unwrap_or_default())];
    if !text("summary").is_empty() {
        lines.push(format!("# {}", text("summary")));
    }
    for p in v.get("problems").map(Data::to_value).and_then(|p| p.as_array().cloned()).unwrap_or_default() {
        let at = p["nodeId"].as_str().map(|n| format!("{n}: ")).unwrap_or_default();
        lines.push(format!("# to fix: {at}{}", p["message"].as_str().unwrap_or("")));
    }
    for key in ["warnings", "eachRunGives"] {
        let label = if key == "warnings" { "note" } else { "each run gives" };
        for w in v.get(key).map(Data::to_value).and_then(|w| w.as_array().cloned()).unwrap_or_default() {
            lines.push(format!("# {label}: {}", w.as_str().unwrap_or("")));
        }
    }
    lines.push(yaml(v.get("recipe")));
    lines.push(match v.get("pipeline") {
        Some(p) => format!("# {} pipeline #{}. Next: {}", if p.get("action").and_then(Data::as_str) == Some("created") { "Saved as" } else { "Saved over" }, p.get("id").map(Data::to_json).unwrap_or_default(), text("next")),
        None => format!("# next: {}", text("next")),
    });
    lines.join("\n")
}

/// A seed argument before upload.
#[derive(Clone, Debug, PartialEq)]
pub enum SeedArg {
    Value(String),
    Views(ViewSet),
}

/// One run's pictures of each side, and its name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewSet {
    pub views: BTreeMap<String, String>,
    pub name: Option<String>,
}

/// Pictures, folders of pictures and .glb files, asset ids and image:<id>, expanded.
pub fn expand_seeds(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let path = Path::new(value);
        if path.is_dir() && !is_id(value) {
            let mut names: Vec<PathBuf> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.path()).collect();
            names.sort();
            for p in names {
                let ext = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
                if PICTURES.contains(&ext.as_str()) || ext == "glb" {
                    out.push(p.display().to_string());
                }
            }
        } else {
            out.push(value.clone());
        }
    }
    out
}

fn is_id(value: &str) -> bool {
    let v = value.strip_prefix("asset:").or_else(|| value.strip_prefix("image:")).unwrap_or(value);
    !v.is_empty() && v.chars().all(|c| c.is_ascii_digit())
}

fn side_item(item: &str) -> Option<(String, String)> {
    let (side, picture) = item.trim().split_once('=')?;
    let side = side.trim().to_ascii_lowercase();
    VIEW_SIDES.contains(&side.as_str()).then(|| (side, picture.trim().to_string()))
}

/// The picture of `side` in a folder (side.png/.jpg/.jpeg/.webp).
fn picture_in(dir: &Path, side: &str) -> Option<String> {
    PICTURES.iter().map(|ext| dir.join(format!("{side}.{ext}"))).find(|p| p.is_file()).map(|p| p.display().to_string())
}

fn set_from_folder(dir: &Path) -> Option<ViewSet> {
    let front = picture_in(dir, "front")?;
    let mut views = BTreeMap::new();
    views.insert("front".to_string(), front);
    for side in &VIEW_SIDES[1..] {
        if let Some(p) = picture_in(dir, side) {
            views.insert((*side).to_string(), p);
        }
    }
    Some(ViewSet { views, name: dir.file_name().map(|n| n.to_string_lossy().to_string()) })
}

/// Sets of pictures of each side from `side=picture` items (commas and repeats read the same; a
/// new front starts the next set), folders holding front.png, or folders of such folders.
pub fn expand_view_sets(positional: &[String], flags: &[String]) -> ZResult<Vec<ViewSet>> {
    let mut sets: Vec<ViewSet> = Vec::new();
    let mut items: Vec<String> = Vec::new();
    for value in positional {
        let path = Path::new(value);
        if path.is_dir() {
            if let Some(set) = set_from_folder(path) {
                sets.push(set);
            } else {
                let mut subs: Vec<PathBuf> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                subs.sort();
                let found: Vec<ViewSet> = subs.iter().filter_map(|d| set_from_folder(d)).collect();
                if found.is_empty() {
                    return Err(ZettaError::usage(format!("{value} holds no front picture (front.png, .jpg or .webp), nor folders that do.")));
                }
                sets.extend(found);
            }
        } else {
            items.extend(value.split(',').map(str::to_string));
        }
    }
    for flag in flags {
        items.extend(flag.split(',').map(str::to_string));
    }
    let mut current: Option<ViewSet> = None;
    for item in items.iter().filter(|i| !i.trim().is_empty()) {
        let Some((side, picture)) = side_item(item) else {
            return Err(ZettaError::usage(format!("\"{item}\" should be side=picture (front, back, left or right).")));
        };
        if side == "front" {
            if let Some(done) = current.take() {
                sets.push(done);
            }
            current = Some(ViewSet { name: Path::new(&picture).file_stem().map(|s| s.to_string_lossy().to_string()), ..ViewSet::default() });
        }
        let Some(set) = current.as_mut() else {
            return Err(ZettaError::usage("Each set of pictures starts with its front: front=a.png,back=b.png."));
        };
        if set.views.insert(side.clone(), picture).is_some() {
            return Err(ZettaError::usage(format!("The {side} picture is given twice in one set.")));
        }
    }
    if let Some(done) = current {
        sets.push(done);
    }
    Ok(sets)
}

/// Uploads each local picture once, however many sets use it.
type UploadCache = BTreeMap<PathBuf, String>;

fn upload_picture(client: &Client, value: &str, cache: &mut UploadCache) -> ZResult<String> {
    let full = std::fs::canonicalize(value).map_err(|e| ZettaError::new("FILE_NOT_FOUND", format!("Couldn't read {value}: {e}")))?;
    if let Some(key) = cache.get(&full) {
        return Ok(key.clone());
    }
    let (bytes, kind) = uploads::read_local(&full)?;
    uploads::check_engine_picture(&full, &bytes, kind)?;
    let uploaded = uploads::upload(client, &bytes, kind.content_type(), Some(kind.extension()))?;
    cache.insert(full, uploaded.key.clone());
    Ok(uploaded.key)
}

fn file_name(value: &str) -> String {
    Path::new(value).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| value.to_string())
}

/// One seed as the API takes it.
fn seed_for(client: &Client, value: &str, kind: &str, cache: &mut UploadCache) -> ZResult<Value> {
    if let Some(id) = value.strip_prefix("image:").filter(|v| v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty()) {
        if kind != "picture" {
            return Err(ZettaError::usage(format!("{value} is a picture, but this pipeline starts from a model.")));
        }
        return Ok(json!({ "gen2dPostId": id.parse::<u64>().unwrap_or(0) }));
    }
    let asset = value.strip_prefix("asset:").unwrap_or(value);
    if !asset.is_empty() && asset.chars().all(|c| c.is_ascii_digit()) {
        if kind != "model" {
            return Err(ZettaError::usage(format!("{value} is a model, but this pipeline starts from a picture.")));
        }
        return Ok(json!({ "gen3dPostId": asset.parse::<u64>().unwrap_or(0) }));
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return Err(ZettaError::usage(format!("{value}: give a local file, image:<id> or an asset id.")));
    }
    if kind == "model" {
        if !value.to_ascii_lowercase().ends_with(".glb") {
            return Err(ZettaError::usage(format!("{value}: a model seed is an asset id or a .glb file.")));
        }
        let (bytes, k) = uploads::read_local(Path::new(value))?;
        let uploaded = uploads::upload(client, &bytes, k.content_type(), Some("glb"))?;
        let title = file_name(value).trim_end_matches(".glb").trim_end_matches(".GLB").to_string();
        let generation = uploads::register(client, &uploaded.key, uploaded.bytes, Some(&title))?;
        let id = generation["generation"]["id"].clone();
        return Ok(json!({ "gen3dPostId": id }));
    }
    let key = upload_picture(client, value, cache)?;
    Ok(json!({ "uploadKey": key, "name": file_name(value) }))
}

/// One side's picture of a multi-view set: a library picture, or a local file uploaded once.
fn view_picture(client: &Client, side: &str, value: &str, cache: &mut UploadCache) -> ZResult<Value> {
    if let Some(id) = value.strip_prefix("image:") {
        return Ok(json!({ "viewType": side, "gen2dPostId": id.parse::<u64>().map_err(|_| ZettaError::usage(format!("{side}={value} isn't image:<id>.")))? }));
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return Err(ZettaError::usage(format!("{side}={value}: give a local file or image:<id>.")));
    }
    let key = upload_picture(client, value, cache)?;
    Ok(json!({ "viewType": side, "uploadKey": key, "name": file_name(value) }))
}

fn view_seed_for(client: &Client, set: &ViewSet, cache: &mut UploadCache) -> ZResult<Value> {
    let mut views = Vec::new();
    for side in VIEW_SIDES {
        if let Some(value) = set.views.get(side) {
            views.push(view_picture(client, side, value, cache)?);
        }
    }
    let mut seed = json!({ "views": views });
    if let Some(name) = &set.name {
        seed["name"] = json!(name);
    }
    Ok(seed)
}

/// The seeds a run or batch was given, checked against what the pipeline starts from.
pub fn plan_seeds(kind: &str, seeds: &[String], views: &[String], pipeline: u64) -> ZResult<Vec<SeedArg>> {
    if kind == "views" {
        let sets = expand_view_sets(seeds, views)?;
        if sets.is_empty() {
            return Err(ZettaError::usage(format!("Pipeline #{pipeline} starts from pictures of each side: give --views front=a.png,back=b.png, a folder holding front.png, or a folder of such folders.")));
        }
        if let Some(bad) = sets.iter().find(|s| !s.views.contains_key("front")) {
            return Err(ZettaError::usage(format!("Every set needs a front picture ({:?} has none).", bad.name)));
        }
        return Ok(sets.into_iter().map(SeedArg::Views).collect());
    }
    if !views.is_empty() || seeds.iter().any(|s| side_item(s).is_some()) {
        return Err(ZettaError::usage(format!("--views and side=picture are for pipelines that start from pictures of each side; pipeline #{pipeline} starts from {}.", seed_words(kind))));
    }
    let expanded = expand_seeds(seeds);
    if expanded.is_empty() {
        return Err(ZettaError::usage("No seeds found (give pictures, a folder, asset ids or image:<id>)."));
    }
    Ok(expanded.into_iter().map(SeedArg::Value).collect())
}

struct StartInput<'a> {
    id: u64,
    seeds: Vec<String>,
    views: &'a [String],
    mode: &'a str,
    draft: bool,
    spend: &'a SpendArgs,
    wait: &'a WaitArgs,
    single: bool,
}

/// The flag that gives a step its per-run input.
fn input_flag(kind: Option<&str>) -> &'static str {
    if kind == Some("texture_multiview") { "--views front=a.png,back=b.png" } else { "--prompt \"…\"" }
}

/// What a new draft asks for first: its per-run inputs, then Start.
fn draft_next(graph: &Graph, run_id: &Value) -> String {
    let first = rules::run_input_problems(graph).into_iter().next();
    let set = first.and_then(|p| p.node_id).and_then(|id| graph.node(&id)).map(|n| format!("z3d zetta run set-input {run_id} {} {} ; ", n.id, input_flag(Some(&n.kind)))).unwrap_or_default();
    format!("{set}z3d zetta run start {run_id}")
}

/// Starts one batch. A graph an API key may not carry (403 PIPELINE_EDIT_NOT_ALLOWED) is dropped:
/// the runs start on the pipeline as saved instead, said once, and the graph isn't sent again.
fn start_batch(client: &Client, input: &StartInput, seeds: Vec<Value>, graph: &Graph, sending: &mut bool, changed: &[String], out: Out) -> ZResult<Value> {
    let mut body = json!({ "mode": input.mode, "seeds": seeds });
    if input.draft {
        body["draft"] = json!(true);
    }
    let path = format!("/pipelines/{}/batch", input.id);
    if !*sending {
        return client.post(&path, Req::body(body).once());
    }
    let mut with_graph = body.clone();
    with_graph["graph"] = graph.to_value();
    match client.post(&path, Req::body(with_graph).once()) {
        Err(e) if e.code == "PIPELINE_EDIT_NOT_ALLOWED" => {
            *sending = false;
            out.note(&format!(
                "Note: the runs use pipeline #{} exactly as saved: this sign-in can't change a pipeline, and z3d's copy differs at {}. Re-save it from a browser sign-in (z3d zetta pipeline update) to run it as z3d would.",
                input.id,
                changed.join(", ")
            ));
            client.post(&path, Req::body(body).once())
        }
        other => other,
    }
}

/// Prices, confirms, uploads and starts the runs (as many batches as needed). A draft is made
/// without starting (so nothing is spent): its per-run inputs come next (`run set-input`).
fn start_runs(client: &Client, input: StartInput, out: Out) -> ZResult<Value> {
    if input.draft && (input.wait.wait || input.wait.out.is_some()) {
        return Err(ZettaError::usage("Drafts don't start, so there's nothing to wait for: drop --draft, or --wait/--out."));
    }
    let record = client.get(&format!("/pipelines/{}", input.id))?;
    let stored = rules::parse_graph(&record["graph"]);
    let kind = rules::seed_type(&stored).ok_or_else(|| ZettaError::usage(format!("Pipeline #{} has no seed step.", input.id)))?;
    let seeds = plan_seeds(kind, &input.seeds, input.views, input.id)?;
    if input.single && seeds.len() != 1 {
        return Err(ZettaError::usage(format!("`pipeline run` takes one seed; {} were given. Use `z3d zetta pipeline batch` for several.", seeds.len())));
    }

    // The run's copy: requests rebuilt as the editor builds them; a draft's per-run inputs left empty.
    let run_graph = runs::run_graph_for(&stored, input.draft, true);
    let problems = rules::validate_graph(&run_graph, ValidateOptions::default());
    if !problems.is_empty() {
        return Err(problems_error(&problems, &format!("Pipeline #{} cannot run", input.id)));
    }
    if !input.draft {
        let needs = rules::run_input_problems(&run_graph);
        if !needs.is_empty() {
            let messages: Vec<&str> = needs.iter().map(|p| p.message.as_str()).collect();
            return Err(ZettaError::new("RUN_NEEDS_INPUT", format!("Each run needs input first: {} Use --draft, then `z3d zetta run set-input`.", messages.join(" "))).details(json!({ "problems": recipe::problems_value(&needs) })));
        }
    }
    // A graph only when it changes something: sent with the runs, it's saved onto the pipeline
    // first, which an API key may not do; so it goes only when the copy the server would make on
    // its own differs from this one in what the engine reads.
    let changed = runs::run_graph_changes(&stored, &run_graph, input.draft);
    let mut sending = !changed.is_empty();

    let e = client.post("/pipelines/estimate", Req::body(json!({ "graph": run_graph.to_value() })))?;
    if e["problems"].as_array().is_some_and(|p| !p.is_empty()) {
        let found: Vec<Problem> = e["problems"].as_array().into_iter().flatten().map(|p| rules::problem_from_server(p["nodeId"].as_str(), p["message"].as_str().unwrap_or(""))).collect();
        return Err(problems_error(&found, &format!("Pipeline #{} cannot run", input.id)));
    }
    let per = e["credits"].as_u64().unwrap_or(0);
    let total = per * seeds.len() as u64;
    let lines: Vec<Value> = e["lines"].as_array().into_iter().flatten().map(|l| json!({ "code": l["nodeId"], "label": l["nodeId"], "credits": l["credits"].as_u64().unwrap_or(0) * seeds.len() as u64 })).collect();
    let quote = json!({ "credits": total, "lines": lines });
    if recipe::js::truthy(e.get("perPart")) {
        out.note("Isolate Parts steps cost more for each part found; the price shown is the minimum.");
    }
    if input.draft {
        if input.spend.dry_run {
            return Ok(spend::dry_run_value(total, &quote, json!({ "runs": seeds.len() })));
        }
    } else {
        let what = format!("{} run(s) of pipeline #{}", seeds.len(), input.id);
        if spend::authorize(total, &quote, input.spend, &what)? == Decision::DryRun {
            return Ok(spend::dry_run_value(total, &quote, json!({ "runs": seeds.len() })));
        }
    }
    let mut cache = UploadCache::new();
    let mut created: Vec<Value> = Vec::new();
    for batch in seeds.chunks(BATCH_SEEDS) {
        let mut resolved = Vec::new();
        for seed in batch {
            resolved.push(match seed {
                SeedArg::Value(v) => seed_for(client, v, kind, &mut cache)?,
                SeedArg::Views(set) => view_seed_for(client, set, &mut cache)?,
            });
        }
        let seed_problems = rules::validate_seeds(&stored, &resolved);
        if !seed_problems.is_empty() {
            let messages: Vec<&str> = seed_problems.iter().map(|p| p.message.as_str()).collect();
            return Err(ZettaError::usage(messages.join(" ")).details(json!({ "problems": recipe::problems_value(&seed_problems) })));
        }
        out.note(&format!("{} {} run(s)...", if input.draft { "Making" } else { "Starting" }, resolved.len()));
        let result = start_batch(client, &input, resolved, &run_graph, &mut sending, &changed, out)?;
        created.extend(result["runs"].as_array().cloned().unwrap_or_default());
    }
    let first = created.first().map(|r| r["id"].clone()).unwrap_or(Value::Null);
    let started = json!({
        "pipelineId": input.id,
        "runs": created.iter().map(|r| json!({ "id": r["id"], "status": r["status"], "mode": r["mode"] })).collect::<Vec<_>>(),
        "estimatedCredits": total,
        "next": if input.draft { draft_next(&run_graph, &first) } else { format!("z3d zetta run wait {first} --timeout 90s") },
    });
    if !(input.wait.wait || input.wait.out.is_some()) {
        return Ok(started);
    }
    let timeout = input.wait.timeout.as_deref().map(jobs::parse_duration).transpose()?;
    let deadline = timeout.map(|t| Instant::now() + t);
    let mut runs = Vec::new();
    let mut saved = Vec::new();
    for run in &created {
        let id = run["id"].as_u64().unwrap_or(0);
        let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        let finished = wait_run(client, id, left, out)?;
        let summary = summarize_run(&finished);
        if finished["status"] == "done"
            && let Some(folder) = &input.wait.out
        {
            saved.extend(download_outputs(client, &final_steps(&finished), folder, &input.wait.formats)?);
        }
        runs.push(summary);
    }
    let failed: Vec<&Value> = runs.iter().filter(|r| matches!(r["status"].as_str(), Some("failed" | "cancelled"))).collect();
    let mut outcome = json!({ "pipelineId": input.id, "estimatedCredits": total, "runs": runs.iter().map(|r| json!({ "id": r["id"], "status": r["status"], "mode": r["mode"], "spentCredits": r["spentCredits"], "blocked": r["blocked"] })).collect::<Vec<_>>() });
    if input.wait.out.is_some() {
        outcome["saved"] = json!(saved);
    }
    if !failed.is_empty() {
        let reasons: Vec<String> = failed.iter().map(|r| format!("#{} {}", r["id"], r["status"].as_str().unwrap_or(""))).collect();
        return Err(ZettaError::new("RUN_FAILED", format!("{} of {} run(s) didn't finish: {}.", failed.len(), runs.len(), reasons.join(", "))).details(outcome));
    }
    Ok(outcome)
}

/// A compact view of a run: one row per step, and what (if anything) waits on the person.
pub fn summarize_run(run: &Value) -> Value {
    let id = run["id"].clone();
    let kinds: BTreeMap<String, String> = run["graph"]["nodes"].as_array().into_iter().flatten().map(|n| (n["id"].as_str().unwrap_or("").to_string(), n["kind"].as_str().unwrap_or("").to_string())).collect();
    let mut blocked = Vec::new();
    let steps: Vec<Value> = run["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            let node = s["nodeId"].as_str().unwrap_or("").to_string();
            match s["status"].as_str() {
                Some("review") => blocked.push(json!({ "stepId": s["id"], "step": node, "reason": "Isolate Parts found parts; choose which to keep.", "next": format!("z3d zetta run confirm-parts {id} {} --keys <part,…>", s["id"]) })),
                Some("waiting") => blocked.push(json!({ "stepId": s["id"], "step": node, "reason": "Manual mode: waiting to be run.", "next": format!("z3d zetta run step-run {id} {}", s["id"]) })),
                Some("failed") => blocked.push(json!({ "stepId": s["id"], "step": node, "reason": s["errorMessage"].as_str().unwrap_or("Failed (refunded)."), "next": format!("z3d zetta run step-retry {id} {}", s["id"]) })),
                _ => {}
            }
            json!({ "stepId": s["id"], "step": node, "kind": kinds.get(&node), "part": s["partKey"], "status": s["status"], "assetId": s["gen3dPostId"], "credits": s["credits"], "attempt": s["attempt"], "error": s["errorMessage"] })
        })
        .collect();
    let status = run["status"].as_str().unwrap_or("");
    // A draft names each step that needs its per-run input before Start.
    if status == "draft" && run["graph"].is_object() {
        for need in rules::run_input_problems(&rules::parse_graph(&run["graph"])) {
            let Some(node) = need.node_id else { continue };
            let next = format!("z3d zetta run set-input {id} {node} {}", input_flag(kinds.get(&node).map(String::as_str)));
            blocked.push(json!({ "stepId": null, "step": node, "reason": need.message, "next": next }));
        }
    }
    let next = match status {
        "draft" => Some(match blocked.first() {
            Some(b) => format!("{}, then z3d zetta run start {id}", b["next"].as_str().unwrap_or("")),
            None => format!("z3d zetta run start {id}"),
        }),
        "paused" => Some(format!("z3d zetta run resume {id}")),
        "done" => Some(format!("z3d zetta run outputs {id} --out ./out")),
        "failed" | "cancelled" => None,
        _ if run["paused"] == true => Some(format!("z3d zetta run resume {id}")),
        _ => Some(format!("z3d zetta run wait {id} --timeout 90s")),
    };
    let seed = &run["seed"];
    let mut summary = json!({
        "id": id,
        "pipelineId": run["pipelineId"],
        "status": status,
        "mode": run["mode"],
        "paused": run["paused"].as_bool().unwrap_or(false),
        "estimatedCredits": run["estimatedCredits"],
        "spentCredits": run["spentCredits"],
        "steps": steps,
        "blocked": blocked,
        "createdAt": run["createdAt"],
        "next": next,
    });
    if seed["type"].is_string() {
        let views: Option<Vec<Value>> = seed["views"].as_array().map(|v| v.iter().filter_map(|x| x["viewType"].as_str().map(|s| json!(s))).collect());
        summary["seed"] = json!({ "type": seed["type"], "name": seed["name"], "views": views });
    }
    summary
}

fn is_blocked(run: &Value) -> bool {
    matches!(run["status"].as_str(), Some("draft" | "paused" | "awaiting")) || run["paused"] == true || run["steps"].as_array().is_some_and(|s| s.iter().any(|x| x["status"] == "review"))
}

/// Waits for a run until it ends or needs the person; WAIT_TIMEOUT when `timeout` runs out.
pub fn wait_run(client: &Client, id: u64, timeout: Option<Duration>, out: Out) -> ZResult<Value> {
    let deadline = timeout.map(|t| Instant::now() + t);
    let interval = Duration::from_secs(3);
    let mut last = String::new();
    loop {
        let mut status: Value = Value::Null;
        match client.get(&format!("/pipeline-runs/{id}")) {
            Ok(run) => {
                status = run["status"].clone();
                let done = run["steps"].as_array().map_or(0, |s| s.iter().filter(|x| x["status"] == "success").count());
                let total = run["steps"].as_array().map_or(0, Vec::len);
                let line = format!("Run #{id}: {} · {done}/{total} steps done", run["status"].as_str().unwrap_or("?"));
                if line != last && !out.json {
                    out.note(&line);
                }
                last = line;
                if run["status"].as_str().is_some_and(|s| TERMINAL_RUNS.contains(&s)) || is_blocked(&run) {
                    return Ok(run);
                }
            }
            Err(e) if matches!(e.status, 401 | 403 | 404) => return Err(e),
            Err(_) => {}
        }
        if deadline.is_some_and(|d| Instant::now() + interval > d) {
            return Err(ZettaError::new("WAIT_TIMEOUT", format!("Stopped waiting for run #{id}; it's still going.")).details(json!({ "runId": id, "status": status })).hint(format!("Wait again: `z3d zetta run wait {id} --timeout 90s`.")));
        }
        std::thread::sleep(interval);
    }
}

/// Only the last step of each branch: the run's finished models.
pub fn final_steps(run: &Value) -> Value {
    let sources: Vec<String> = run["graph"]["edges"].as_array().into_iter().flatten().filter_map(|e| e["source"].as_str().map(str::to_string)).collect();
    let mut copy = run.clone();
    if let Some(steps) = run["steps"].as_array() {
        copy["steps"] = Value::Array(steps.iter().filter(|s| !sources.iter().any(|x| Some(x.as_str()) == s["nodeId"].as_str())).cloned().collect());
    }
    copy
}

/// Downloads the models of a run's successful steps.
pub fn download_outputs(client: &Client, run: &Value, folder: &Path, formats: &[String]) -> ZResult<Vec<Value>> {
    let mut seen: Vec<(String, u64)> = Vec::new();
    for step in run["steps"].as_array().into_iter().flatten() {
        if step["status"] == "success"
            && let Some(asset) = step["gen3dPostId"].as_u64()
        {
            let node = step["nodeId"].as_str().unwrap_or("").to_string();
            if !seen.iter().any(|(n, a)| *n == node && *a == asset) {
                seen.push((node, asset));
            }
        }
    }
    let mut saved = Vec::new();
    for (step, asset) in seen {
        let detail = jobs::get(client, asset)?;
        let generation = &detail["generation"];
        if generation["status"] != "success" {
            continue;
        }
        for file in jobs::download(client, generation, folder, formats, formats.is_empty())? {
            saved.push(json!({ "runId": run["id"], "step": step, "assetId": asset, "path": file["path"], "format": file["format"] }));
        }
    }
    Ok(saved)
}

fn render_run(r: &Value) -> String {
    let mut lines = vec![format!(
        "Run #{} of pipeline #{} · {}{} · {} · {}/{} credits",
        r["id"],
        r["pipelineId"],
        r["status"].as_str().unwrap_or("?"),
        if r["paused"] == true { " (paused)" } else { "" },
        r["mode"].as_str().unwrap_or("?"),
        r["spentCredits"].as_i64().unwrap_or(0),
        r["estimatedCredits"].as_i64().map_or("?".to_string(), |n| n.to_string())
    )];
    for s in r["steps"].as_array().into_iter().flatten() {
        lines.push(format!("  {:<6} {:<16} {:<12} {}", s["stepId"], s["step"].as_str().unwrap_or(""), s["status"].as_str().unwrap_or(""), s["assetId"].as_u64().map(|a| format!("#{a}")).unwrap_or_default()));
    }
    for b in r["blocked"].as_array().into_iter().flatten() {
        lines.push(format!("waiting: {} — {}\n  next: {}", b["step"].as_str().unwrap_or(""), b["reason"].as_str().unwrap_or(""), b["next"].as_str().unwrap_or("")));
    }
    if let Some(next) = r["next"].as_str().filter(|_| r["blocked"].as_array().is_none_or(Vec::is_empty)) {
        lines.push(format!("next: {next}"));
    }
    lines.join("\n")
}

fn render_started(r: &Value) -> String {
    if r["dryRun"] == true {
        return format!("Price: about {} credits for {} run(s) (nothing was spent).", r["credits"], r["runs"]);
    }
    let runs = r["runs"].as_array().cloned().unwrap_or_default();
    let mut lines = vec![format!("Started {} run(s): {} · about {} credits", runs.len(), runs.iter().map(|x| format!("#{}", x["id"])).collect::<Vec<_>>().join(", "), r["estimatedCredits"])];
    for f in r["saved"].as_array().into_iter().flatten() {
        lines.push(format!("  saved: {}", f["path"].as_str().unwrap_or("")));
    }
    if let Some(next) = r["next"].as_str() {
        lines.push(format!("next: {next}"));
    }
    lines.join("\n")
}

/// `z3d zetta pipeline …` from the command line: the recipe format and checking a recipe file need
/// no connection; everything else does.
pub fn run_pipeline_command(profile: Option<&str>, cmd: PipelineCommand, out: Out) -> ZResult<u8> {
    match cmd {
        PipelineCommand::Schema { output } => {
            let out = output.apply(out);
            out.result_raw(&schema_value().to_json(), render_schema);
            Ok(exit::OK)
        }
        PipelineCommand::Validate { target, file } => {
            let target = validate_target(target, file)?;
            match pipeline_id(&target) {
                Some(_) => validate(Some(&Client::connected(profile)?), &target, out),
                None => validate(Client::connected(profile).ok().as_ref(), &target, out),
            }
        }
        other => run_pipeline(&Client::connected(profile)?, other, out),
    }
}

fn validate_target(target: Option<String>, file: Option<String>) -> ZResult<String> {
    match (target, file) {
        (Some(_), Some(_)) => Err(ZettaError::usage("Give the recipe once: as the target or with --file.")),
        (Some(t), None) | (None, Some(t)) => Ok(t),
        (None, None) => Err(ZettaError::usage("Give a recipe file (or a pipeline id) to check: `z3d zetta pipeline validate recipe.yaml`.")),
    }
}

/// `z3d zetta pipeline …`.
pub fn run_pipeline(client: &Client, cmd: PipelineCommand, out: Out) -> ZResult<u8> {
    match cmd {
        PipelineCommand::List => {
            let items: Vec<Value> = client.get("/pipelines")?.as_array().into_iter().flatten().map(|p| json!({ "id": p["id"], "title": p["title"], "steps": p["steps"], "lastRun": p["lastRun"], "runCounts": p["runCounts"], "updatedAt": p["updatedAt"] })).collect();
            let v = json!({ "items": items });
            out.result(&v, || {
                if items.is_empty() {
                    return format!("No pipelines yet. {MAKE_ONE}");
                }
                items.iter().map(|p| format!("#{}  {}  {} steps  last run {}", p["id"], p["title"].as_str().unwrap_or("(untitled)"), p["steps"], if p["lastRun"].is_null() { "-".to_string() } else { format!("#{} {}", p["lastRun"]["id"], p["lastRun"]["status"].as_str().unwrap_or("")) })).collect::<Vec<_>>().join("\n")
            });
        }
        PipelineCommand::Get { id, raw, output } => {
            let out = output.apply(out);
            let record = client.get(&format!("/pipelines/{id}"))?;
            if raw {
                let v = json!({ "id": record["id"], "title": record["title"], "graph": record["graph"], "problems": record["problems"] });
                out.result(&v, || pretty(&v));
            } else {
                let v = summarize_pipeline(&record);
                out.result_raw(&v.to_json(), || render_pipeline(&v));
            }
        }
        PipelineCommand::Schema { output } => {
            let out = output.apply(out);
            out.result_raw(&schema_value().to_json(), render_schema);
        }
        PipelineCommand::Validate { target, file } => return validate(Some(client), &validate_target(target, file)?, out),
        PipelineCommand::Create { file, title } => {
            let v = save_recipe(client, None, Some(&file), title, out)?;
            out.result_raw(&v.to_json(), || format!("Saved pipeline #{0}. Next: z3d zetta pipeline estimate {0}", v.get("id").map(Data::to_json).unwrap_or_default()));
        }
        PipelineCommand::Update { id, file, title } => {
            if file.is_none() && title.is_none() {
                return Err(ZettaError::usage("Give --file and/or --title."));
            }
            let v = save_recipe(client, Some(id), file.as_deref(), title, out)?;
            out.result_raw(&v.to_json(), || format!("Updated pipeline #{id}."));
        }
        PipelineCommand::Draft { description, from, create, update, title, output } => {
            let v = draft(client, DraftInput { description, from, create, update, title }, out)?;
            output.apply(out).result_raw(&v.to_json(), || render_draft(&v));
        }
        PipelineCommand::Estimate { target, seeds } => {
            let v = estimate(client, &target, seeds)?;
            out.result(&v, || format!("{} credits per run{}{}", v["creditsPerRun"], if v["runs"].as_u64() > Some(1) { format!(" × {} = {}", v["runs"], v["totalCredits"]) } else { String::new() }, if recipe::js::truthy(v.get("perPart")) { " (plus per isolated part)" } else { "" }));
        }
        PipelineCommand::Runs { id } => {
            let items: Vec<Value> = client
                .get(&format!("/pipelines/{id}/runs"))?
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| json!({ "id": r["id"], "status": r["status"], "mode": r["mode"], "seed": if r["seed"].is_null() { Value::Null } else { json!({ "type": r["seed"]["type"], "name": r["seed"]["name"] }) }, "progress": r["progress"], "estimatedCredits": r["estimatedCredits"], "spentCredits": r["spentCredits"], "createdAt": r["createdAt"] }))
                .collect();
            let v = json!({ "items": items });
            out.result(&v, || items.iter().map(|r| format!("#{}  {}  {}", r["id"], r["status"].as_str().unwrap_or(""), r["createdAt"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n"));
        }
        PipelineCommand::Run { id, seed, views, mode, draft, spend, wait } => {
            if seed.is_none() && views.is_empty() {
                return Err(ZettaError::usage("Give the seed: a picture, a model, or --views front=a.png,… for pictures of each side."));
            }
            if seed.is_some() && !views.is_empty() {
                return Err(ZettaError::usage("Give one seed: the positional seed or --views, not both."));
            }
            let v = start_runs(client, StartInput { id, seeds: seed.into_iter().collect(), views: &views, mode: &mode, draft, spend: &spend, wait: &wait, single: true }, out)?;
            out.result(&v, || render_started(&v));
        }
        PipelineCommand::Batch { id, seeds, views, mode, draft, spend, wait } => {
            if seeds.is_empty() && views.is_empty() {
                return Err(ZettaError::usage("Give the seeds: pictures, a folder, asset ids, image:<id> — or --views front=a.png,… sets."));
            }
            let v = start_runs(client, StartInput { id, seeds, views: &views, mode: &mode, draft, spend: &spend, wait: &wait, single: false }, out)?;
            out.result(&v, || render_started(&v));
        }
        PipelineCommand::Duplicate { id } => {
            let record = client.post(&format!("/pipelines/{id}/duplicate"), Req::default().once())?;
            let v = json!({ "id": record["id"], "title": record["title"], "copiedFrom": id });
            out.result(&v, || format!("Copied pipeline #{id} to #{}.", record["id"]));
        }
        PipelineCommand::Delete { id, yes } => {
            if !yes {
                return Err(ZettaError::usage(format!("Pass --yes to delete pipeline #{id} (its finished models stay in the library).")));
            }
            client.delete(&format!("/pipelines/{id}"))?;
            let v = json!({ "deleted": id });
            out.result(&v, || format!("Deleted pipeline #{id}."));
        }
    }
    Ok(exit::OK)
}

/// What remains of a run's estimate, for the spend guard on commands that resume work.
fn remaining(run: &Value, label: &str) -> (u64, Value) {
    let credits = (run["estimatedCredits"].as_i64().unwrap_or(0) - run["spentCredits"].as_i64().unwrap_or(0)).max(0) as u64;
    (credits, json!({ "credits": credits, "lines": [{ "code": "pipeline_run", "label": label, "credits": credits }] }))
}

fn control(client: &Client, id: u64, action: &str, spend_args: Option<&SpendArgs>, out: Out) -> ZResult<u8> {
    if let Some(flags) = spend_args {
        let run = client.get(&format!("/pipeline-runs/{id}"))?;
        let (credits, quote) = remaining(&run, &format!("Run #{id} (remaining estimate)"));
        if spend::authorize(credits, &quote, flags, &format!("Run #{id}"))? == Decision::DryRun {
            let v = spend::dry_run_value(credits, &quote, json!({}));
            out.result(&v, || format!("About {credits} credits remain (nothing was spent)."));
            return Ok(exit::OK);
        }
    }
    let run = client.post(&format!("/pipeline-runs/{id}/{action}"), Req::default().once())?;
    let v = summarize_run(&run);
    out.result(&v, || render_run(&v));
    Ok(exit::OK)
}

/// `--set key=value` pairs as friendly fields: true/false and numbers read as such, the rest as text.
pub fn set_pairs(pairs: &[String]) -> ZResult<Vec<(String, Value)>> {
    let mut fields: Vec<(String, Value)> = Vec::new();
    for pair in pairs {
        let Some((key, raw)) = pair.split_once('=').filter(|(k, _)| !k.is_empty()) else {
            return Err(ZettaError::usage(format!("--set \"{pair}\" should be key=value.")));
        };
        let value = match raw {
            "true" => json!(true),
            "false" => json!(false),
            _ if is_decimal(raw) => recipe::js::number_value(raw.parse::<f64>().unwrap_or(0.0)),
            _ => json!(raw),
        };
        set_field(&mut fields, key, value);
    }
    Ok(fields)
}

/// `-?\d+(\.\d+)?`.
fn is_decimal(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').map_or((digits, None), |(w, f)| (w, Some(f)));
    !whole.is_empty() && whole.chars().all(|c| c.is_ascii_digit()) && fraction.is_none_or(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_digit()))
}

/// Sets a field in its place, or at the end (as `Object.assign` does).
fn set_field(fields: &mut Vec<(String, Value)>, key: &str, value: Value) {
    match fields.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = value,
        None => fields.push((key.to_string(), value)),
    }
}

/// `run set-input`'s flags as friendly fields, uploading the pictures they name.
fn input_fields(client: &Client, prompt: Option<String>, reference: Option<&str>, views: &[String], set: &[String]) -> ZResult<Vec<(String, Value)>> {
    let mut fields: Vec<(String, Value)> = Vec::new();
    if let Some(p) = prompt.filter(|p| !p.is_empty()) {
        if recipe::js::length(&p) > 5000 {
            return Err(ZettaError::usage("--prompt is at most 5,000 characters."));
        }
        fields.push(("prompt".into(), json!(p)));
    }
    let mut cache = UploadCache::new();
    if let Some(r) = reference {
        let picture = if let Some(id) = r.strip_prefix("image:").filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit())) {
            json!({ "gen2dPostId": id.parse::<u64>().unwrap_or(0) })
        } else if r.starts_with("http://") || r.starts_with("https://") {
            return Err(ZettaError::usage("--reference takes a local file or image:<id>."));
        } else {
            json!({ "uploadKey": upload_picture(client, r, &mut cache)? })
        };
        fields.push(("reference".into(), picture));
    }
    if !views.is_empty() {
        let sets = expand_view_sets(&[], views)?;
        let [one] = sets.as_slice() else { return Err(ZettaError::usage("--views gives one set of pictures of each side: one front, and back/left/right.")) };
        let mut set = serde_json::Map::new();
        for side in VIEW_SIDES {
            if let Some(value) = one.views.get(side) {
                let mut picture = view_picture(client, side, value, &mut cache)?;
                if let Some(p) = picture.as_object_mut() {
                    p.remove("viewType");
                }
                set.insert(side.to_string(), picture);
            }
        }
        fields.push(("views".into(), Value::Object(set)));
    }
    for (k, v) in set_pairs(set)? {
        set_field(&mut fields, &k, v);
    }
    if fields.is_empty() {
        return Err(ZettaError::usage("Give --prompt, --reference, --views or --set."));
    }
    Ok(fields)
}

/// A step's settings changed for one run, from friendly fields over what the run's copy holds:
/// the body to send (the new settings and the request rebuilt from them).
fn node_change(run: &Value, step: &str, fields: Vec<(String, Value)>, out: Out) -> ZResult<Value> {
    match recipe::run_node_change(&rules::parse_graph(&run["graph"]), step, &fields, true) {
        Ok((body, warnings)) => {
            warn_all(out, &warnings);
            Ok(body)
        }
        Err(problems) => {
            let messages: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
            Err(ZettaError::usage(messages.join(" ")).details(json!({ "problems": recipe::problems_value(&problems) })))
        }
    }
}

/// `z3d zetta run …`.
pub fn run_run(client: &Client, cmd: RunCommand, out: Out) -> ZResult<u8> {
    match cmd {
        RunCommand::Get { id } => {
            let v = summarize_run(&client.get(&format!("/pipeline-runs/{id}"))?);
            out.result(&v, || render_run(&v));
        }
        RunCommand::Wait { id, timeout, out: folder } => {
            let timeout = timeout.as_deref().map(jobs::parse_duration).transpose()?;
            let run = wait_run(client, id, timeout, out)?;
            let mut v = summarize_run(&run);
            if matches!(run["status"].as_str(), Some("failed" | "cancelled")) {
                let reasons: Vec<String> = v["blocked"].as_array().into_iter().flatten().map(|b| format!("{}: {}", b["step"].as_str().unwrap_or(""), b["reason"].as_str().unwrap_or(""))).collect();
                return Err(ZettaError::new("RUN_FAILED", format!("Run #{id} {}. {}", run["status"].as_str().unwrap_or(""), reasons.join(" ")).trim().to_string()).details(json!({ "run": v })));
            }
            if run["status"] == "done"
                && let Some(folder) = folder
            {
                v["saved"] = json!(download_outputs(client, &final_steps(&run), &folder, &[])?);
            }
            out.result(&v, || {
                let mut text = render_run(&v);
                for f in v["saved"].as_array().into_iter().flatten() {
                    text.push_str(&format!("\nsaved: {}", f["path"].as_str().unwrap_or("")));
                }
                text
            });
        }
        RunCommand::Outputs { id, out: folder, formats, final_only } => {
            let mut run = client.get(&format!("/pipeline-runs/{id}"))?;
            if final_only {
                run = final_steps(&run);
            }
            let folder = folder.unwrap_or_else(|| PathBuf::from("."));
            let saved = download_outputs(client, &run, &folder, &formats)?;
            let v = json!({ "runId": id, "status": run["status"], "saved": saved });
            out.result(&v, || if saved.is_empty() { "No finished models yet.".into() } else { saved.iter().map(|f| format!("{}: {}", f["step"].as_str().unwrap_or(""), f["path"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n") });
        }
        RunCommand::Start { id, spend } => return control(client, id, "start", Some(&spend), out),
        RunCommand::Pause { id } => return control(client, id, "pause", None, out),
        RunCommand::Resume { id, spend } => return control(client, id, "resume", Some(&spend), out),
        RunCommand::Continue { id, spend } => return control(client, id, "run-waiting", Some(&spend), out),
        RunCommand::Cancel { id } => return control(client, id, "cancel", None, out),
        RunCommand::Mode { id, mode } => {
            let run = client.post(&format!("/pipeline-runs/{id}/mode"), Req::body(json!({ "mode": mode })).once())?;
            let v = summarize_run(&run);
            out.result(&v, || render_run(&v));
        }
        RunCommand::StepRun { id, step_id, spend: flags } => {
            let run = client.get(&format!("/pipeline-runs/{id}"))?;
            let step = run["steps"].as_array().and_then(|s| s.iter().find(|x| x["id"].as_u64() == Some(step_id))).cloned().ok_or_else(|| ZettaError { code: "NOT_FOUND".into(), message: format!("Run #{id} has no step {step_id}."), status: 404, details: json!({}), hint: None })?;
            if step["status"] != "waiting" {
                return Err(ZettaError::usage(format!("Step {step_id} ({}) is {}, not waiting to run.", step["nodeId"].as_str().unwrap_or(""), step["status"].as_str().unwrap_or("?"))));
            }
            let (credits, quote) = remaining(&run, &format!("Run #{id} (remaining estimate)"));
            if spend::authorize(credits, &quote, &flags, &format!("A step of run #{id}"))? == Decision::DryRun {
                let v = spend::dry_run_value(credits, &quote, json!({}));
                out.result(&v, || format!("Up to {credits} credits (nothing was spent)."));
                return Ok(exit::OK);
            }
            let v = summarize_run(&client.post(&format!("/pipeline-runs/{id}/steps/{step_id}/run"), Req::default().once())?);
            out.result(&v, || render_run(&v));
        }
        RunCommand::StepRetry { id, step_id, set, spend: flags } => {
            let run = client.get(&format!("/pipeline-runs/{id}"))?;
            let step = run["steps"].as_array().and_then(|s| s.iter().find(|x| x["id"].as_u64() == Some(step_id))).cloned().ok_or_else(|| ZettaError { code: "NOT_FOUND".into(), message: format!("Run #{id} has no step {step_id}."), status: 404, details: json!({}), hint: None })?;
            if step["status"] != "failed" {
                return Err(ZettaError::usage(format!("Step {step_id} ({}) is {}; only a failed step can be retried.", step["nodeId"].as_str().unwrap_or(""), step["status"].as_str().unwrap_or("?"))));
            }
            let node = step["nodeId"].as_str().unwrap_or("");
            // Changed settings go through the same rules as a recipe's, over what the run's copy holds.
            let body = if set.is_empty() { json!({}) } else { node_change(&run, node, set_pairs(&set)?, out)? };
            let credits = step["credits"].as_u64().unwrap_or(0);
            let quote = json!({ "credits": credits, "lines": [{ "code": node, "label": format!("Retry {node}"), "credits": credits }] });
            if spend::authorize(credits, &quote, &flags, &format!("Retrying {node}"))? == Decision::DryRun {
                let v = spend::dry_run_value(credits, &quote, json!({}));
                out.result(&v, || format!("About {credits} credits (nothing was spent)."));
                return Ok(exit::OK);
            }
            let v = summarize_run(&client.post(&format!("/pipeline-runs/{id}/steps/{step_id}/retry"), Req::body(body).once())?);
            out.result(&v, || render_run(&v));
        }
        RunCommand::ConfirmParts { id, step_id, keys, extra } => {
            if keys.is_empty() && extra.is_empty() {
                return Err(ZettaError::usage("Choose at least one part (--keys), or name one (--extra)."));
            }
            if keys.len() > 16 || extra.len() > 16 || extra.iter().chain(&keys).any(|k| k.chars().count() > 80) {
                return Err(ZettaError::usage("At most 16 parts each for --keys and --extra, 80 characters each."));
            }
            let mut body = json!({ "keys": keys });
            if !extra.is_empty() {
                body["extraParts"] = json!(extra);
            }
            let v = summarize_run(&client.post(&format!("/pipeline-runs/{id}/steps/{step_id}/parts"), Req::body(body).once())?);
            out.result(&v, || render_run(&v));
        }
        RunCommand::Delete { id, yes } => {
            if !yes {
                return Err(ZettaError::usage(format!("Pass --yes to delete run #{id} (its models stay in the library).")));
            }
            let run = client.get(&format!("/pipeline-runs/{id}"))?;
            if matches!(run["status"].as_str(), Some("running" | "awaiting" | "paused")) {
                return Err(ZettaError::usage(format!("Run #{id} is still going: cancel it first (`z3d zetta run cancel {id}`), then delete it.")));
            }
            client.delete(&format!("/pipeline-runs/{id}"))?;
            let v = json!({ "deleted": id });
            out.result(&v, || format!("Deleted run #{id}."));
        }
        RunCommand::SetInput { id, step, prompt, reference, views, set } => {
            let run = client.get(&format!("/pipeline-runs/{id}"))?;
            let fields = input_fields(client, prompt, reference.as_deref(), &views, &set)?;
            let body = node_change(&run, &step, fields, out)?;
            let v = summarize_run(&client.patch(&format!("/pipeline-runs/{id}/nodes/{}", client::encode(&step)), Req::body(body))?);
            out.result(&v, || render_run(&v));
        }
    }
    Ok(exit::OK)
}

#[cfg(test)]
mod tests {
    use super::super::testserver::{Route, TestServer};
    use super::*;

    const RECIPE: &str = "version: 1
title: Picture to rigged character
steps:
  photo: { kind: seed_picture }
  clean: { kind: remove_background, from: photo }
  model: { kind: generate_3d, from: clean, engine: n25, quality: high }
  rig:   { kind: rigging, from: model, rigType: biped, rigSpec: standard, format: fbx }
";

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("z3d-zetta-pipe-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn compiled(yaml: &str) -> Graph {
        match recipe::compile_pipeline(&Data::from_yaml(yaml).unwrap(), CompileOptions { validate: false, ..CompileOptions::default() }) {
            Compiled::Ok { graph, .. } => graph,
            Compiled::Refused { problems, .. } => panic!("{problems:?}"),
        }
    }

    fn graph() -> Value {
        compiled(RECIPE).to_value()
    }

    fn record(graph: Value) -> Value {
        json!({ "id": 12, "title": "Picture to rigged character", "graph": graph, "problems": [], "createdAt": "x", "updatedAt": "x" })
    }

    fn quiet() -> Out {
        Out { json: true }
    }

    fn png(path: &Path) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&512u32.to_be_bytes());
        png.extend_from_slice(&512u32.to_be_bytes());
        png.extend_from_slice(&[0; 32]);
        std::fs::write(path, &png).unwrap();
        png
    }

    /// An upload ticket pointing at a second stand-in server.
    fn uploads(key: &str) -> (TestServer, Route) {
        let target = TestServer::start(vec![Route::bytes("PUT", "/put", "")]);
        let ticket = json!({ "uploadUrl": format!("{}/put", target.base), "method": "PUT", "headers": { "Content-Type": "image/png" }, "key": key, "fileUrl": "https://files/x.png" });
        (target, Route::json("POST", "/api/3d/uploads", ticket))
    }

    fn ask(description: &str) -> DraftInput {
        DraftInput { description: description.into(), from: None, create: false, update: None, title: None }
    }

    #[test]
    fn estimates_price_a_saved_pipeline_or_a_recipe_file() {
        let server = TestServer::start(vec![
            Route::json("GET", "/api/pipelines/12", record(graph())),
            Route::json("POST", "/api/pipelines/estimate", json!({ "credits": 120, "lines": [{ "nodeId": "model", "credits": 90, "count": 1 }, { "nodeId": "rig", "credits": 30, "count": 1 }], "perPart": null, "problems": [] })),
        ]);
        let v = estimate(&server.client(), "12", Some(3)).unwrap();
        assert_eq!((v["creditsPerRun"].as_u64(), v["totalCredits"].as_u64(), v["startsFrom"].as_str()), (Some(120), Some(360), Some("picture")));
        assert_eq!(server.last("POST", "/api/pipelines/estimate").unwrap().json()["graph"], graph());
        let dir = scratch("estimate");
        std::fs::write(dir.join("recipe.yaml"), RECIPE).unwrap();
        estimate(&server.client(), dir.join("recipe.yaml").to_str().unwrap(), None).unwrap();
        assert_eq!(server.last("POST", "/api/pipelines/estimate").unwrap().json()["graph"], graph());
        assert_eq!(estimate(&server.client(), "missing.yaml", None).unwrap_err().code, "FILE_NOT_FOUND");
    }

    #[test]
    fn creates_a_pipeline_from_a_yaml_recipe() {
        let dir = scratch("create");
        std::fs::write(dir.join("recipe.yaml"), RECIPE).unwrap();
        let server = TestServer::start(vec![Route::json("POST", "/api/pipelines", record(graph()))]);
        let v = save_recipe(&server.client(), None, Some(dir.join("recipe.yaml").to_str().unwrap()), None, quiet()).unwrap();
        let body = server.last("POST", "/api/pipelines").unwrap().json();
        assert_eq!(body["title"], "Picture to rigged character");
        let kinds: Vec<&str> = body["graph"]["nodes"].as_array().unwrap().iter().map(|n| n["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["seed_picture", "remove_background", "generate_3d", "rigging"]);
        assert_eq!(body["graph"]["nodes"][3]["request"], json!({ "spec": { "postProcess": ["auto_rigging"] }, "rigOutFormat": "fbx" }));
        assert_eq!(body["graph"], graph());
        // The answer shows the recipe back, in its own order.
        assert_eq!(v.get("doc").unwrap().get("steps").unwrap().get("rig").unwrap().to_json(), r#"{"kind":"rigging","from":"model","format":"fbx"}"#);
        assert!(v.to_json().starts_with(r#"{"id":12,"title":"Picture to rigged character","steps":4,"seed":"picture""#));
        // --title wins over the file's.
        save_recipe(&server.client(), None, Some(dir.join("recipe.yaml").to_str().unwrap()), Some("Hero".into()), quiet()).unwrap();
        assert_eq!(server.last("POST", "/api/pipelines").unwrap().json()["title"], "Hero");
    }

    #[test]
    fn refuses_a_recipe_with_problems_before_calling_the_api() {
        let dir = scratch("bad");
        std::fs::write(dir.join("bad.yaml"), "steps:\n  a: { kind: seed_picture }\n  b: { kind: teleport, from: a }\n").unwrap();
        std::fs::write(dir.join("loose.yaml"), "steps:\n  a: { kind: seed_picture }\n  b: { kind: retopology, from: a }\n").unwrap();
        std::fs::write(dir.join("broken.yaml"), "steps: { a: [\n").unwrap();
        let server = TestServer::start(vec![Route::json("POST", "/api/pipelines", record(graph()))]);
        let e = save_recipe(&server.client(), None, Some(dir.join("bad.yaml").to_str().unwrap()), None, quiet()).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit_code()), ("PIPELINE_NOT_RUNNABLE", exit::USAGE));
        assert!(e.message.starts_with("bad.yaml is not a valid pipeline: b: kind must be one of: seed_picture"), "{}", e.message);
        let e = save_recipe(&server.client(), None, Some(dir.join("loose.yaml").to_str().unwrap()), None, quiet()).unwrap_err();
        assert_eq!(e.message, "The recipe is not runnable yet: b: This input takes a mesh, not a picture.");
        assert_eq!(e.details["problems"][0]["code"], "PORT_MISMATCH");
        let e = save_recipe(&server.client(), None, Some(dir.join("broken.yaml").to_str().unwrap()), None, quiet()).unwrap_err();
        assert!(e.code == "USAGE" && e.message.starts_with("broken.yaml is not valid YAML"), "{}", e.message);
        assert!(server.last("POST", "/api/pipelines").is_none());
    }

    #[test]
    fn updates_a_pipelines_steps_or_its_title() {
        let dir = scratch("update");
        std::fs::write(dir.join("recipe.json"), r#"{ "steps": { "m": { "kind": "seed_model" }, "topo": { "kind": "retopology", "from": "m", "faces": 6000 } } }"#).unwrap();
        let server = TestServer::start(vec![Route::json("PATCH", "/api/pipelines/12", record(graph()))]);
        let client = server.client();
        save_recipe(&client, Some(12), Some(dir.join("recipe.json").to_str().unwrap()), None, quiet()).unwrap();
        let body = server.last("PATCH", "/api/pipelines/12").unwrap().json();
        assert!(body.get("title").is_none());
        assert_eq!(body["graph"]["nodes"][1]["request"], json!({ "spec": { "postProcess": ["smart_topology"] }, "model": "r1", "faceCount": 6000, "polygonType": "triangle" }));
        save_recipe(&client, Some(12), None, Some("Remesh".into()), quiet()).unwrap();
        assert_eq!(server.last("PATCH", "/api/pipelines/12").unwrap().json(), json!({ "title": "Remesh" }));
        let e = run_pipeline(&client, PipelineCommand::Update { id: 12, file: None, title: None }, quiet()).unwrap_err();
        assert_eq!(e.code, "USAGE");
    }

    #[test]
    fn validates_here_and_on_the_server_and_says_what_each_run_gives() {
        let dir = scratch("validate");
        std::fs::write(dir.join("ok.yaml"), RECIPE).unwrap();
        std::fs::write(dir.join("bad.yaml"), "steps:\n  photo: { kind: seed_picture }\n  edit: { kind: ai_edit, from: photo }\n  paint: { kind: texture, from: edit }\n").unwrap();
        let ok = dir.join("ok.yaml").display().to_string();
        let bad = dir.join("bad.yaml").display().to_string();
        // Without a connection, a file is checked here.
        assert_eq!(validate(None, &ok, quiet()).unwrap(), exit::OK);
        assert_eq!(validate(None, &bad, quiet()).unwrap(), exit::USAGE);
        let (graph, _) = graph_of(None, &bad).unwrap();
        assert_eq!(each_run_gives(&graph), ["a picture (the seed)", "paint: a texture description or reference picture (on a draft run: z3d zetta run set-input)"]);
        assert_eq!(graph_of(None, "12").unwrap_err().code, "NOT_CONNECTED");
        // Connected, the server prices it and adds its own problems, said once.
        let server = TestServer::start(vec![
            Route::json("GET", "/api/pipelines/12", record(graph_of(None, &ok).unwrap().0.to_value())),
            Route::json("POST", "/api/pipelines/estimate", json!({ "credits": 120, "lines": [], "perPart": false, "problems": [{ "nodeId": "edit", "message": "Say how to change the picture — or set it on each run." }] })),
        ]);
        assert_eq!(validate(Some(&server.client()), &bad, quiet()).unwrap(), exit::USAGE);
        assert_eq!(validate(Some(&server.client()), "12", quiet()).unwrap(), exit::USAGE);
        assert_eq!(validate_target(None, Some(ok.clone())).unwrap(), ok);
        assert!(validate_target(Some(ok.clone()), Some(ok)).is_err());
    }

    fn drafted() -> Value {
        json!({
            "title": "Game-ready character",
            "summary": "Cut out, Smart 3D at 8,000 polygons, rigged for Unity.",
            "graph": {
                "version": 1,
                "nodes": [
                    { "id": "seed", "kind": "seed_picture", "position": { "x": 0, "y": 0 } },
                    { "id": "step-1", "kind": "remove_background", "position": { "x": 300, "y": 0 }, "settings": {} },
                    { "id": "step-2", "kind": "generate_smart_3d", "position": { "x": 600, "y": 0 }, "settings": { "model": "np1", "polygonCount": "8000" } },
                    { "id": "step-3", "kind": "rigging", "position": { "x": 900, "y": 0 }, "settings": { "rigType": "biped", "spec": "unity" } },
                ],
                "edges": [
                    { "id": "e-seed-step-1", "source": "seed", "sourceHandle": "out", "target": "step-1", "targetHandle": "in" },
                    { "id": "e-step-1-step-2", "source": "step-1", "sourceHandle": "out", "target": "step-2", "targetHandle": "in" },
                    { "id": "e-step-2-step-3", "source": "step-2", "sourceHandle": "out", "target": "step-3", "targetHandle": "in" },
                ],
            },
        })
    }

    #[test]
    fn a_draft_prints_the_recipe_and_saves_nothing() {
        let server = TestServer::start(vec![Route::json("POST", "/api/pipelines/draft", drafted())]);
        let v = draft(&server.client(), super::DraftInput { description: "a game-ready character from a photo, rigged for Unity".into(), ..ask("") }, quiet()).unwrap();
        assert_eq!(server.requests().len(), 1);
        assert_eq!(server.last("POST", "/api/pipelines/draft").unwrap().json(), json!({ "description": "a game-ready character from a photo, rigged for Unity" }));
        assert_eq!(v.get("title").and_then(Data::as_str), Some("Game-ready character"));
        assert_eq!(v.get("problems").unwrap().to_json(), "[]");
        assert_eq!(
            v.get("recipe").unwrap().get("steps").unwrap().to_json(),
            r#"{"seed":{"kind":"seed_picture"},"step-1":{"kind":"remove_background","from":"seed"},"step-2":{"kind":"generate_smart_3d","from":"step-1","polygonCount":8000},"step-3":{"kind":"rigging","from":"step-2","rigSpec":"unity"}}"#
        );
        assert!(v.get("pipeline").is_none());
        // Printed for a file, it's a recipe that compiles.
        let text = render_draft(&v);
        assert!(text.starts_with("# Game-ready character"));
        assert!(matches!(recipe::compile_pipeline(&Data::from_yaml(&text).unwrap(), CompileOptions::default()), Compiled::Ok { .. }));
    }

    #[test]
    fn a_draft_changes_a_saved_pipeline_keeping_its_title_and_saves_it_with_every_request_built() {
        let server = TestServer::start(vec![
            Route::json("GET", "/api/pipelines/12", record(graph())),
            Route::json("POST", "/api/pipelines/draft", drafted()),
            Route::json("PATCH", "/api/pipelines/12", record(drafted()["graph"].clone())),
        ]);
        let v = draft(&server.client(), DraftInput { update: Some(12), ..ask("rig it for Unity instead") }, quiet()).unwrap();
        assert_eq!(server.last("POST", "/api/pipelines/draft").unwrap().json()["graph"]["nodes"].as_array().unwrap().len(), 4);
        let saved = server.last("PATCH", "/api/pipelines/12").unwrap().json();
        assert!(saved.get("title").is_none());
        assert_eq!(saved["graph"]["nodes"][3]["request"], json!({ "spec": { "postProcess": ["auto_rigging"] }, "rigSpec": "unity" }));
        assert_eq!((saved["graph"]["nodes"][2]["request"]["model"].as_str(), saved["graph"]["nodes"][2]["request"]["faceCount"].as_i64()), (Some("np1"), Some(8000)));
        assert_eq!(v.get("editedFrom").and_then(Data::as_str), Some("pipeline #12"));
        assert_eq!(v.get("pipeline").unwrap().to_json(), r#"{"id":12,"title":"Picture to rigged character","action":"updated"}"#);
    }

    #[test]
    fn a_draft_saves_a_new_pipeline_and_refuses_what_makes_no_sense() {
        let server = TestServer::start(vec![Route::json("POST", "/api/pipelines/draft", drafted()), Route::json("POST", "/api/pipelines", json!({ "id": 31, "title": "Game-ready character", "graph": drafted()["graph"] }))]);
        let client = server.client();
        let v = draft(&client, DraftInput { create: true, ..ask("a rigged character") }, quiet()).unwrap();
        assert_eq!(server.last("POST", "/api/pipelines").unwrap().json()["title"], "Game-ready character");
        assert_eq!(v.get("pipeline").unwrap().to_json(), r#"{"id":31,"title":"Game-ready character","action":"created"}"#);
        assert_eq!(v.get("next").and_then(Data::as_str), Some("z3d zetta pipeline estimate 31"));
        let before = server.requests().len();
        assert_eq!(draft(&client, ask("x"), quiet()).unwrap_err().code, "USAGE");
        assert_eq!(draft(&client, DraftInput { create: true, update: Some(3), ..ask("a recipe") }, quiet()).unwrap_err().code, "USAGE");
        assert_eq!(draft(&client, DraftInput { title: Some("T".into()), ..ask("a recipe") }, quiet()).unwrap_err().code, "USAGE");
        assert_eq!(server.requests().len(), before);
    }

    #[test]
    fn a_draft_spends_ai_tokens_not_credits_and_saves_nothing_when_they_run_out() {
        // Drafts are paid in AI tokens, which aren't priced first (as in the zetta CLI): no credit
        // confirmation is asked, and a refusal for tokens stops before anything is saved.
        let server = TestServer::start(vec![
            Route::json("POST", "/api/pipelines/draft", json!({ "code": "INSUFFICIENT_AI_TOKENS", "message": "Not enough AI tokens." })).status(402),
            Route::json("POST", "/api/pipelines", record(graph())),
        ]);
        let e = draft(&server.client(), DraftInput { create: true, ..ask("a rigged character") }, quiet()).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit_code()), ("INSUFFICIENT_AI_TOKENS", exit::CREDITS));
        assert!(server.last("POST", "/api/pipelines").is_none());
        // Without a terminal and without --yes, a draft still goes ahead: nothing it does costs credits.
        let server = TestServer::start(vec![Route::json("POST", "/api/pipelines/draft", drafted())]);
        assert!(draft(&server.client(), ask("a rigged character"), quiet()).is_ok());
    }

    fn texture_run(status: &str, steps: Value) -> Value {
        let g = compiled("steps: { photo: { kind: seed_picture }, model: { kind: generate_3d, from: photo }, paint: { kind: texture, from: model } }");
        json!({ "id": 1, "pipelineId": 12, "mode": "auto", "status": status, "paused": false, "seed": null, "estimatedCredits": 120, "spentCredits": 0, "graph": runs::for_new_run(&g).to_value(), "steps": steps, "createdAt": "x" })
    }

    #[test]
    fn a_draft_run_names_its_inputs_and_set_input_gives_them() {
        let draft_run = texture_run("draft", json!([]));
        let s = summarize_run(&draft_run);
        assert_eq!(s["blocked"][0], json!({ "stepId": null, "step": "paint", "reason": "AI texturing: describe the texture or add a reference picture.", "next": "z3d zetta run set-input 1 paint --prompt \"…\"" }));
        assert_eq!(s["next"], "z3d zetta run set-input 1 paint --prompt \"…\", then z3d zetta run start 1");
        let server = TestServer::start(vec![Route::json("GET", "/api/pipeline-runs/1", draft_run.clone()), Route::json("PATCH", "/api/pipeline-runs/1/nodes/paint", draft_run)]);
        let client = server.client();
        run_run(&client, RunCommand::SetInput { id: 1, step: "paint".into(), prompt: Some("matte black ceramic".into()), reference: None, views: vec![], set: vec!["tier=detailed".into()] }, quiet()).unwrap();
        let patch = server.last("PATCH", "/api/pipeline-runs/1/nodes/paint").unwrap().json();
        assert_eq!((patch["settings"]["prompt"].as_str(), patch["settings"]["tier"].as_str()), (Some("matte black ceramic"), Some("retexture_hd")));
        assert_eq!((patch["request"]["prompt"].as_str(), patch["request"]["spec"]["postProcess"][0].as_str()), (Some("matte black ceramic"), Some("retexture_hd")));
        // A library picture in place of the description.
        run_run(&client, RunCommand::SetInput { id: 1, step: "paint".into(), prompt: Some("stale".into()), reference: Some("image:12".into()), views: vec![], set: vec![] }, quiet()).unwrap();
        let patch = server.last("PATCH", "/api/pipeline-runs/1/nodes/paint").unwrap().json();
        assert_eq!(patch["request"]["referenceImageId"], 12);
        assert!(patch["request"].get("prompt").is_none());
        // What the step doesn't take is refused before anything is sent.
        let before = server.requests().len();
        let e = run_run(&client, RunCommand::SetInput { id: 1, step: "paint".into(), prompt: None, reference: None, views: vec![], set: vec!["colour=red".into()] }, quiet()).unwrap_err();
        assert_eq!((e.code.as_str(), e.details["problems"][0]["code"].as_str()), ("USAGE", Some("UNKNOWN_SETTING")));
        assert!(e.message.starts_with("texture has no setting \"colour\"."));
        assert_eq!(run_run(&client, RunCommand::SetInput { id: 1, step: "paint".into(), prompt: None, reference: None, views: vec![], set: vec![] }, quiet()).unwrap_err().code, "USAGE");
        assert_eq!(run_run(&client, RunCommand::SetInput { id: 1, step: "photo".into(), prompt: Some("x".into()), reference: None, views: vec![], set: vec![] }, quiet()).unwrap_err().details["problems"][0]["code"], "STEP_INVALID");
        assert_eq!(server.requests().iter().filter(|r| r.method == "PATCH").count(), 2);
        assert!(server.requests().len() > before);
    }

    #[test]
    fn set_input_uploads_a_drafts_pictures_of_each_side() {
        let dir = scratch("views");
        png(&dir.join("f.png"));
        let g = compiled("steps: { photos: { kind: seed_views }, model: { kind: generate_3d_multiview, from: photos }, paint: { kind: texture_multiview, from: model } }");
        let run = json!({ "id": 3, "pipelineId": 14, "mode": "manual", "status": "draft", "graph": runs::for_new_run(&g).to_value(), "steps": [] });
        assert_eq!(summarize_run(&run)["blocked"][0]["next"], "z3d zetta run set-input 3 paint --views front=a.png,back=b.png");
        let (_target, ticket) = uploads("inputImg/1/f.png");
        let server = TestServer::start(vec![Route::json("GET", "/api/pipeline-runs/3", run.clone()), ticket, Route::json("PATCH", "/api/pipeline-runs/3/nodes/paint", run)]);
        let views = vec![format!("front={},right=image:9", dir.join("f.png").display())];
        run_run(&server.client(), RunCommand::SetInput { id: 3, step: "paint".into(), prompt: None, reference: None, views, set: vec![] }, quiet()).unwrap();
        let patch = server.last("PATCH", "/api/pipeline-runs/3/nodes/paint").unwrap().json();
        assert_eq!(patch["settings"]["referenceViews"], json!({ "front": { "uploadKey": "inputImg/1/f.png", "name": "f.png" }, "right": { "gen2dPostId": 9 } }));
        assert_eq!(patch["request"]["referenceViews"], json!([{ "viewType": "front", "uploadKey": "inputImg/1/f.png", "name": "f.png" }, { "viewType": "right", "gen2dPostId": 9 }]));
        let two = vec!["front=a.png".to_string(), "front=b.png".to_string()];
        assert_eq!(run_run(&server.client(), RunCommand::SetInput { id: 3, step: "paint".into(), prompt: None, reference: None, views: two, set: vec![] }, quiet()).unwrap_err().code, "USAGE");
    }

    #[test]
    fn retries_a_failed_step_with_changed_settings_and_only_a_failed_one() {
        let step = |status: &str| json!({ "id": 5, "nodeId": "model", "partKey": "", "status": status, "attempt": 1, "credits": 30, "errorMessage": null, "gen3dPostId": null });
        let run = |status: &str, s: &str| json!({ "id": 3, "pipelineId": 12, "mode": "manual", "status": status, "estimatedCredits": 90, "spentCredits": 0, "graph": graph(), "steps": [step(s)] });
        let server = TestServer::start(vec![Route::json("GET", "/api/pipeline-runs/3", run("failed", "failed")), Route::json("POST", "/api/pipeline-runs/3/steps/5/retry", run("running", "ready"))]);
        let client = server.client();
        let yes = SpendArgs { yes: true, ..SpendArgs::default() };
        run_run(&client, RunCommand::StepRetry { id: 3, step_id: 5, set: vec!["polygonCount=9000".into(), "quality=ultra".into()], spend: yes.clone() }, quiet()).unwrap();
        let body = server.last("POST", "/api/pipeline-runs/3/steps/5/retry").unwrap().json();
        assert_eq!((body["settings"]["polygonCount"].as_str(), body["settings"]["quality"].as_str()), (Some("9000"), Some("ultra")));
        assert_eq!(body["request"]["faceCount"], 9000);
        // As it was: an empty body.
        run_run(&client, RunCommand::StepRetry { id: 3, step_id: 5, set: vec![], spend: yes.clone() }, quiet()).unwrap();
        assert_eq!(server.last("POST", "/api/pipeline-runs/3/steps/5/retry").unwrap().json(), json!({}));
        // A setting the step refuses, or no confirmation: nothing is retried.
        let before = server.requests().iter().filter(|r| r.method == "POST").count();
        assert_eq!(run_run(&client, RunCommand::StepRetry { id: 3, step_id: 5, set: vec!["engine=np15".into()], spend: yes.clone() }, quiet()).unwrap_err().message, "engine must be one of: n25.");
        assert_eq!(run_run(&client, RunCommand::StepRetry { id: 3, step_id: 5, set: vec!["bad".into()], spend: yes.clone() }, quiet()).unwrap_err().message, "--set \"bad\" should be key=value.");
        assert_eq!(run_run(&client, RunCommand::StepRetry { id: 3, step_id: 5, set: vec!["quality=ultra".into()], spend: SpendArgs::default() }, quiet()).unwrap_err().code, "SPEND_NOT_CONFIRMED");
        assert_eq!(server.requests().iter().filter(|r| r.method == "POST").count(), before);
        let running = TestServer::start(vec![Route::json("GET", "/api/pipeline-runs/3", run("running", "running"))]);
        assert_eq!(run_run(&running.client(), RunCommand::StepRetry { id: 3, step_id: 5, set: vec![], spend: yes }, quiet()).unwrap_err().code, "USAGE");
    }

    #[test]
    fn set_pairs_read_numbers_and_booleans() {
        let pairs = set_pairs(&["a=true".into(), "b=12".into(), "c=-1.5".into(), "d=1e5".into(), "e=x=y".into(), "b=13".into()]).unwrap();
        assert_eq!(pairs, vec![("a".into(), json!(true)), ("b".into(), json!(13)), ("c".into(), json!(-1.5)), ("d".into(), json!("1e5")), ("e".into(), json!("x=y"))]);
        assert!(set_pairs(&["=x".into()]).is_err());
    }

    #[test]
    fn a_run_uploads_its_picture_then_starts_the_batch_without_a_graph() {
        let dir = scratch("run");
        let shoe = dir.join("shoe.png");
        let bytes = png(&shoe);
        let (target, ticket) = uploads("uploads/shoe.png");
        let server = TestServer::start(vec![
            Route::json("GET", "/api/pipelines/12", record(graph())),
            Route::json("POST", "/api/pipelines/estimate", json!({ "credits": 120, "lines": [{ "nodeId": "model", "credits": 120, "count": 1 }], "perPart": null, "problems": [] })),
            ticket,
            Route::json("POST", "/api/pipelines/12/batch", json!({ "runs": [{ "id": 88, "mode": "auto", "status": "running" }] })),
        ]);
        let client = server.client();
        let none = SpendArgs::default();
        let wait = WaitArgs::default();
        let seeds = vec![shoe.display().to_string()];
        let input = |spend, mode, draft| StartInput { id: 12, seeds: seeds.clone(), views: &[], mode, draft, spend, wait: &wait, single: true };
        // No confirmation: refused, nothing uploaded or started.
        assert_eq!(start_runs(&client, input(&none, "auto", false), quiet()).unwrap_err().code, "SPEND_NOT_CONFIRMED");
        assert!(server.last("POST", "/api/pipelines/12/batch").is_none());
        // A dry run prices it and stops.
        let dry_run = SpendArgs { dry_run: true, ..none.clone() };
        let dry = start_runs(&client, input(&dry_run, "auto", false), quiet()).unwrap();
        assert_eq!((dry["dryRun"].as_bool(), dry["credits"].as_u64(), dry["runs"].as_u64()), (Some(true), Some(120), Some(1)));
        // With a limit it uploads and starts. The saved recipe is what the run copies: no graph is sent.
        let limited = SpendArgs { max_credits: Some(200), ..none.clone() };
        let started = start_runs(&client, input(&limited, "manual", false), quiet()).unwrap();
        assert_eq!((started["runs"][0]["id"].as_u64(), started["next"].as_str()), (Some(88), Some("z3d zetta run wait 88 --timeout 90s")));
        assert_eq!(server.last("POST", "/api/pipelines/12/batch").unwrap().json(), json!({ "mode": "manual", "seeds": [{ "uploadKey": "uploads/shoe.png", "name": "shoe.png" }] }));
        assert_eq!(target.last("PUT", "/put").unwrap().body, bytes);
    }

    #[test]
    fn a_draft_run_is_made_without_spending_and_says_what_to_give_it() {
        let dir = scratch("draft-run");
        let shoe = dir.join("shoe.png");
        png(&shoe);
        let g = compiled("steps: { photo: { kind: seed_picture }, model: { kind: generate_3d, from: photo }, paint: { kind: texture, from: model } }");
        let (_target, ticket) = uploads("uploads/shoe.png");
        let server = TestServer::start(vec![
            Route::json("GET", "/api/pipelines/12", record(g.to_value())),
            Route::json("POST", "/api/pipelines/estimate", json!({ "credits": 150, "lines": [], "perPart": false, "problems": [] })),
            ticket,
            Route::json("POST", "/api/pipelines/12/batch", json!({ "runs": [{ "id": 88, "mode": "auto", "status": "draft" }] })),
        ]);
        let client = server.client();
        let none = SpendArgs::default();
        let wait = WaitArgs::default();
        let seeds = vec![shoe.display().to_string()];
        // Without --draft the run needs its texture first.
        let e = start_runs(&client, StartInput { id: 12, seeds: seeds.clone(), views: &[], mode: "auto", draft: false, spend: &SpendArgs { yes: true, ..none.clone() }, wait: &wait, single: true }, quiet()).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit_code()), ("RUN_NEEDS_INPUT", exit::USAGE));
        // A draft needs no confirmation: nothing is spent until `run start`.
        let made = start_runs(&client, StartInput { id: 12, seeds: seeds.clone(), views: &[], mode: "auto", draft: true, spend: &none, wait: &wait, single: true }, quiet()).unwrap();
        assert_eq!(made["next"], "z3d zetta run set-input 88 paint --prompt \"…\" ; z3d zetta run start 88");
        let body = server.last("POST", "/api/pipelines/12/batch").unwrap().json();
        assert_eq!(body["draft"], true);
        assert!(body.get("graph").is_none());
        let waiting = WaitArgs { wait: true, ..WaitArgs::default() };
        assert_eq!(start_runs(&client, StartInput { id: 12, seeds, views: &[], mode: "auto", draft: true, spend: &none, wait: &waiting, single: true }, quiet()).unwrap_err().code, "USAGE");
    }

    #[test]
    fn sends_a_graph_only_when_the_run_copy_differs_and_runs_the_saved_recipe_when_the_sign_in_may_not_change_it() {
        let mut stale = compiled(RECIPE);
        // A request stored by an older version: z3d's copy differs at "model".
        stale.nodes[2].request = Some(json!({ "model": "n25" }).as_object().cloned().unwrap());
        let refusal = json!({ "code": "PIPELINE_EDIT_NOT_ALLOWED", "message": "Pipelines cannot be changed through the API, so a run cannot carry a graph." });
        let server = TestServer::start(vec![
            Route::json("GET", "/api/pipelines/12", record(stale.to_value())),
            Route::json("POST", "/api/pipelines/estimate", json!({ "credits": 90, "lines": [], "perPart": false, "problems": [] })),
            Route::json("POST", "/api/pipelines/12/batch", refusal).status(403).times(1),
            Route::json("POST", "/api/pipelines/12/batch", json!({ "runs": [{ "id": 7, "mode": "auto", "status": "running" }] })),
        ]);
        let wait = WaitArgs::default();
        let yes = SpendArgs { yes: true, ..SpendArgs::default() };
        start_runs(&server.client(), StartInput { id: 12, seeds: vec!["image:4".into()], views: &[], mode: "auto", draft: false, spend: &yes, wait: &wait, single: true }, quiet()).unwrap();
        let batches: Vec<Value> = server.requests().iter().filter(|r| r.path() == "/api/pipelines/12/batch").map(|r| r.json()).collect();
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0]["graph"]["nodes"][2]["request"]["faceCount"], 200_000);
        assert!(batches[1].get("graph").is_none());
        assert_eq!(batches[1]["seeds"], json!([{ "gen2dPostId": 4 }]));
    }

    #[test]
    fn seeds_are_checked_against_what_the_pipeline_starts_from() {
        assert_eq!(plan_seeds("model", &["412".into()], &[], 1).unwrap(), vec![SeedArg::Value("412".into())]);
        assert!(plan_seeds("picture", &[], &["front=a.png".into()], 1).is_err());
        let sets = plan_seeds("views", &[], &["front=a1.png,back=a2.png".into(), "front=b1.png".into()], 1).unwrap();
        assert_eq!(sets.len(), 2);
        let SeedArg::Views(first) = &sets[0] else { panic!() };
        assert_eq!((first.views.get("back").map(String::as_str), first.name.as_deref()), (Some("a2.png"), Some("a1")));
        assert!(expand_view_sets(&[], &["back=x.png".into()]).is_err());
        assert!(expand_view_sets(&[], &["front=a.png,front=b.png,top=c.png".into()]).is_err());
    }

    #[test]
    fn waiting_stops_with_exit_10_and_a_finished_run_is_summarised() {
        let running = json!({ "id": 88, "pipelineId": 12, "status": "running", "mode": "auto", "steps": [{ "id": 1, "nodeId": "model", "status": "running" }], "graph": graph() });
        let server = TestServer::start(vec![Route::json("GET", "/api/pipeline-runs/88", running)]);
        let e = wait_run(&server.client(), 88, Some(Duration::from_millis(10)), quiet()).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit_code()), ("WAIT_TIMEOUT", exit::WAIT_TIMEOUT));
        let review = json!({ "id": 9, "pipelineId": 12, "status": "running", "mode": "manual", "graph": graph(), "steps": [
            { "id": 1, "nodeId": "model", "status": "success", "gen3dPostId": 500 },
            { "id": 2, "nodeId": "rig", "status": "review" } ] });
        let s = summarize_run(&review);
        assert_eq!(s["blocked"][0]["next"], "z3d zetta run confirm-parts 9 2 --keys <part,…>");
        assert!(is_blocked(&review));
        let finals = final_steps(&review);
        assert_eq!(finals["steps"].as_array().unwrap().len(), 1);
        assert_eq!(finals["steps"][0]["nodeId"], "rig");
    }

    #[test]
    fn resuming_a_run_is_priced_by_what_remains() {
        let server = TestServer::start(vec![
            Route::json("GET", "/api/pipeline-runs/5", json!({ "id": 5, "status": "paused", "estimatedCredits": 300, "spentCredits": 120, "steps": [] })),
            Route::json("POST", "/api/pipeline-runs/5/resume", json!({ "id": 5, "status": "running", "steps": [] })),
        ]);
        let client = server.client();
        assert_eq!(run_run(&client, RunCommand::Resume { id: 5, spend: SpendArgs::default() }, quiet()).unwrap_err().code, "SPEND_NOT_CONFIRMED");
        assert_eq!(run_run(&client, RunCommand::Resume { id: 5, spend: SpendArgs { max_credits: Some(100), ..SpendArgs::default() } }, quiet()).unwrap_err().code, "SPEND_LIMIT");
        run_run(&client, RunCommand::Resume { id: 5, spend: SpendArgs { max_credits: Some(180), ..SpendArgs::default() } }, quiet()).unwrap();
        assert!(server.last("POST", "/api/pipeline-runs/5/resume").is_some());
    }

    #[test]
    fn get_shows_the_recipe_and_schema_lists_the_offered_steps() {
        let mut g = graph();
        g["nodes"][3]["position"] = json!({ "x": 950, "y": 10 });
        let v = summarize_pipeline(&record(g));
        let text = render_pipeline(&v);
        assert!(text.starts_with("# Pipeline #12 — Picture to rigged character (4 steps, starts from a picture)\nversion: 1\ntitle: Picture to rigged character\nsteps:\n  photo:\n    kind: seed_picture\n"), "{text}");
        assert!(text.contains("layout:\n  rig:\n    x: 950\n    y: 10"));
        let back = Data::from_yaml(&text).unwrap();
        assert!(matches!(recipe::compile_pipeline(&back, CompileOptions::default()), Compiled::Ok { .. }));
        let s = schema_value();
        let kinds: Vec<String> = s.get("steps").unwrap().to_value().as_array().unwrap().iter().map(|k| k["kind"].as_str().unwrap().to_string()).collect();
        assert_eq!(kinds.len(), 17);
        assert!(!kinds.contains(&"export".to_string()));
        assert_eq!(s.get("examples").unwrap().to_value().as_array().unwrap().len(), 4);
        assert!(render_schema().contains("  make: generate_3d (Generate 3D), generate_smart_3d (Generate Smart 3D)"));
    }
}
