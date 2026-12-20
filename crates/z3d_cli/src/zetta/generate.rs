//! `z3d zetta generate`: a 3D model from a text prompt, one picture, or several views, on Zetta 3D's
//! engines (N3, the default on paid plans; N2.5; N2, the one free accounts use; and the Smart
//! engines Np1 and Np1.5) — the zetta CLI's `generate`, ported.
//!
//! The request is built and checked locally first (the rules of the zetta SDK's generate builder,
//! which match what the server enforces), so a refused combination costs nothing. Then the price
//! is checked (`POST /3d/quote`), the spend is approved (`--dry-run`, `--max-credits`, `--yes`),
//! and only then are pictures made or uploaded and the job submitted (`POST /3d/generations`, with
//! an idempotency key). Scripts and agents get the asset id at once; `--wait` waits and `--out`
//! waits and downloads.
//!
//! This module also holds what `refine` shares: the paid-job path, plan checks, pictures.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::client::{Client, Req, new_key};
use super::spend::{self, Decision, SpendArgs};
use super::{Out, ZResult, ZettaError, exit, jobs, uploads};

/// Where z3d's requests say they came from (the platform groups usage by it).
pub const ORIGIN: &str = "z3d";
const PLACEHOLDER: &str = "https://placeholder.invalid/picture.png";
const MAX_PROMPT_LENGTH: usize = 1024;
const MAX_NEGATIVE_PROMPT_LENGTH: usize = 255;
const MAX_TITLE_LENGTH: usize = 255;
const MAX_TAGS: usize = 20;
const MAX_TAG_LENGTH: usize = 64;
const MAX_URL_LENGTH: usize = 2048;
pub const ULTRA_FACE_COUNT: u64 = 1_000_000;
pub const PLAN_REQUIRED_MESSAGE: &str = "Choose a plan to start generating.";
/// What a free account can still do, and where plans are (the zetta CLI's PLAN_REQUIRED hint).
pub const PLAN_REQUIRED_HINT: &str = "Free accounts make plain models with Zetta N2 (`z3d zetta generate --engine n2`) from their free credits, and 10 free pictures (`z3d zetta image generate`); everything else needs a plan. See `z3d zetta billing plans`, or redeem a trial code with `z3d zetta account redeem <code>`.";

// ------------------------------------------------------------------------------------- flags

/// The waiting flags every paid 3D job takes.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct WaitArgs {
    /// Wait for the job to finish (agents: keep it under your shell's time limit with --timeout).
    #[arg(long)]
    pub wait: bool,
    /// Stop waiting after this long (90s, 10m, 1h): exit code 10, and the job keeps running.
    #[arg(long, value_name = "DURATION")]
    pub timeout: Option<String>,
    /// Wait, then download the result files into this folder.
    #[arg(long, value_name = "FOLDER")]
    pub out: Option<PathBuf>,
}

#[derive(clap::Args, Clone, Debug)]
pub struct GenerateArgs {
    /// Describe the object (text to 3D, up to 1,024 characters). n3 and n2 build from the words;
    /// the other engines make a picture from it first. Not with --image or --view.
    #[arg(short = 'p', long)]
    pub prompt: Option<String>,
    /// What the model should leave out, up to 255 characters. n3 only, with --prompt alone (not
    /// with --image or --view).
    #[arg(long, value_name = "TEXT")]
    pub negative_prompt: Option<String>,
    /// One picture of the object: a file (PNG/JPEG/WebP, 128–5000 px, at most 8 MB), an https URL,
    /// or image:<id> from the image library.
    #[arg(short = 'i', long)]
    pub image: Option<String>,
    /// Several views as slot=picture (repeat): front (required) plus at least one of back, left, right.
    #[arg(long, value_name = "SLOT=PICTURE")]
    pub view: Vec<String>,
    /// The engine: n3 (the default on paid plans, recommended: sharper detail, 8K textures, high
    /// and ultra, parts; no low-poly or quads), n2.5 (the previous engine; adds low-poly and quads),
    /// n2 (the free accounts' engine and their default: plain models at high or ultra), np1 or
    /// np1.5 (clean topology to a polygon budget, 8K textures).
    #[arg(long, value_parser = ["n3", "n2.5", "n25", "n2", "np1", "np1.5", "np15"])]
    pub engine: Option<String>,
    /// n3: high (default, 20,000–2,000,000 polygons) or ultra (up to 5,000,000, a paid extra).
    /// n2: high (1,000–1,500,000) or ultra (up to 2,000,000). n2.5: lowpoly (1,000–20,000), high
    /// (up to 1,000,000) or ultra (up to 2,000,000). Not on np1 or np1.5.
    #[arg(long, value_parser = ["lowpoly", "high", "ultra"])]
    pub quality: Option<String>,
    /// Geometry only, no texture (cheaper).
    #[arg(long)]
    pub no_texture: bool,
    /// PBR materials (on by default for textured models).
    #[arg(long, overrides_with = "no_pbr")]
    pub pbr: bool,
    /// No PBR materials.
    #[arg(long)]
    pub no_pbr: bool,
    /// Texture detail: standard (default), detailed (HD; not n2), or extreme (8K: n3, np1 and
    /// np1.5; 8k is the same).
    #[arg(long, value_parser = ["standard", "detailed", "extreme", "8k"])]
    pub texture_quality: Option<String>,
    /// Polygon budget, within the engine's range for the quality. Defaults to the quality level's
    /// own count (the most allowed; on n3 and n2 1,000,000 on high and 2,000,000 on ultra); another
    /// count is a paid extra (`z3d zetta catalog engines`).
    #[arg(long, value_name = "N")]
    pub faces: Option<u64>,
    /// Quad topology instead of triangles (n2.5 and np1.5; not n3 or n2).
    #[arg(long)]
    pub quads: bool,
    /// Split into separate editable parts (n3 and n2.5, geometry only, not low-poly).
    #[arg(long)]
    pub parts: bool,
    /// Fit the texture to the picture (image) or to the mesh (geometry, the default). Not on n2,
    /// like the options below up to --texture-seed.
    #[arg(long, value_parser = ["image", "geometry"])]
    pub texture_alignment: Option<String>,
    /// Scale the model to real-world size.
    #[arg(long)]
    pub auto_size: bool,
    /// Remove baked-in lighting from the picture before texturing.
    #[arg(long)]
    pub delight: bool,
    /// Clean up the picture before building (slower).
    #[arg(long)]
    pub autofix: bool,
    /// Smaller files with geometry compression.
    #[arg(long)]
    pub compress: bool,
    /// Skip UV unwrapping (faster, smaller).
    #[arg(long)]
    pub no_uv: bool,
    /// Faster texturing, on a textured model at standard texture quality.
    #[arg(long)]
    pub fast_texture: bool,
    /// Upscale a small input picture before building from it. n3 only, with --image or --view.
    #[arg(long)]
    pub upscale: bool,
    /// Model seed, for reproducible results.
    #[arg(long)]
    pub seed: Option<i64>,
    /// Texture seed.
    #[arg(long)]
    pub texture_seed: Option<i64>,
    /// Remove the picture's (or views') background first (good for product photos).
    #[arg(long)]
    pub remove_bg: bool,
    /// With --view: draw the missing front/back/left/right views with AI from the one given.
    #[arg(long)]
    pub draw_missing: bool,
    /// Title in the library.
    #[arg(long)]
    pub title: Option<String>,
    /// Tags (repeat).
    #[arg(long)]
    pub tag: Vec<String>,
    /// public or private (private needs a paid plan; the plan's default when left out).
    #[arg(long, value_parser = ["public", "private"])]
    pub visibility: Option<String>,
    /// When downloading: only these formats (glb, fbx, obj, usdz …; repeat).
    #[arg(long)]
    pub format: Vec<String>,
    #[command(flatten)]
    pub spend: SpendArgs,
    #[command(flatten)]
    pub wait: WaitArgs,
}

// ---------------------------------------------------------------------------------- problems

/// One reason a request can't be sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub code: String,
    pub field: Option<String>,
    pub message: String,
}

pub fn problem(code: &str, message: impl Into<String>, field: Option<&str>) -> Problem {
    Problem { code: code.into(), field: field.map(str::to_string), message: message.into() }
}

/// One error listing everything that must change: PLAN_REQUIRED, PLAN_CAPABILITY_REQUIRED or
/// BUILD_PROBLEMS.
pub fn fail_on_problems(problems: &[Problem], what: &str) -> ZettaError {
    let list: Vec<Value> = problems.iter().map(|p| json!({ "code": p.code, "field": p.field, "message": p.message })).collect();
    if let Some(required) = problems.iter().find(|p| p.code == "PLAN_REQUIRED") {
        let message = if required.message.is_empty() { PLAN_REQUIRED_MESSAGE } else { required.message.as_str() };
        let mut e = ZettaError::new("PLAN_REQUIRED", message).details(json!({ "problems": list }));
        e.status = 403;
        return e.hint(PLAN_REQUIRED_HINT);
    }
    let plan_gate = problems.iter().any(|p| p.code.ends_with("_NOT_AVAILABLE") || p.code == "PLAN_CAPABILITY_REQUIRED");
    let message = format!("{what}: {}", problems.iter().map(|p| p.message.as_str()).collect::<Vec<_>>().join(" "));
    let mut e = ZettaError::new(if plan_gate { "PLAN_CAPABILITY_REQUIRED" } else { "BUILD_PROBLEMS" }, message).details(json!({ "problems": list }));
    if plan_gate {
        e.status = 403;
    }
    e
}

/// Numbers as the server prints them: 1,000,000.
pub fn format_count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn is_http_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
    rest.is_some_and(|r| r.chars().next().is_some_and(|c| !c.is_whitespace() && c != '/' && c != '?' && c != '#'))
}

/// A URL the server would refuse becomes a problem; returns the trimmed URL either way.
pub fn check_url(problems: &mut Vec<Problem>, field: &str, raw: &str, what: &str) -> String {
    let url = raw.trim().to_string();
    if !is_http_url(&url) {
        problems.push(problem("INVALID_URL", format!("{what} must start with http:// or https://."), Some(field)));
    } else if url.len() > MAX_URL_LENGTH {
        problems.push(problem("URL_TOO_LONG", format!("{what} is longer than {} characters.", format_count(MAX_URL_LENGTH as u64)), Some(field)));
    }
    url
}

/// The metadata every create request may carry, checked and in the shape it travels.
#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub title: Option<String>,
    pub tags: Option<Vec<String>>,
    pub availability: Option<String>,
}

pub fn build_metadata(title: Option<&str>, tags: &[String], availability: Option<&str>, problems: &mut Vec<Problem>) -> Metadata {
    let mut out = Metadata::default();
    let title = title.map(str::trim).unwrap_or("");
    if title.chars().count() > MAX_TITLE_LENGTH {
        problems.push(problem("TITLE_TOO_LONG", format!("The title must be {MAX_TITLE_LENGTH} characters or fewer."), Some("title")));
    } else if !title.is_empty() {
        out.title = Some(title.to_string());
    }
    let tags: Vec<String> = tags.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
    if tags.len() > MAX_TAGS {
        problems.push(problem("TOO_MANY_TAGS", format!("Use at most {MAX_TAGS} tags."), Some("tags")));
    } else if tags.iter().any(|t| t.chars().count() > MAX_TAG_LENGTH) {
        problems.push(problem("TAG_TOO_LONG", format!("Each tag must be {MAX_TAG_LENGTH} characters or fewer."), Some("tags")));
    } else if !tags.is_empty() {
        out.tags = Some(tags);
    }
    if let Some(a) = availability {
        if a == "public" || a == "private" {
            out.availability = Some(a.to_string());
        } else {
            problems.push(problem("INVALID_AVAILABILITY", "availability must be public or private.", Some("availability")));
        }
    }
    out
}

pub fn apply_metadata(request: &mut Map<String, Value>, metadata: &Metadata) {
    if let Some(t) = &metadata.title {
        request.insert("title".into(), json!(t));
    }
    if let Some(t) = &metadata.tags {
        request.insert("tags".into(), json!(t));
    }
    if let Some(a) = &metadata.availability {
        request.insert("availability".into(), json!(a));
    }
}

// ------------------------------------------------------------------------------- face limits

/// The polygon count the server accepts, read as the server reads it: from the model, the base
/// and modifiers, and the topology.
pub fn face_limits(model: &str, base: &str, modifiers: &[String], quad: bool) -> (u64, u64) {
    match model {
        "np1" => (48, 20_000),
        "np15" => {
            if quad {
                (48, 25_000)
            } else {
                (48, 50_000)
            }
        }
        "r1" => {
            if quad {
                (500, 10_000)
            } else {
                (500, 20_000)
            }
        }
        // Zetta N3: to 2,000,000 triangles, or 5,000,000 with Ultra; 20,000 is the engine's floor.
        "n3" => {
            if modifiers.iter().any(|m| m == "detailed_geometry") {
                (20_000, 5_000_000)
            } else {
                (20_000, 2_000_000)
            }
        }
        // Zetta N2: to 1,500,000, or 2,000,000 with Ultra. Triangles only.
        "n2" => {
            if modifiers.iter().any(|m| m == "detailed_geometry") {
                (1_000, 2_000_000)
            } else {
                (1_000, 1_500_000)
            }
        }
        "n25" => {
            if base == "lowpoly" {
                if quad { (500, 10_000) } else { (1_000, 20_000) }
            } else if modifiers.iter().any(|m| m == "detailed_geometry") {
                if quad { (1_000, 150_000) } else { (1_000, 2_000_000) }
            } else if quad {
                (1_000, 150_000)
            } else {
                (1_000, 1_000_000)
            }
        }
        _ => (3_100, 1_500_000),
    }
}

// ------------------------------------------------------------------------------- the builder

/// The generation engines, newest and recommended first.
pub const GENERATE_ENGINES: [&str; 5] = ["n3", "n25", "n2", "np1", "np15"];
/// The engine a paid plan's generation runs on when none is named.
pub const DEFAULT_ENGINE: &str = "n3";
/// The one engine a free account generates on (from its free credits), and its default.
pub const FREE_ENGINE: &str = "n2";

/// What each engine can be asked for (the SDK's capability table).
struct Caps {
    label: &'static str,
    quality_rungs: bool,
    low_poly: bool,
    detail_level: bool,
    hd_texture: bool,
    extreme_texture: bool,
    parts: bool,
    quad_any_base: bool,
    /// A prompt goes to the engine itself: no picture is drawn first.
    bare_prompt: bool,
    /// Enlarges a small input picture before building.
    upscale: bool,
    /// Takes a negative prompt, with a prompt alone.
    negative_prompt: bool,
    /// The free tuning options (auto size, alignment, delight, autofix, compression, UVs, fast
    /// texture, seeds); the server refuses each by name on an engine without them.
    tuning: bool,
    /// The counts High and Ultra open on, where below the rung's ceiling.
    default_faces: Option<(u64, u64)>,
}

fn caps(engine: &str) -> Caps {
    let base = Caps { label: "Zetta N2.5", quality_rungs: true, low_poly: true, detail_level: true, hd_texture: true, extreme_texture: false, parts: true, quad_any_base: true, bare_prompt: false, upscale: false, negative_prompt: false, tuning: true, default_faces: None };
    match engine {
        "n3" => Caps { label: "Zetta N3", low_poly: false, extreme_texture: true, quad_any_base: false, bare_prompt: true, upscale: true, negative_prompt: true, default_faces: Some((1_000_000, 2_000_000)), ..base },
        "n2" => Caps { label: "Zetta N2", low_poly: false, hd_texture: false, parts: false, quad_any_base: false, bare_prompt: true, tuning: false, default_faces: Some((1_000_000, 2_000_000)), ..base },
        "np1" => Caps { label: "Zetta Np1", quality_rungs: false, low_poly: false, detail_level: false, extreme_texture: true, parts: false, quad_any_base: false, ..base },
        "np15" => Caps { label: "Zetta Np1.5", quality_rungs: false, low_poly: false, detail_level: false, extreme_texture: true, parts: false, ..base },
        _ => base,
    }
}

pub fn engine_label(engine: &str) -> &'static str {
    caps(engine).label
}

const ENGINE_LIST: &str = "n3 (the default), n2.5 and n2 (Generate 3D; n2 is the free accounts' engine), np1 and np1.5 (Generate Smart 3D)";

/// The engine named by its public spelling (n2.5, np1.5) or id (n25, np15); `None` when none is.
pub fn engine_id(value: Option<&str>) -> ZResult<Option<String>> {
    let Some(v) = value else { return Ok(None) };
    let id = v.to_ascii_lowercase().replace("zetta ", "").replace('.', "");
    match id.as_str() {
        "n3" | "n25" | "n2" | "np1" | "np15" => Ok(Some(id)),
        "n1" => Err(ZettaError::usage(format!("Zetta N1 has been retired. Use Zetta N3, N2.5 or Np1. Engines: {ENGINE_LIST}."))),
        _ => Err(ZettaError::usage(format!("Unknown engine \"{v}\". Engines: {ENGINE_LIST} (see `z3d zetta catalog engines`)."))),
    }
}

/// Whether the plan behind these entitlements is paid (`allowsPrivateGenerations` is false exactly
/// on a free account). Unknown counts as paid: the server decides.
pub fn has_paid_plan(ent: Option<&Value>) -> bool {
    ent.is_none_or(|e| e["allowsPrivateGenerations"].as_bool() != Some(false))
}

/// The engine a generation runs on when none is named: N3 on a paid plan, N2 on a free one.
pub fn default_engine_for(ent: Option<&Value>) -> &'static str {
    if has_paid_plan(ent) { DEFAULT_ENGINE } else { FREE_ENGINE }
}

/// Whether a text prompt is made into a picture before it reaches the engine: on every engine but
/// N3 and N2, which build from the words themselves.
pub fn needs_image_for_prompt(engine: &str) -> bool {
    !(GENERATE_ENGINES.contains(&engine) && caps(engine).bare_prompt)
}

/// Options for one generation, in the SDK builder's terms.
#[derive(Clone, Debug, Default)]
pub struct GenInput {
    pub engine: String,
    pub prompt: Option<String>,
    /// What to leave out (N3, with a prompt alone).
    pub negative_prompt: Option<String>,
    /// Enlarge a small input picture first (N3, with a picture or views).
    pub upscale: bool,
    pub image_url: Option<String>,
    pub image_from_prompt: bool,
    /// slot → URL.
    pub views: Vec<(String, String)>,
    pub quality: Option<String>,
    /// Some("geometry") for --no-texture.
    pub output: Option<String>,
    pub pbr: Option<bool>,
    pub face_count: Option<u64>,
    pub quad: bool,
    pub texture_quality: Option<String>,
    pub parts: bool,
    /// original_image | geometry.
    pub texture_alignment: Option<String>,
    pub auto_size: bool,
    pub delight: bool,
    pub autofix_image: bool,
    pub compress_geometry: bool,
    pub export_uv: Option<bool>,
    pub texture_fast: bool,
    pub model_seed: Option<i64>,
    pub texture_seed: Option<i64>,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub availability: Option<String>,
    /// The plan's allowsCustomFaceCount (None: unknown, treated as allowed).
    pub allows_custom_face_count: Option<bool>,
}

/// A request ready to price and send.
#[derive(Clone, Debug)]
pub struct Built {
    pub request: Value,
    pub quote: Value,
    pub warnings: Vec<String>,
}

const VIEW_TYPES: [&str; 8] = ["front", "left", "right", "back", "top", "bottom", "left_front", "right_front"];
const FOUR_VIEWS: [&str; 4] = ["front", "back", "left", "right"];
/// The order views travel in, as the Studio sends them: front last.
const VIEW_SUBMIT_ORDER: [&str; 4] = ["left", "right", "back", "front"];

/// The SDK's `buildGenerateRequest`: exactly the `POST /3d/generations` body the Studio sends for
/// the same choices, or every problem with them.
pub fn build_generate(input: &GenInput) -> Result<Built, Vec<Problem>> {
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    let engine = input.engine.as_str();
    if !GENERATE_ENGINES.contains(&engine) {
        let message = match engine {
            "n1" => "Zetta N1 has been retired. Use Zetta N3, N2.5 or Np1.".to_string(),
            "r1" => "Zetta R1 only rebuilds topology. Use it with refine retopo, and generate with n3, n25, n2, np1 or np15.".to_string(),
            _ => format!("engine must be one of: {}.", GENERATE_ENGINES.join(", ")),
        };
        return Err(vec![problem(if engine == "n1" { "ENGINE_RETIRED" } else { "INVALID_OPTION" }, message, Some("engine"))]);
    }
    let caps = caps(engine);
    let label = caps.label;
    let prompt = input.prompt.as_deref().map(str::trim).unwrap_or("").to_string();
    let image_url = input.image_url.as_deref().map(str::trim).unwrap_or("").to_string();
    let views: Vec<(String, String)> = input.views.iter().filter(|(_, u)| !u.trim().is_empty()).cloned().collect();
    let multi_view = !views.is_empty();

    if prompt.chars().count() > MAX_PROMPT_LENGTH {
        problems.push(problem("PROMPT_TOO_LONG", format!("The prompt must be {} characters or fewer.", format_count(MAX_PROMPT_LENGTH as u64)), Some("prompt")));
    }

    // The rung.
    let mut quality = "high".to_string();
    if let Some(q) = &input.quality {
        if !["lowpoly", "high", "ultra"].contains(&q.as_str()) {
            problems.push(problem("INVALID_OPTION", "quality must be one of: lowpoly, high, ultra.", Some("quality")));
        } else if !caps.quality_rungs && q != "high" {
            let (min, max) = face_limits(engine, "textured", &[], false);
            problems.push(problem("QUALITY_NOT_SUPPORTED", format!("{label} has no quality levels. Set faceCount ({}–{}) instead.", format_count(min), format_count(max)), Some("quality")));
        } else if q == "lowpoly" && !caps.low_poly {
            problems.push(problem("LOWPOLY_NOT_SUPPORTED", format!("{label} does not build low-poly meshes. Use the Smart engines Zetta Np1 or Np1.5 (clean topology to a polygon budget), or Zetta N2.5's low-poly level (paid plans)."), Some("quality")));
        } else {
            quality = q.clone();
        }
    }

    let parts = input.parts;
    let mut output = if parts { "geometry".to_string() } else { "textured".to_string() };
    if let Some(o) = &input.output {
        if o == "textured" || o == "geometry" {
            output = o.clone();
        } else {
            problems.push(problem("INVALID_OPTION", "output must be one of: textured, geometry.", Some("output")));
        }
    } else if parts {
        warnings.push("A mesh in parts comes out untextured, so output is geometry.".to_string());
    }

    let quad = input.quad;
    let mut texture_quality = "standard".to_string();
    if let Some(t) = &input.texture_quality {
        let t = if t.eq_ignore_ascii_case("8k") { "extreme".to_string() } else { t.clone() };
        if ["standard", "detailed", "extreme"].contains(&t.as_str()) {
            texture_quality = t;
        } else {
            problems.push(problem("INVALID_OPTION", "textureQuality must be one of: standard, detailed, extreme.", Some("textureQuality")));
        }
    }

    let base = if quality == "lowpoly" && caps.low_poly {
        "lowpoly"
    } else if output == "geometry" {
        "geometry_only"
    } else {
        "textured"
    };

    // Parts.
    if parts {
        if !caps.parts {
            problems.push(problem("PARTS_NOT_SUPPORTED", format!("{label} cannot generate a mesh in parts. Use Zetta N3 or N2.5, or split the finished mesh with refine segment."), Some("parts")));
        } else {
            if quality == "lowpoly" {
                problems.push(problem("PARTS_NOT_AT_LOWPOLY", "A mesh in parts cannot be low-poly. Choose quality high or ultra, or turn off parts.", Some("parts")));
            }
            if output != "geometry" {
                problems.push(problem("PARTS_NEED_GEOMETRY", "A mesh in parts comes out untextured. Choose output geometry, or turn off parts.", Some("output")));
            }
            if quad {
                problems.push(problem("PARTS_NEED_TRIANGLES", "A mesh in parts comes out as triangles. Choose polygonType triangle, or turn off parts.", Some("polygonType")));
            }
        }
    }

    // Topology.
    if quad && !caps.quad_any_base {
        problems.push(problem("QUADS_NOT_SUPPORTED", format!("{label} builds triangles only. Use the Smart engine Zetta Np1.5, or Zetta N2.5, for quads."), Some("polygonType")));
    }

    // Texture options.
    if input.pbr == Some(true) && output == "geometry" {
        problems.push(problem("PBR_NEEDS_TEXTURE", "PBR materials describe a texture, and the geometry output has none. Choose output textured, or turn off pbr.", Some("pbr")));
    }
    let pbr = input.pbr.unwrap_or(true) && output == "textured";
    if texture_quality != "standard" {
        if output == "geometry" {
            problems.push(problem("TEXTURE_QUALITY_NEEDS_TEXTURE", "A texture quality needs a textured output. Choose output textured, or textureQuality standard.", Some("textureQuality")));
        } else if texture_quality == "detailed" && !caps.hd_texture {
            problems.push(problem("TEXTURE_QUALITY_NOT_SUPPORTED", format!("{label} has no detailed texture option."), Some("textureQuality")));
        } else if texture_quality == "extreme" && !caps.extreme_texture {
            problems.push(problem("TEXTURE_QUALITY_NOT_SUPPORTED", format!("{label} has no extreme (8K) texture option. Use Zetta N3, Np1 or Np1.5{}.", if caps.hd_texture { ", or textureQuality detailed" } else { "" }), Some("textureQuality")));
        }
    }

    // The spec.
    let mut modifiers: Vec<String> = Vec::new();
    if multi_view {
        modifiers.push("multi_view".into());
    }
    if pbr {
        modifiers.push("pbr".into());
    }
    if quality == "ultra" && caps.detail_level {
        modifiers.push("detailed_geometry".into());
    }
    let parts_billed = parts && caps.parts && output == "geometry" && quality != "lowpoly";
    if parts_billed {
        modifiers.push("generate_parts".into());
    }
    if output == "textured" {
        if texture_quality == "extreme" && caps.extreme_texture {
            modifiers.push("extreme_texture".into());
        } else if texture_quality == "detailed" && caps.hd_texture {
            modifiers.push("detailed_texture".into());
        }
    }

    // Face count.
    let allows_custom = input.allows_custom_face_count != Some(false);
    let mut face_count: Option<u64> = None;
    if !allows_custom {
        if input.face_count.is_some() {
            problems.push(problem("CUSTOM_FACE_COUNT_NOT_AVAILABLE", "Your plan cannot choose a polygon count. Remove faceCount.", Some("faceCount")));
        }
    } else {
        // The rung's own default: its preset where the engine has one (N3, N2), else the most it
        // allows, read on the rung's textured base.
        let rung_base = if quality == "lowpoly" && caps.low_poly { "lowpoly" } else { "textured" };
        let rung_mods: Vec<String> = if quality == "ultra" && caps.detail_level { vec!["detailed_geometry".into()] } else { vec![] };
        let (rung_min, rung_max) = face_limits(engine, rung_base, &rung_mods, quad);
        let preset = caps.default_faces.and_then(|(high, ultra)| match quality.as_str() {
            "high" => Some(high),
            "ultra" => Some(ultra),
            _ => None,
        });
        let fallback = preset.filter(|p| (rung_min..=rung_max).contains(p)).unwrap_or(rung_max);
        let count = input.face_count.unwrap_or(fallback);
        let (min, max) = face_limits(engine, base, &modifiers, quad);
        if count < min || count > max {
            problems.push(problem("FACE_COUNT_OUT_OF_RANGE", format!("faceCount must be between {} and {} for {label} at this quality and topology.", format_count(min), format_count(max)), Some("faceCount")));
        }
        face_count = Some(count);
        if input.face_count.is_some_and(|c| c != fallback) {
            modifiers.push("custom_face_count".into());
        }
    }

    // Where it starts from.
    let mut request = Map::new();
    request.insert("spec".into(), json!({ "generation": { "base": base, "modifiers": modifiers } }));
    if multi_view {
        if !prompt.is_empty() {
            problems.push(problem("PROMPT_WITH_VIEWS", "Send views or a prompt, not both. A prompt makes one picture, not several views.", Some("prompt")));
        }
        if !image_url.is_empty() {
            problems.push(problem("IMAGE_WITH_VIEWS", "Send views or imageUrl, not both. Put the main picture in views.front.", Some("imageUrl")));
        }
        if input.image_from_prompt && prompt.is_empty() {
            warnings.push("imageFromPrompt was ignored: it describes a single picture made from a prompt.".into());
        }
        let mut by_type: Vec<(String, String)> = Vec::new();
        for (slot, raw) in &views {
            if !VIEW_TYPES.contains(&slot.as_str()) {
                problems.push(problem("INVALID_VIEW", format!("views.{slot} is not a view. Use {}.", FOUR_VIEWS.join(", ")), Some(&format!("views.{slot}"))));
                continue;
            }
            if !FOUR_VIEWS.contains(&slot.as_str()) {
                problems.push(problem("VIEW_NOT_SUPPORTED", format!("{label} takes {} views, not {slot}.", FOUR_VIEWS.join(", ")), Some(&format!("views.{slot}"))));
                continue;
            }
            let url = check_url(&mut problems, &format!("views.{slot}"), raw, &format!("The {slot} view address"));
            by_type.retain(|(s, _)| s != slot);
            by_type.push((slot.clone(), url));
        }
        if !by_type.iter().any(|(s, _)| s == "front") {
            problems.push(problem("FRONT_VIEW_REQUIRED", format!("A multi-view generation on {label} needs the front view."), Some("views.front")));
        }
        if !by_type.is_empty() && by_type.len() < 2 {
            problems.push(problem("TOO_FEW_VIEWS", format!("{label} needs at least 2 views. Use imageUrl for a single picture."), Some("views")));
        }
        let ordered: Vec<Value> = VIEW_SUBMIT_ORDER.iter().filter_map(|slot| by_type.iter().find(|(s, _)| s == slot).map(|(s, u)| json!({ "viewType": s, "imageUrl": u }))).collect();
        request.insert("multiViewImages".into(), Value::Array(ordered));
    } else {
        let has_image = !image_url.is_empty();
        let has_prompt = !prompt.is_empty();
        let from_prompt = input.image_from_prompt && has_image && has_prompt;
        if has_image && has_prompt && !from_prompt {
            problems.push(problem("PROMPT_AND_IMAGE", "Use either a prompt or an image, not both. Set imageFromPrompt when the image was made from this prompt.", Some("prompt")));
        }
        if !has_image && !has_prompt {
            problems.push(problem("NO_INPUT", "Give a prompt, an imageUrl or views to generate from.", Some("imageUrl")));
        }
        if has_prompt && !has_image && !caps.bare_prompt {
            warnings.push(format!("{label} builds from a picture, so the server draws one from the prompt first, unseen. To see or choose it, make the picture yourself and send it as imageUrl with imageFromPrompt."));
        }
        if input.image_from_prompt && !from_prompt {
            warnings.push("imageFromPrompt was ignored: it needs both a prompt and an imageUrl.".into());
        }
        let url = if has_image { check_url(&mut problems, "imageUrl", &image_url, "The image address") } else { String::new() };
        if from_prompt {
            request.insert("imageUrl".into(), json!(url));
            request.insert("prompt".into(), json!(prompt));
            request.insert("imageFromPrompt".into(), json!(true));
        } else if has_image {
            request.insert("imageUrl".into(), json!(url));
        } else if has_prompt {
            request.insert("prompt".into(), json!(prompt));
        }
    }

    // N3's extras.
    let negative = input.negative_prompt.as_deref().map(str::trim).unwrap_or("");
    if !negative.is_empty() {
        if !caps.negative_prompt {
            problems.push(problem("NEGATIVE_PROMPT_NOT_SUPPORTED", format!("{label} does not take a negative prompt. That is a Zetta N3 option."), Some("negativePrompt")));
        } else if multi_view || !image_url.is_empty() || prompt.is_empty() {
            problems.push(problem("NEGATIVE_PROMPT_NEEDS_PROMPT", "A negative prompt only works with a prompt alone, not with a picture or views.", Some("negativePrompt")));
        } else if negative.chars().count() > MAX_NEGATIVE_PROMPT_LENGTH {
            problems.push(problem("NEGATIVE_PROMPT_TOO_LONG", format!("The negative prompt must be {MAX_NEGATIVE_PROMPT_LENGTH} characters or fewer."), Some("negativePrompt")));
        } else {
            request.insert("negativePrompt".into(), json!(negative));
        }
    }
    if input.upscale {
        if !caps.upscale {
            problems.push(problem("UPSCALE_NOT_SUPPORTED", format!("{label} does not upscale the input picture. That is a Zetta N3 option."), Some("upscale")));
        } else if !multi_view && image_url.is_empty() {
            problems.push(problem("UPSCALE_NEEDS_PICTURE", "upscale enlarges the input picture, so it needs an image or views, not a prompt alone.", Some("upscale")));
        } else {
            request.insert("upscale".into(), json!(true));
        }
    }

    if let Some(c) = face_count {
        request.insert("faceCount".into(), json!(c));
    }
    // Quads ride on any base where the engine takes them; never beside parts.
    if caps.quad_any_base && !(parts_billed && quad) {
        request.insert("polygonType".into(), json!(if quad { "quadrilateral" } else { "triangle" }));
    }
    if base == "lowpoly" && output == "geometry" && caps.low_poly {
        request.insert("generationType".into(), json!("Geometry"));
    }

    let metadata = build_metadata(input.title.as_deref(), &input.tags, input.availability.as_deref(), &mut problems);
    if let Some(a) = &metadata.availability {
        request.insert("availability".into(), json!(a));
    }
    // The free tuning options: sent only when they change something, on the engines that take them.
    if !caps.tuning {
        // Zetta N2 has none: the server refuses each by name, so a choice is refused here first.
        let asked: Vec<&str> = [
            ("autoSize", input.auto_size),
            ("textureAlignment", input.texture_alignment.as_deref().is_some_and(|t| t != "original_image")),
            ("autofixImage", input.autofix_image),
            ("compressGeometry", input.compress_geometry),
            ("delight", input.delight),
            ("exportUv", input.export_uv == Some(false)),
            ("textureFast", input.texture_fast),
            ("modelSeed", input.model_seed.is_some()),
            ("textureSeed", input.texture_seed.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, on)| on.then_some(name))
        .collect();
        if let Some(first) = asked.first() {
            problems.push(problem("TUNING_NOT_SUPPORTED", format!("{label} does not take {}. Leave {} out, or use Zetta N3, N2.5, Np1 or Np1.5.", asked.join(", "), if asked.len() > 1 { "them" } else { "it" }), Some(first)));
        }
    } else {
        if input.auto_size {
            request.insert("autoSize".into(), json!(true));
        }
        match input.texture_alignment.as_deref() {
            Some("original_image") => {}
            Some("geometry") | None => {
                // The Studio's default (fit to mesh) differs from the engine's, so it is sent.
                request.insert("textureAlignment".into(), json!("geometry"));
            }
            Some(_) => problems.push(problem("INVALID_OPTION", "textureAlignment must be one of: original_image, geometry.", Some("textureAlignment"))),
        }
        if input.autofix_image {
            request.insert("autofixImage".into(), json!(true));
        }
        if input.compress_geometry {
            request.insert("compressGeometry".into(), json!(true));
        }
        if input.delight {
            request.insert("delight".into(), json!(true));
        }
        if input.export_uv == Some(false) {
            request.insert("exportUv".into(), json!(false));
        }
        // Only on a textured model at standard quality, as the Studio sends it.
        if input.texture_fast {
            if output != "textured" {
                warnings.push("textureFast speeds up texturing, and this model is untextured, so it is ignored here.".into());
            } else if texture_quality != "standard" {
                warnings.push("textureFast only speeds up the standard texture tier, so it is ignored here.".into());
            } else {
                request.insert("textureFast".into(), json!(true));
            }
        }
        if let Some(s) = input.model_seed {
            request.insert("modelSeed".into(), json!(s));
        }
        if let Some(s) = input.texture_seed {
            request.insert("textureSeed".into(), json!(s));
        }
    }
    if let Some(t) = &metadata.title {
        request.insert("title".into(), json!(t));
    }
    if let Some(t) = &metadata.tags {
        request.insert("tags".into(), json!(t));
    }
    request.insert("model".into(), json!(engine));
    request.insert("origin".into(), json!(ORIGIN));
    if !allows_custom {
        warnings.push("Your plan cannot choose a polygon count, so none is sent and the engine uses its own.".into());
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let quote = json!({ "generation": { "base": base, "modifiers": modifiers }, "model": engine });
    Ok(Built { request: Value::Object(request), quote, warnings })
}

// ------------------------------------------------------------------------------ entitlements

/// The plan's limits (`GET /3d/entitlements`), to fail early; missing data never blocks.
pub fn plan_limits(client: &Client) -> Option<Value> {
    client.get("/3d/entitlements").ok().map(|v| v.get("entitlements").cloned().unwrap_or(v)).filter(Value::is_object)
}

/// Every plan rule a request breaks (the SDK's `checkEntitlements`). A free account may run plain
/// Zetta N2 generations only; anything else gets one answer, PLAN_REQUIRED.
pub fn check_entitlements(request: &Value, ent: &Value) -> Vec<Problem> {
    let flag = |k: &str| ent[k].as_bool().unwrap_or(true);
    let num = |k: &str| ent[k].as_f64().unwrap_or(f64::MAX);
    let generation = &request["spec"]["generation"];
    let post: Vec<&str> = request["spec"]["postProcess"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let named = request["model"].as_str().unwrap_or("").trim().to_ascii_lowercase();
    let on_n2 = named == FREE_ENGINE && !generation.is_null();
    let plain = !generation.is_null() && post.is_empty();
    if ent["allowsPrivateGenerations"].as_bool() == Some(false) && !(on_n2 && plain) {
        let message = if plain && generation["base"] != "gaussian_splat" {
            let engine = if GENERATE_ENGINES.contains(&named.as_str()) { format!("{} needs a paid plan", engine_label(&named)) } else { "This needs a paid plan".to_string() };
            format!("{engine}. Free accounts generate with Zetta N2 (engine n2) from their free credits; choose a plan for every engine.")
        } else {
            PLAN_REQUIRED_MESSAGE.to_string()
        };
        return vec![problem("PLAN_REQUIRED", message, Some("plan"))];
    }
    let mut problems = Vec::new();
    let base = generation["base"].as_str().unwrap_or("");
    let modifiers: Vec<&str> = generation["modifiers"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let model = if generation.is_null() && post.contains(&"smart_topology") { "r1".to_string() } else { request["model"].as_str().unwrap_or("n25").trim().to_ascii_lowercase() };
    // Zetta N3 rides N2.5's flag, as on the server.
    if model == "n3" && !flag("allowsZettaN25") {
        problems.push(problem("MODEL_NOT_AVAILABLE", format!("Zetta N3 is available on paid plans. {PLAN_REQUIRED_MESSAGE}"), Some("engine")));
    }
    if model == "n25" && !flag("allowsZettaN25") {
        problems.push(problem("MODEL_NOT_AVAILABLE", format!("Zetta N2.5 is available on paid plans. {PLAN_REQUIRED_MESSAGE}"), Some("engine")));
    }
    if (model == "np1" || model == "np15") && !flag("allowsZettaNp1") {
        problems.push(problem("MODEL_NOT_AVAILABLE", format!("Generate Smart 3D runs on {}, which is available on paid plans. {PLAN_REQUIRED_MESSAGE}", if model == "np1" { "Zetta Np1" } else { "the Zetta Np line" }), Some("engine")));
    }
    if !post.is_empty() && !flag("allowsPostProcess") {
        problems.push(problem("TOOLS_NOT_AVAILABLE", "Retopology, segmentation, texturing, rigging and format conversion are available on paid plans. Your plan generates models from text and images.", Some("tool")));
    }
    if request["availability"].as_str().is_some_and(|a| a.trim().eq_ignore_ascii_case("private")) && !flag("allowsPrivateGenerations") {
        problems.push(problem("PRIVATE_NOT_AVAILABLE", "Keeping a model private is available on paid plans. Models made on your plan are public.", Some("availability")));
    }
    let views = request["multiViewImages"].as_array().map_or(0, Vec::len) as f64;
    // Zetta N2 takes the whole set of views on every plan, free accounts included.
    let max_views = if on_n2 { num("maxMultiViewImages").max(4.0) } else { num("maxMultiViewImages") };
    if views > 0.0 {
        if max_views <= 0.0 {
            problems.push(problem("MULTI_VIEW_NOT_AVAILABLE", "Multi-view input is available on paid plans. Your plan generates from a single reference image.", Some("views")));
        } else if views > max_views {
            problems.push(problem("MULTI_VIEW_TOO_MANY_IMAGES", format!("Your plan takes up to {max_views} multi-view images and this request has {views}. Four views — front, back, left and right — is the most a generation takes."), Some("views")));
        }
    }
    if modifiers.contains(&"multi_view") && views == 0.0 && max_views <= 0.0 {
        problems.push(problem("MULTI_VIEW_NOT_AVAILABLE", "Multi-view input is available on paid plans. Your plan generates from a single reference image.", Some("views")));
    }
    if base == "lowpoly" && !flag("allowsLowPoly") && !on_n2 {
        problems.push(problem("LOWPOLY_NOT_AVAILABLE", "Low-poly generation is available on paid plans. Your plan generates at standard density.", Some("quality")));
    }
    if request["polygonType"] == "quadrilateral" && !flag("allowsQuadMesh") {
        problems.push(problem("QUAD_MESH_NOT_AVAILABLE", "Quad meshes are available on paid plans, on both low-poly generation and retopology. Your plan outputs triangles.", Some("polygonType")));
    }
    // On Zetta N2 the polygon count and Ultra are open on every plan.
    if modifiers.contains(&"custom_face_count") && !flag("allowsCustomFaceCount") && !on_n2 {
        problems.push(problem("CUSTOM_FACE_COUNT_NOT_AVAILABLE", "Choosing your own polygon count is available on paid plans. Your plan generates at the density its quality setting implies.", Some("faceCount")));
    }
    let asks_ultra = modifiers.contains(&"detailed_geometry") || request["faceCount"].as_u64().is_some_and(|c| c >= ULTRA_FACE_COUNT);
    if asks_ultra && num("maxFaceCount") < ULTRA_FACE_COUNT as f64 && !on_n2 {
        problems.push(problem("ULTRA_DETAIL_NOT_AVAILABLE", "Ultra detail is available on paid plans. Your plan can generate at every other quality level.", Some("quality")));
    }
    problems
}

// ---------------------------------------------------------------------------------- base64

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn base64_decode(text: &str) -> ZResult<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return Err(ZettaError::new("INVALID_RESPONSE", "The server sent a picture that couldn't be read.")),
        } as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

// -------------------------------------------------------------------------------- pictures

pub fn is_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn library_id(value: &str) -> Option<u64> {
    value.strip_prefix("image:").and_then(|n| n.parse().ok())
}

/// A picture in the image library: its URL (there's no detail route; the pages are searched).
pub fn image_library_url(client: &Client, id: u64) -> ZResult<String> {
    for page in 1..=50u32 {
        let result = client.get_with("/2d", Req::query(&[("page", Some(page.to_string())), ("pageSize", Some("100".into()))]))?;
        let items = result["items"].as_array().cloned().unwrap_or_default();
        if let Some(found) = items.iter().find(|i| i["id"].as_u64() == Some(id)) {
            return found["images"][0]["url"].as_str().map(str::to_string).ok_or_else(|| ZettaError::new("NOT_FOUND", format!("image:{id} has no picture file.")));
        }
        let page_size = result["pageSize"].as_u64().unwrap_or(100).max(1);
        if items.is_empty() || u64::from(page) * page_size >= result["total"].as_u64().unwrap_or(0) {
            break;
        }
    }
    let mut e = ZettaError::new("NOT_FOUND", format!("There is no picture image:{id} in your image library."));
    e.status = 404;
    Err(e)
}

/// Downloads a URL (no sign-in: pre-signed and public links) and returns its bytes.
pub fn fetch_bytes(client: &Client, url: &str) -> ZResult<Vec<u8>> {
    let temp = std::env::temp_dir().join(format!("{}.download", new_key()));
    client.download(url, &temp)?;
    let bytes = std::fs::read(&temp)?;
    let _ = std::fs::remove_file(&temp);
    Ok(bytes)
}

/// The content type of picture bytes (PNG when it can't be told).
pub fn picture_type(bytes: &[u8]) -> &'static str {
    uploads::detect(&bytes[..bytes.len().min(64)], "").filter(|k| k.is_image()).map_or("image/png", |k| k.content_type())
}

/// Reads a local picture an engine will use, checked (PNG/JPEG/WebP, 128–5000 px, ≤ 8 MB).
pub fn read_picture(path: &str) -> ZResult<(Vec<u8>, uploads::FileKind)> {
    let path = Path::new(path);
    let (bytes, kind) = uploads::read_local(path)?;
    uploads::check_engine_picture(path, &bytes, kind)?;
    Ok((bytes, kind))
}

/// A local picture as the image routes' inline form: `{data, contentType}`.
pub fn inline_picture(path: &str) -> ZResult<Value> {
    let (bytes, kind) = read_picture(path)?;
    Ok(json!({ "data": base64_encode(&bytes), "contentType": kind.content_type() }))
}

/// Uploads picture bytes; returns the URL the engines read.
pub fn upload_picture(client: &Client, bytes: &[u8], content_type: &str) -> ZResult<String> {
    let ext = match content_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "png",
    };
    Ok(uploads::upload(client, bytes, content_type, Some(ext))?.file_url)
}

/// Turns a picture argument (an https URL, image:<id>, or a local file) into a URL the engines
/// read, removing its background first when asked.
pub fn resolve_picture(client: &Client, value: &str, remove_background: bool, label: &str, out: Out) -> ZResult<String> {
    let library = library_id(value);
    if !remove_background {
        if is_url(value) {
            return Ok(value.to_string());
        }
        if let Some(id) = library {
            return image_library_url(client, id);
        }
        let (bytes, kind) = read_picture(value)?;
        out.note(&format!("Uploading {label} ({} KB)...", bytes.len() / 1024));
        return upload_picture(client, &bytes, kind.content_type());
    }
    let bytes = if is_url(value) || library.is_some() {
        let url = match library {
            Some(id) => image_library_url(client, id)?,
            None => value.to_string(),
        };
        fetch_bytes(client, &url)?
    } else {
        read_picture(value)?.0
    };
    out.note(&format!("Removing the background from {label}..."));
    let cleaned = client.post("/tools/rembg", Req::body(json!({ "image": base64_encode(&bytes) })).timeout(120))?;
    let png = base64_decode(cleaned["image"].as_str().ok_or_else(|| ZettaError::new("INVALID_RESPONSE", "Background removal sent no picture back."))?)?;
    upload_picture(client, &png, "image/png")
}

/// The first picture of an image result (`{images:[{base64, contentType}]}`), uploaded.
pub fn upload_first_image(client: &Client, result: &Value, what: &str) -> ZResult<String> {
    let image = result["images"].get(0).ok_or_else(|| ZettaError::new("IMAGE_GEN_NO_IMAGE", format!("No picture came back for {what}.")))?;
    let bytes = base64_decode(image["base64"].as_str().unwrap_or(""))?;
    let content_type = image["contentType"].as_str().unwrap_or("image/png").to_string();
    upload_picture(client, &bytes, &content_type)
}

/// `/2d/generate` or `/2d/img-edit`: one picture (paid as part of the 3D job's flow).
pub fn image_request(client: &Client, path: &str, body: Value) -> ZResult<Value> {
    client.post(path, Req::body(body).key(new_key()).timeout(180).once())
}

/// Text to 3D: the picture the prompt becomes first (`{prompt, for3D: true}`), uploaded.
pub fn picture_from_prompt(client: &Client, prompt: &str, out: Out) -> ZResult<String> {
    out.note("Making a picture from the prompt...");
    let result = image_request(client, "/2d/generate", json!({ "prompt": prompt.trim(), "for3D": true }))?;
    upload_first_image(client, &result, "the prompt")
}

/// Where the camera stands for each drawn view.
fn view_angle(view: &str) -> &'static str {
    match view {
        "front" => "directly in front of the object at its own eye level, looking straight at it head-on.",
        "back" => "directly behind the object at its own eye level. The face that pointed at the camera in the reference is now hidden, and what was hidden is now facing us.",
        "left" => "directly beside the object's left flank at its own eye level, looking horizontally at it. A flat side-on profile: the front and the back are both hidden, and the opposite flank is entirely behind the object. In the frame the object's FRONT points to the LEFT edge and its BACK to the RIGHT edge.",
        _ => "directly beside the object's right flank at its own eye level, looking horizontally at it. A flat side-on profile: the front and the back are both hidden, and the opposite flank is entirely behind the object. In the frame the object's FRONT points to the RIGHT edge and its BACK to the LEFT edge — this is the mirror image of the left-hand view, not a repeat of it.",
    }
}

/// The instruction that redraws a reference picture from another view (the SDK's `drawViewPrompt`).
pub fn draw_view_prompt(view: &str) -> String {
    format!(
        "The attached image is a reference photograph of a single object. Re-render that SAME object from a different camera angle. Keep its shape, proportions, colours, materials and surface details identical — this is one object photographed again, not a new design, so do not restyle it and do not add or remove any part of it. Place the camera {}",
        view_angle(view)
    )
}

/// The `/2d/img-edit` body that draws one missing view from the reference.
pub fn draw_view_body(view: &str, reference: Value) -> Value {
    let mut body = json!({ "prompt": draw_view_prompt(view), "for3D": true, "pipelineStep": true });
    merge(&mut body, reference);
    body
}

/// Adds an object's fields to another.
pub fn merge(target: &mut Value, extra: Value) {
    if let (Some(t), Value::Object(e)) = (target.as_object_mut(), extra) {
        t.extend(e);
    }
}

/// The views that "draw the missing views" fills.
pub fn missing_views(views: &[(String, String)]) -> Vec<&'static str> {
    FOUR_VIEWS.iter().copied().filter(|v| !views.iter().any(|(s, _)| s == v)).collect()
}

fn parse_views(values: &[String]) -> ZResult<Vec<(String, String)>> {
    let mut views: Vec<(String, String)> = Vec::new();
    for value in values {
        let (slot, source) = value.split_once('=').map(|(s, v)| (s.trim().to_ascii_lowercase(), v.trim().to_string())).unwrap_or_default();
        if !FOUR_VIEWS.contains(&slot.as_str()) || source.is_empty() {
            return Err(ZettaError::usage(format!("--view \"{value}\" should look like front=./front.png (slots: {}).", FOUR_VIEWS.join(", "))));
        }
        views.retain(|(s, _)| *s != slot);
        views.push((slot, source));
    }
    Ok(views)
}

fn resolve_views(client: &Client, views: &[(String, String)], remove_background: bool, draw_missing: bool, out: Out) -> ZResult<Vec<(String, String)>> {
    let mut resolved = Vec::new();
    for (slot, source) in views {
        resolved.push((slot.clone(), resolve_picture(client, source, remove_background, &format!("the {slot} view"), out)?));
    }
    if !draw_missing {
        return Ok(resolved);
    }
    let reference = views.iter().find(|(s, _)| s == "front").or_else(|| FOUR_VIEWS.iter().find_map(|v| views.iter().find(|(s, _)| s == v))).ok_or_else(|| ZettaError::usage("--draw-missing needs at least one of front, back, left or right."))?;
    let source = &reference.1;
    let reference_body = if let Some(id) = library_id(source) {
        json!({ "sourcePostId": id })
    } else if is_url(source) {
        return Err(ZettaError::usage("--draw-missing needs the reference view as a local file or image:<id>."));
    } else {
        json!({ "image": inline_picture(source)? })
    };
    for view in missing_views(views) {
        out.note(&format!("Drawing the {view} view..."));
        let result = image_request(client, "/2d/img-edit", draw_view_body(view, reference_body.clone()))?;
        resolved.push((view.to_string(), upload_first_image(client, &result, &format!("the {view} view"))?));
    }
    Ok(resolved)
}

// ---------------------------------------------------------------------------- the paid job

/// The compact shape of an asset that commands print and agents read (the zetta CLI's summary).
pub fn asset_summary(generation: &Value, site_url: &str) -> Value {
    let files: Vec<Value> = generation["result"]["files"].as_array().map(|a| a.iter().map(|f| json!({ "key": f["key"], "format": jobs::file_format(f), "bytes": f["bytes"], "label": f["label"] })).collect()).unwrap_or_default();
    let engine = generation["selectedModel"].as_str();
    let mut summary = json!({
        "id": generation["id"],
        "status": generation["status"],
        "kind": generation["selectedFeature"],
        "engine": engine,
        "engineLabel": engine.map(|e| match e {
            "n3" => "Zetta N3",
            "n25" => "Zetta N2.5",
            "n2" => "Zetta N2",
            "np1" => "Zetta Np1",
            "np15" => "Zetta Np1.5",
            "r1" => "Zetta R1",
            other => other,
        }),
        "title": generation["title"],
        "tags": generation["tags"].as_array().cloned().unwrap_or_default(),
        "availability": generation["availability"],
        "prompt": generation["inputPrompt"],
        "error": generation["errorMessage"],
        "files": files,
        "thumbnailUrl": generation["thumbnailURL"],
        "pipelineRunId": generation["pipelineRunId"],
        "createdAt": generation["createdAt"],
        "updatedAt": generation["updatedAt"],
    });
    if generation["availability"] == "public"
        && let Some(id) = generation["id"].as_u64()
    {
        summary["shareUrl"] = json!(format!("{site_url}/view/{id}"));
    }
    summary
}

/// One paid 3D job, as the zetta CLI's `runPaidJob` does it: quote → spend guard → (prepare:
/// uploads and pictures, only once approved) → create → wait → download.
pub struct PaidJob<'a> {
    pub what: String,
    /// The request as built with placeholders (shown by a dry run).
    pub request: Value,
    pub quote: Value,
    pub spend: &'a SpendArgs,
    pub wait: &'a WaitArgs,
    pub formats: &'a [String],
}

pub fn run_paid_job(client: &Client, job: PaidJob, out: Out, prepare: impl FnOnce() -> ZResult<Value>) -> ZResult<u8> {
    let timeout = match &job.wait.timeout {
        Some(t) => jobs::parse_duration(t)?,
        None => Duration::from_secs(24 * 3600),
    };
    let wait = job.wait.wait || job.wait.out.is_some();
    out.note("Checking the price...");
    let quote = client.post("/3d/quote", Req::body(job.quote.clone()))?;
    let credits = quote["credits"].as_u64().unwrap_or(0);
    let quote = json!({ "credits": credits, "lines": quote["lines"].as_array().map(|a| a.iter().map(|l| json!({ "code": l["code"], "label": l["label"], "credits": l["credits"] })).collect::<Vec<_>>()).unwrap_or_default() });
    if spend::authorize(credits, &quote, job.spend, &job.what)? == Decision::DryRun {
        let value = spend::dry_run_value(credits, &quote, json!({ "request": job.request }));
        out.result(&value, || format!("{} would cost {credits} credit{}. Nothing was uploaded or spent.", job.what, if credits == 1 { "" } else { "s" }));
        return Ok(exit::OK);
    }
    let request = prepare()?;
    out.note(&format!("Starting {}...", job.what));
    let key = job.spend.idempotency_key.clone().unwrap_or_else(new_key);
    let created = client.post("/3d/generations", Req::body(request).key(key).timeout(120))?;
    let generation = &created["generation"];
    let id = generation["id"].as_u64().ok_or_else(|| ZettaError::new("INVALID_RESPONSE", "The server didn't say which job it started."))?;
    let charged_credits = created["quote"]["credits"].as_u64().unwrap_or(credits);
    let charged = created["charged"].as_bool().unwrap_or(true);
    if charged && charged_credits > credits {
        out.note(&format!("The job was charged {charged_credits} credits; the quote said {credits}."));
    }
    let site = client.profile.site_url.clone();
    if !wait {
        let value = json!({
            "id": id,
            "status": generation["status"],
            "credits": charged_credits,
            "charged": charged,
            "queuePosition": created["queuePosition"],
            "asset": asset_summary(generation, &site),
            "next": format!("z3d zetta asset wait {id}"),
        });
        out.result(&value, || format!("Started #{id} ({}). Wait for it with `z3d zetta asset wait {id}`.", job.what));
        return Ok(exit::OK);
    }
    let mut last = String::new();
    let detail = jobs::wait(client, id, timeout, |d| {
        let status = format!("{}{}", d["generation"]["status"].as_str().unwrap_or("?"), d["queuePosition"].as_u64().map(|q| format!(" (#{q} in the queue)")).unwrap_or_default());
        if status != last {
            out.note(&format!("#{id}: {status}"));
            last = status;
        }
    })?;
    let generation = &detail["generation"];
    let mut value = json!({
        "id": id,
        "status": generation["status"],
        "credits": charged_credits,
        "charged": charged,
        "queuePosition": detail["queuePosition"],
        "asset": asset_summary(generation, &site),
    });
    if let Some(folder) = &job.wait.out {
        let files = jobs::download(client, generation, folder, job.formats, job.formats.is_empty())?;
        value["files"] = json!(files);
    }
    out.result(&value, || {
        let files: Vec<String> = value["files"].as_array().map(|a| a.iter().filter_map(|f| f["path"].as_str().map(str::to_string)).collect()).unwrap_or_default();
        if files.is_empty() { format!("#{id} is done ({}).", job.what) } else { format!("#{id} is done. Downloaded:\n  {}", files.join("\n  ")) }
    });
    Ok(exit::OK)
}

// ------------------------------------------------------------------------------- the command

pub fn run(client: &Client, a: GenerateArgs, out: Out) -> ZResult<u8> {
    let named = engine_id(a.engine.as_deref())?;
    let views = parse_views(&a.view)?;
    let has_views = !views.is_empty();
    if a.prompt.is_none() && a.image.is_none() && !has_views {
        return Err(ZettaError::usage("Give --prompt, --image or --view."));
    }
    if a.image.is_some() && has_views {
        return Err(ZettaError::usage("Use --image or --view, not both (put the main picture in front=)."));
    }
    if a.draw_missing && !has_views {
        return Err(ZettaError::usage("--draw-missing goes with --view."));
    }
    let limits = plan_limits(client);
    // Unnamed: N3 on a paid plan, N2 (the free accounts' engine) on a free one.
    let engine = named.unwrap_or_else(|| default_engine_for(limits.as_ref()).to_string());
    // Text to 3D as the Studio does it: a picture from the prompt, then a model from the picture
    // (except on N3 and N2, which build from the prompt itself).
    let text_first = a.prompt.is_some() && a.image.is_none() && !has_views && needs_image_for_prompt(&engine);
    let options = |image_url: Option<String>, views: Vec<(String, String)>| GenInput {
        engine: engine.clone(),
        prompt: a.prompt.clone(),
        negative_prompt: a.negative_prompt.clone(),
        upscale: a.upscale,
        image_url,
        image_from_prompt: text_first,
        views,
        quality: a.quality.clone(),
        output: a.no_texture.then(|| "geometry".to_string()),
        pbr: if a.no_pbr { Some(false) } else if a.pbr { Some(true) } else { None },
        face_count: a.faces,
        quad: a.quads,
        texture_quality: a.texture_quality.clone(),
        parts: a.parts,
        texture_alignment: a.texture_alignment.as_deref().map(|t| if t == "image" { "original_image".to_string() } else { "geometry".to_string() }),
        auto_size: a.auto_size,
        delight: a.delight,
        autofix_image: a.autofix,
        compress_geometry: a.compress,
        export_uv: a.no_uv.then_some(false),
        texture_fast: a.fast_texture,
        model_seed: a.seed,
        texture_seed: a.texture_seed,
        title: a.title.clone(),
        tags: a.tag.clone(),
        availability: a.visibility.clone(),
        // Zetta N2 takes a polygon count on every plan, free accounts included.
        allows_custom_face_count: if engine == FREE_ENGINE { None } else { limits.as_ref().and_then(|l| l["allowsCustomFaceCount"].as_bool()) },
    };

    // 1. Validate and price with placeholders, before uploading or generating anything.
    let mut slots: Vec<String> = views.iter().map(|(s, _)| s.clone()).collect();
    if a.draw_missing {
        slots.extend(missing_views(&views).into_iter().map(str::to_string));
    }
    let placeholder_views: Vec<(String, String)> = slots.iter().map(|s| (s.clone(), PLACEHOLDER.to_string())).collect();
    let draft = build_generate(&options((a.image.is_some() || text_first).then(|| PLACEHOLDER.to_string()), placeholder_views)).map_err(|p| fail_on_problems(&p, "These options don't work together"))?;
    if let Some(l) = &limits {
        let problems = check_entitlements(&draft.request, l);
        if !problems.is_empty() {
            return Err(fail_on_problems(&problems, "Your plan doesn't allow this"));
        }
    }
    for w in &draft.warnings {
        out.note(&format!("Note: {w}"));
    }
    let what = format!("{} {} to 3D", engine_label(&engine), if has_views { "multi-view" } else if a.image.is_some() { "image" } else { "text" });
    let job = PaidJob { what, request: draft.request.clone(), quote: draft.quote.clone(), spend: &a.spend, wait: &a.wait, formats: &a.format };
    // 2. Only once the spend is approved: make or upload the pictures and build the real request.
    run_paid_job(client, job, out, || {
        let mut image_url = None;
        let mut resolved_views = Vec::new();
        if text_first {
            image_url = Some(picture_from_prompt(client, a.prompt.as_deref().unwrap_or(""), out)?);
        }
        if let Some(image) = &a.image {
            image_url = Some(resolve_picture(client, image, a.remove_bg, "the picture", out)?);
        }
        if has_views {
            resolved_views = resolve_views(client, &views, a.remove_bg, a.draw_missing, out)?;
        }
        build_generate(&options(image_url, resolved_views)).map(|b| b.request).map_err(|p| fail_on_problems(&p, "These options don't work together"))
    })
}

#[cfg(test)]
mod tests {
    use super::super::testserver::{Route, TestServer};
    use super::*;

    const IMG: &str = "https://cdn.example.com/chair.png";

    fn input(engine: &str) -> GenInput {
        GenInput { engine: engine.into(), ..GenInput::default() }
    }

    fn codes(i: &GenInput) -> Vec<String> {
        build_generate(i).err().unwrap_or_default().into_iter().map(|p| p.code).collect()
    }

    #[test]
    fn a_picture_request_matches_the_sdk_builder() {
        // The SDK test: req({ imageUrl: IMG, pbr: false }).
        let built = build_generate(&GenInput { image_url: Some(IMG.into()), pbr: Some(false), ..input("n25") }).unwrap();
        assert_eq!(
            built.request,
            json!({ "spec": { "generation": { "base": "textured", "modifiers": [] } }, "imageUrl": IMG, "faceCount": 1_000_000, "polygonType": "triangle", "textureAlignment": "geometry", "model": "n25", "origin": "z3d" })
        );
        let built = build_generate(&GenInput { image_url: Some(IMG.into()), ..input("n25") }).unwrap();
        assert_eq!(built.quote, json!({ "generation": { "base": "textured", "modifiers": ["pbr"] }, "model": "n25" }));
    }

    #[test]
    fn text_multi_view_and_the_smart_engines() {
        let t = build_generate(&GenInput { prompt: Some("a brass dragon".into()), image_url: Some(IMG.into()), image_from_prompt: true, ..input("np15") }).unwrap();
        assert_eq!((t.request["imageFromPrompt"].clone(), t.request["prompt"].clone()), (json!(true), json!("a brass dragon")));
        assert_eq!(t.request["faceCount"], 50_000);
        let q = build_generate(&GenInput { image_url: Some(IMG.into()), quad: true, ..input("np15") }).unwrap();
        assert_eq!((q.request["faceCount"].clone(), q.request["polygonType"].clone()), (json!(25_000), json!("quadrilateral")));
        let np1 = build_generate(&GenInput { image_url: Some(IMG.into()), ..input("np1") }).unwrap();
        assert_eq!(np1.request["faceCount"], 20_000);
        assert!(np1.request.get("polygonType").is_none());
        let mv = build_generate(&GenInput { views: vec![("front".into(), IMG.into()), ("back".into(), IMG.into()), ("left".into(), IMG.into())], ..input("n25") }).unwrap();
        assert_eq!(mv.request["multiViewImages"], json!([{ "viewType": "left", "imageUrl": IMG }, { "viewType": "back", "imageUrl": IMG }, { "viewType": "front", "imageUrl": IMG }]));
        assert_eq!(mv.quote["generation"]["modifiers"], json!(["multi_view", "pbr"]));
        assert_eq!(codes(&GenInput { views: vec![("back".into(), IMG.into())], ..input("n25") }), ["FRONT_VIEW_REQUIRED", "TOO_FEW_VIEWS"]);
    }

    #[test]
    fn the_builders_rules_hold() {
        let parts = build_generate(&GenInput { image_url: Some(IMG.into()), parts: true, ..input("n25") }).unwrap();
        assert_eq!(parts.request["spec"]["generation"], json!({ "base": "geometry_only", "modifiers": ["generate_parts"] }));
        assert_eq!(parts.request["polygonType"], "triangle");
        let ultra = build_generate(&GenInput { image_url: Some(IMG.into()), parts: true, quality: Some("ultra".into()), ..input("n25") }).unwrap();
        assert_eq!(ultra.quote["generation"]["modifiers"], json!(["detailed_geometry", "generate_parts"]));
        assert!(codes(&GenInput { image_url: Some(IMG.into()), parts: true, quad: true, ..input("n25") }).contains(&"PARTS_NEED_TRIANGLES".into()));
        assert!(codes(&GenInput { image_url: Some(IMG.into()), parts: true, ..input("np1") }).contains(&"PARTS_NOT_SUPPORTED".into()));
        assert_eq!(codes(&GenInput { face_count: Some(10), ..input("n25") }), ["FACE_COUNT_OUT_OF_RANGE", "NO_INPUT"]);
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), quality: Some("lowpoly".into()), ..input("np1") }), ["QUALITY_NOT_SUPPORTED"]);
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), texture_quality: Some("8k".into()), ..input("n25") }), ["TEXTURE_QUALITY_NOT_SUPPORTED"]);
        let custom = build_generate(&GenInput { image_url: Some(IMG.into()), face_count: Some(50_000), pbr: Some(false), ..input("n25") }).unwrap();
        assert_eq!(custom.request["spec"]["generation"], json!({ "base": "textured", "modifiers": ["custom_face_count"] }));
        let bare = build_generate(&GenInput { image_url: Some(IMG.into()), quality: Some("lowpoly".into()), output: Some("geometry".into()), ..input("n25") }).unwrap();
        assert_eq!((bare.request["generationType"].clone(), bare.request["faceCount"].clone()), (json!("Geometry"), json!(20_000)));
        assert!(engine_id(Some("n1")).unwrap_err().message.contains("retired"));
        assert_eq!(engine_id(Some("n2.5")).unwrap().as_deref(), Some("n25"));
        assert_eq!(engine_id(None).unwrap(), None);
        let ent = json!({ "allowsPrivateGenerations": false });
        assert_eq!(check_entitlements(&parts.request, &ent)[0].code, "PLAN_REQUIRED");
    }

    #[test]
    fn n3_builds_from_words_with_its_own_options() {
        // Text goes straight to the engine, with a negative prompt; no polygon type (triangles only).
        let t = build_generate(&GenInput { prompt: Some("a carved chest".into()), negative_prompt: Some(" text, logos ".into()), ..input("n3") }).unwrap();
        assert_eq!(
            t.request,
            json!({ "spec": { "generation": { "base": "textured", "modifiers": ["pbr"] } }, "prompt": "a carved chest", "negativePrompt": "text, logos", "faceCount": 1_000_000, "textureAlignment": "geometry", "model": "n3", "origin": "z3d" })
        );
        assert!(t.warnings.is_empty(), "no picture is drawn first on n3: {:?}", t.warnings);
        assert!(!needs_image_for_prompt("n3") && !needs_image_for_prompt("n2") && needs_image_for_prompt("n25"));
        // Ultra opens at 2,000,000 and reaches 5,000,000; 8K textures and upscaling a picture.
        let ultra = build_generate(&GenInput { image_url: Some(IMG.into()), quality: Some("ultra".into()), texture_quality: Some("8k".into()), upscale: true, ..input("n3") }).unwrap();
        assert_eq!((ultra.request["faceCount"].clone(), ultra.request["upscale"].clone()), (json!(2_000_000), json!(true)));
        assert_eq!(ultra.quote["generation"]["modifiers"], json!(["pbr", "detailed_geometry", "extreme_texture"]));
        assert!(build_generate(&GenInput { image_url: Some(IMG.into()), quality: Some("ultra".into()), face_count: Some(5_000_000), ..input("n3") }).is_ok());
        // What N3 refuses, before anything is charged.
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), quality: Some("lowpoly".into()), ..input("n3") }), ["LOWPOLY_NOT_SUPPORTED"]);
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), quad: true, ..input("n3") }), ["QUADS_NOT_SUPPORTED"]);
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), face_count: Some(10_000), ..input("n3") }), ["FACE_COUNT_OUT_OF_RANGE"]);
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), negative_prompt: Some("x".into()), ..input("n3") }), ["NEGATIVE_PROMPT_NEEDS_PROMPT"]);
        assert_eq!(codes(&GenInput { prompt: Some("a chest".into()), upscale: true, ..input("n3") }), ["UPSCALE_NEEDS_PICTURE"]);
        assert_eq!(codes(&GenInput { prompt: Some("a chest".into()), negative_prompt: Some("x".repeat(256)), ..input("n3") }), ["NEGATIVE_PROMPT_TOO_LONG"]);
        assert_eq!(codes(&GenInput { prompt: Some("a chest".into()), negative_prompt: Some("x".into()), ..input("n25") }), ["NEGATIVE_PROMPT_NOT_SUPPORTED"]);
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), upscale: true, ..input("np15") }), ["UPSCALE_NOT_SUPPORTED"]);
        let parts = build_generate(&GenInput { image_url: Some(IMG.into()), parts: true, ..input("n3") }).unwrap();
        assert_eq!(parts.request["spec"]["generation"], json!({ "base": "geometry_only", "modifiers": ["generate_parts"] }));
    }

    #[test]
    fn n2_is_plain_and_open_to_free_accounts() {
        let free = json!({ "allowsPrivateGenerations": false, "allowsCustomFaceCount": false, "maxMultiViewImages": 0, "maxFaceCount": 500_000, "allowsLowPoly": false, "allowsZettaN25": false, "allowsZettaNp1": false });
        let plain = build_generate(&GenInput { prompt: Some("a ceramic teapot".into()), ..input("n2") }).unwrap();
        // No tuning options on N2: not even the Studio's texture alignment travels.
        assert_eq!(plain.request, json!({ "spec": { "generation": { "base": "textured", "modifiers": ["pbr"] } }, "prompt": "a ceramic teapot", "faceCount": 1_000_000, "model": "n2", "origin": "z3d" }));
        assert!(check_entitlements(&plain.request, &free).is_empty(), "a plain N2 model is free-account work");
        // Ultra, a polygon count of its own and four views are open on N2 for every plan.
        let views = vec![("front".into(), IMG.into()), ("back".into(), IMG.into()), ("left".into(), IMG.into()), ("right".into(), IMG.into())];
        let rich = build_generate(&GenInput { views, quality: Some("ultra".into()), face_count: Some(1_800_000), ..input("n2") }).unwrap();
        assert!(check_entitlements(&rich.request, &free).is_empty(), "{:?}", check_entitlements(&rich.request, &free));
        // Every other engine needs a plan, with a message saying what a free account can use.
        let n3 = build_generate(&GenInput { image_url: Some(IMG.into()), ..input("n3") }).unwrap();
        let refused = check_entitlements(&n3.request, &free);
        assert_eq!(refused[0].code, "PLAN_REQUIRED");
        assert!(refused[0].message.contains("Zetta N3 needs a paid plan") && refused[0].message.contains("engine n2"), "{}", refused[0].message);
        assert_eq!(fail_on_problems(&refused, "x").message, refused[0].message);
        // N2 refuses what it doesn't have.
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), model_seed: Some(4), delight: true, ..input("n2") }), ["TUNING_NOT_SUPPORTED"]);
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), texture_quality: Some("detailed".into()), ..input("n2") }), ["TEXTURE_QUALITY_NOT_SUPPORTED"]);
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), parts: true, ..input("n2") }), ["PARTS_NOT_SUPPORTED"]);
        assert_eq!(codes(&GenInput { image_url: Some(IMG.into()), face_count: Some(1_600_000), ..input("n2") }), ["FACE_COUNT_OUT_OF_RANGE"]);
        // The default engine follows the plan.
        assert_eq!((default_engine_for(Some(&free)), default_engine_for(Some(&json!({ "allowsPrivateGenerations": true }))), default_engine_for(None)), ("n2", "n3", "n3"));
    }

    #[test]
    fn base64_round_trips() {
        for data in [&b""[..], b"a", b"ab", b"abc", b"\x89PNG\r\n\x1a\n\0\xff"] {
            assert_eq!(base64_decode(&base64_encode(data)).unwrap(), data);
        }
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
    }

    fn args(extra: &[&str]) -> GenerateArgs {
        use clap::Parser;
        #[derive(clap::Parser)]
        struct T {
            #[command(flatten)]
            a: GenerateArgs,
        }
        let mut argv = vec!["t"];
        argv.extend_from_slice(extra);
        T::parse_from(argv).a
    }

    fn quote_routes() -> Vec<Route> {
        vec![Route::json("GET", "/api/3d/entitlements", json!({ "entitlements": { "allowsPrivateGenerations": true, "allowsCustomFaceCount": true, "maxMultiViewImages": 4, "maxFaceCount": 2_000_000 } })), Route::json("POST", "/api/3d/quote", json!({ "credits": 42, "lines": [{ "code": "textured", "label": "Textured", "credits": 42 }] }))]
    }

    #[test]
    fn a_dry_run_spends_nothing_and_no_flag_refuses() {
        let server = TestServer::start(quote_routes());
        let client = server.client();
        let out = Out { json: true };
        assert_eq!(run(&client, args(&["-i", IMG, "--dry-run"]), out).unwrap(), exit::OK);
        assert!(server.last("POST", "/api/3d/generations").is_none());
        // A paid plan that names no engine gets Zetta N3.
        assert_eq!(server.last("POST", "/api/3d/quote").unwrap().json(), json!({ "generation": { "base": "textured", "modifiers": ["pbr"] }, "model": "n3" }));
        let refused = run(&client, args(&["-i", IMG]), out).unwrap_err();
        assert_eq!(refused.code, "SPEND_NOT_CONFIRMED");
        assert!(server.last("POST", "/api/3d/generations").is_none());
        let limit = run(&client, args(&["-i", IMG, "--max-credits", "10"]), out).unwrap_err();
        assert_eq!(limit.code, "SPEND_LIMIT");
        let conflict = run(&client, args(&["-i", IMG, "--engine", "n2.5", "--parts", "--quads", "--yes"]), out).unwrap_err();
        assert_eq!((conflict.code.as_str(), conflict.exit_code()), ("BUILD_PROBLEMS", exit::USAGE));
    }

    #[test]
    fn a_local_picture_is_uploaded_then_generated_waited_for_and_downloaded() {
        let dir = std::env::temp_dir().join(format!("z3d-gen-{}", new_key()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&512u32.to_be_bytes());
        png.extend_from_slice(&512u32.to_be_bytes());
        png.extend_from_slice(&[0u8; 64]);
        let picture = dir.join("chair.png");
        std::fs::write(&picture, &png).unwrap();
        // Storage: the upload relay and the result file.
        let storage = TestServer::start(vec![Route::json("PUT", "/relay/put", json!({})), Route::bytes("GET", "/files/model.glb", "glTF-model-bytes")]);
        let sb = storage.base.clone();
        let mut routes = quote_routes();
        routes.extend([
            Route::json("POST", "/api/3d/uploads", json!({ "uploadUrl": format!("{sb}/relay/put"), "method": "PUT", "headers": { "Content-Type": "image/png" }, "key": "u/1/chair.png", "fileUrl": "https://files.example/u/1/chair.png" })),
            Route::json("POST", "/api/3d/generations", json!({ "generation": { "id": 77, "status": "queued" }, "quote": { "credits": 42 }, "charged": true })),
            Route::json("GET", "/api/3d/generations/77", json!({ "generation": { "id": 77, "status": "success", "title": "Chair", "availability": "private", "result": { "files": [{ "key": "u/1/model.glb", "type": "glb" }] } }, "queuePosition": null })),
            Route::json("GET", "/api/3d/generations/77/download", json!({ "url": format!("{sb}/files/model.glb") })),
        ]);
        let api = TestServer::start(routes);
        let out_dir = dir.join("models");
        let a = args(&["-i", picture.to_str().unwrap(), "--yes", "--idempotency-key", "retry-1", "--out", out_dir.to_str().unwrap()]);
        assert_eq!(run(&api.client(), a, Out { json: true }).unwrap_or_else(|e| panic!("{e}")), exit::OK);
        let put = storage.last("PUT", "/relay/put").expect("the picture went up through the ticket");
        assert_eq!(put.body, png);
        assert!(put.header("authorization").is_none(), "no sign-in goes to the relay");
        let created = api.last("POST", "/api/3d/generations").unwrap();
        assert_eq!(created.header("idempotency-key"), Some("retry-1"));
        assert_eq!(created.json()["imageUrl"], "https://files.example/u/1/chair.png");
        assert_eq!(created.json()["origin"], "z3d");
        let sent: Vec<String> = api.requests().iter().map(|r| format!("{} {}", r.method, r.path())).collect();
        let upload_at = sent.iter().position(|s| s == "POST /api/3d/uploads").unwrap();
        let create_at = sent.iter().position(|s| s == "POST /api/3d/generations").unwrap();
        assert!(upload_at < create_at, "{sent:?}");
        assert_eq!(std::fs::read(out_dir.join("77-chair-model.glb")).unwrap(), b"glTF-model-bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_first_makes_a_picture_only_after_approval() {
        let storage = TestServer::start(vec![Route::json("PUT", "/put", json!({}))]);
        let api = TestServer::start(vec![
            Route::json("GET", "/api/3d/entitlements", json!({ "entitlements": { "allowsPrivateGenerations": true } })),
            Route::json("POST", "/api/3d/quote", json!({ "credits": 30, "lines": [] })),
            Route::json("POST", "/api/2d/generate", json!({ "postId": 5, "images": [{ "base64": base64_encode(b"\x89PNG\r\n\x1a\nimage"), "contentType": "image/png", "bytes": 13 }] })),
            Route::json("POST", "/api/3d/uploads", json!({ "uploadUrl": format!("{}/put", storage.base), "method": "PUT", "headers": {}, "key": "k", "fileUrl": "https://files.example/k.png" })),
            Route::json("POST", "/api/3d/generations", json!({ "generation": { "id": 9, "status": "queued" }, "quote": { "credits": 30 }, "charged": true })),
        ]);
        let out = Out { json: true };
        run(&api.client(), args(&["-p", "a wooden chest", "--engine", "n2.5", "--dry-run"]), out).unwrap();
        assert!(api.last("POST", "/api/2d/generate").is_none(), "a dry run makes no picture");
        run(&api.client(), args(&["-p", "a wooden chest", "--engine", "n2.5", "--quality", "lowpoly", "--yes"]), out).unwrap();
        assert_eq!(api.last("POST", "/api/2d/generate").unwrap().json(), json!({ "prompt": "a wooden chest", "for3D": true }));
        let created = api.last("POST", "/api/3d/generations").unwrap().json();
        assert_eq!((created["prompt"].clone(), created["imageFromPrompt"].clone(), created["imageUrl"].clone()), (json!("a wooden chest"), json!(true), json!("https://files.example/k.png")));
        assert_eq!(created["spec"]["generation"]["base"], "lowpoly");
        assert!(storage.last("PUT", "/put").is_some());
    }

    #[test]
    fn a_free_account_generates_on_n2_from_the_words() {
        let api = TestServer::start(vec![
            Route::json("GET", "/api/3d/entitlements", json!({ "entitlements": { "allowsPrivateGenerations": false, "allowsCustomFaceCount": false, "maxMultiViewImages": 0, "maxFaceCount": 500_000 } })),
            Route::json("POST", "/api/3d/quote", json!({ "credits": 20, "lines": [] })),
            Route::json("POST", "/api/3d/generations", json!({ "generation": { "id": 12, "status": "queued" }, "quote": { "credits": 20 }, "charged": true })),
        ]);
        let out = Out { json: true };
        run(&api.client(), args(&["-p", "a ceramic teapot", "--yes"]), out).unwrap();
        assert!(api.last("POST", "/api/2d/generate").is_none(), "no picture is drawn: N2 builds from the words");
        let created = api.last("POST", "/api/3d/generations").unwrap().json();
        assert_eq!((created["model"].clone(), created["prompt"].clone()), (json!("n2"), json!("a ceramic teapot")));
        let refused = run(&api.client(), args(&["-p", "a teapot", "--engine", "n3", "--yes"]), out).unwrap_err();
        assert_eq!((refused.code.as_str(), refused.exit_code()), ("PLAN_REQUIRED", exit::ACCESS));
        assert!(refused.hint.as_deref().unwrap_or("").contains("--engine n2"));
    }
}
