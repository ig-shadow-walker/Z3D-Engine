//! `z3d zetta refine retopo|segment|uv|texture|rig|convert`: one finishing step on an existing
//! model — the zetta CLI's `refine` commands, ported. Each is a `POST /3d/generations` whose
//! `spec.postProcess` holds one operation code, built and checked locally first (the zetta SDK's
//! refine builder), priced, approved, and only then uploaded and submitted.
//!
//! The model is an asset id from the library, a local .glb file (uploaded once the spend is
//! approved), or a URL to a .glb/.obj/.fbx.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::client::Client;
use super::generate::{self, PaidJob, Problem, WaitArgs, apply_metadata, build_metadata, check_url, fail_on_problems, format_count, problem};
use super::spend::SpendArgs;
use super::{Out, ZResult, ZettaError, jobs, uploads};

/// What every refine tool takes.
#[derive(clap::Args, Clone, Debug)]
pub struct Common {
    /// The model: an asset id, a local .glb file, or a URL to a .glb/.obj/.fbx.
    pub source: String,
    /// Title of the new asset.
    #[arg(long)]
    pub title: Option<String>,
    /// Tags for the new asset (repeat).
    #[arg(long)]
    pub tag: Vec<String>,
    /// public or private.
    #[arg(long, value_parser = ["public", "private"])]
    pub visibility: Option<String>,
    /// When downloading: only these formats (repeat).
    #[arg(long)]
    pub format: Vec<String>,
    #[command(flatten)]
    pub spend: SpendArgs,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Subcommand, Clone, Debug)]
pub enum RefineCommand {
    /// Rebuild a model's topology to a clean, lower polygon count, on Zetta R1: an exact --faces
    /// budget of 500–20,000 triangles, or 500–10,000 with --quads (default 8,000).
    Retopo {
        #[command(flatten)]
        common: Common,
        /// Target faces: 500–20,000 triangles or 500–10,000 quads. Default 8,000.
        #[arg(long, value_name = "N")]
        faces: Option<u64>,
        /// Quad topology.
        #[arg(long)]
        quads: bool,
        /// Don't carry the textures onto the new mesh (bare geometry).
        #[arg(long)]
        no_bake: bool,
        /// Unwrap fresh UVs in the same job, at no extra cost (replaces the UV layout).
        #[arg(long)]
        unwrap_uvs: bool,
        /// Only these named parts of a segmented model (repeat).
        #[arg(long)]
        part: Vec<String>,
    },
    /// Split a model into separate parts. --smart uses the smarter segmentation (optionally guided
    /// by --prompt).
    Segment {
        #[command(flatten)]
        common: Common,
        /// Smart segmentation (better parts, costs more; GLB sources).
        #[arg(long)]
        smart: bool,
        /// How finely to split: simple, balanced (default) or detailed.
        #[arg(long, value_parser = ["simple", "balanced", "detailed"])]
        granularity: Option<String>,
        /// Don't split disconnected pieces apart (they're split by default).
        #[arg(long)]
        no_split_by_connectivity: bool,
        /// With --smart: which parts you want, e.g. "seat, legs, backrest".
        #[arg(long)]
        prompt: Option<String>,
    },
    /// Unwrap clean UVs (Smart UV). At most 80,000 triangles.
    Uv {
        #[command(flatten)]
        common: Common,
        /// Re-bake the existing texture onto the new UVs (off by default: bare UVs).
        #[arg(long)]
        bake: bool,
        /// Which way the model faces in the export: as-is (default), +x, -x, +y, -y.
        #[arg(long, value_parser = ["as-is", "+x", "-x", "+y", "-y"], allow_hyphen_values = true)]
        orientation: Option<String>,
        /// Compress geometry.
        #[arg(long)]
        compress: bool,
    },
    /// Repaint a model's texture from a reference picture, several views, or a description (a
    /// description becomes a reference picture first).
    Texture {
        #[command(flatten)]
        common: Common,
        /// Reference picture: a file, URL or image:<id>.
        #[arg(long)]
        reference: Option<String>,
        /// Reference views as side=picture instead of --reference: front (required), back, left, right.
        #[arg(long, value_name = "SIDE=PICTURE")]
        view: Vec<String>,
        /// Describe the look, e.g. "weathered bronze with green patina".
        #[arg(long)]
        prompt: Option<String>,
        /// Texture resolution: standard (2K), hd (4K) or 8k; each has its own price.
        #[arg(long, value_parser = ["standard", "hd", "8k"])]
        tier: Option<String>,
        /// Follow the picture (image, the default) or the mesh (geometry).
        #[arg(long, value_parser = ["image", "geometry"])]
        alignment: Option<String>,
        /// No PBR materials (on by default; free on a retexture).
        #[arg(long)]
        no_pbr: bool,
        /// Don't bake material effects into the base texture (baked by default).
        #[arg(long)]
        no_bake: bool,
        /// Faster setting of the standard tier.
        #[arg(long)]
        fast: bool,
        /// Keep the lighting baked into the reference (removed by default).
        #[arg(long)]
        no_delight: bool,
        /// Remove the reference pictures' backgrounds first.
        #[arg(long)]
        remove_bg: bool,
        /// Only these named parts (repeat).
        #[arg(long)]
        part: Vec<String>,
        /// Texture seed.
        #[arg(long)]
        seed: Option<i64>,
    },
    /// Add a skeleton so the model can be animated. Unsure which --rig-type? `z3d zetta asset
    /// rig-check <id>` first.
    Rig {
        #[command(flatten)]
        common: Common,
        /// Body plan: biped (default), quadruped, hexapod, octopod, avian, serpentine, aquatic, others.
        #[arg(long, value_parser = ["biped", "quadruped", "hexapod", "octopod", "avian", "serpentine", "aquatic", "others"])]
        rig_type: Option<String>,
        /// Skeleton naming for a biped: standard (default), mixamo, unity, unreal, vrm, actorcore.
        #[arg(long, value_parser = ["standard", "mixamo", "unity", "unreal", "vrm", "actorcore"])]
        rig_spec: Option<String>,
        /// File format of the rigged model: glb (default) or fbx.
        #[arg(long, value_parser = ["glb", "fbx"])]
        rig_format: Option<String>,
    },
    /// Convert to FBX, USDZ, OBJ, STL, 3MF or glTF on the server, with optional clean-up (geometry
    /// or texture options switch to the advanced, pricier tier).
    Convert {
        #[command(flatten)]
        common: Common,
        /// Target format: GLTF, FBX, USDZ, OBJ, STL or 3MF (any case).
        #[arg(long)]
        to: String,
        /// Quad topology (FBX only).
        #[arg(long)]
        quad: bool,
        /// Force symmetry (with --quad).
        #[arg(long)]
        symmetry: bool,
        /// Face limit: 1,000–1,000,000, or up to 150,000 with --quad.
        #[arg(long, value_name = "N")]
        faces: Option<u64>,
        /// Flatten the base (for printing or placing).
        #[arg(long)]
        flatten_bottom: bool,
        /// How much of the base to flatten (0–1, with --flatten-bottom).
        #[arg(long)]
        flatten_threshold: Option<f64>,
        /// Texture size in pixels (128–4096).
        #[arg(long)]
        texture_size: Option<u64>,
        /// Texture image format: JPEG, PNG, WEBP, BMP, DPX, HDR, OPEN_EXR, TARGA, TIFF (any case; jpg, exr, tga too).
        #[arg(long)]
        texture_format: Option<String>,
        /// Pack UVs.
        #[arg(long)]
        pack_uv: bool,
        /// Export vertex colours (OBJ or GLTF).
        #[arg(long)]
        vertex_colors: bool,
        /// Put the pivot at the bottom centre.
        #[arg(long)]
        pivot_bottom: bool,
        /// Scale factor (0.001–1000).
        #[arg(long)]
        scale: Option<f64>,
        /// Keep animation.
        #[arg(long, overrides_with = "no_animation")]
        with_animation: bool,
        /// Drop skeleton and animation data.
        #[arg(long)]
        no_animation: bool,
        /// Animate in place.
        #[arg(long)]
        in_place: bool,
        /// Forward axis: +x, -x, -y, +y.
        #[arg(long, value_parser = ["+x", "-x", "-y", "+y"], allow_hyphen_values = true)]
        orientation: Option<String>,
        /// FBX preset for a target app: blender, 3dsmax, mixamo.
        #[arg(long, value_parser = ["blender", "3dsmax", "mixamo"])]
        fbx_preset: Option<String>,
    },
}

// ------------------------------------------------------------------------------------ source

/// A model the tool works on: as checked and priced, and as finally sent.
struct Source {
    post_id: Option<u64>,
    file_url: Option<String>,
    formats: Vec<String>,
    /// A local .glb to upload once the spend is approved.
    local: Option<String>,
}

fn format_of(file: &Value) -> Option<&'static str> {
    match jobs::file_format(file).as_str() {
        "glb" => Some("GLB"),
        "fbx" => Some("FBX"),
        "obj" | "zip" => Some("OBJ"),
        _ => None,
    }
}

fn resolve_source(client: &Client, source: &str) -> ZResult<Source> {
    if !source.is_empty() && source.bytes().all(|b| b.is_ascii_digit()) {
        let id: u64 = source.parse().map_err(|_| ZettaError::usage(format!("{source} isn't an asset id.")))?;
        let detail = jobs::get(client, id)?;
        let generation = &detail["generation"];
        if generation["status"] != "success" {
            let mut e = ZettaError::new("GEN3D_NOT_READY", format!("#{id} is {}; it must finish first.", generation["status"].as_str().unwrap_or("?"))).details(json!({ "id": id }));
            e.status = 409;
            return Err(e.hint(format!("Wait for it: `z3d zetta asset wait {id}`.")));
        }
        let mut formats: Vec<String> = Vec::new();
        for f in generation["result"]["files"].as_array().cloned().unwrap_or_default() {
            if let Some(fmt) = format_of(&f)
                && !formats.iter().any(|x| x == fmt)
            {
                formats.push(fmt.to_string());
            }
        }
        return Ok(Source { post_id: Some(id), file_url: None, formats, local: None });
    }
    if generate::is_url(source) {
        return Ok(Source { post_id: None, file_url: Some(source.to_string()), formats: Vec::new(), local: None });
    }
    if !source.to_ascii_lowercase().ends_with(".glb") {
        return Err(ZettaError::usage("Local models must be .glb files. For OBJ or FBX, pass a URL, or import a GLB with `z3d zetta asset import`."));
    }
    if !Path::new(source).is_file() {
        return Err(ZettaError::new("FILE_NOT_FOUND", format!("No such file: {source}")));
    }
    let name = Path::new(source).file_name().and_then(|n| n.to_str()).unwrap_or("model.glb");
    Ok(Source { post_id: None, file_url: Some(format!("https://placeholder.invalid/{}", super::client::encode(name))), formats: vec!["GLB".into()], local: Some(source.to_string()) })
}

// ----------------------------------------------------------------------------- the builder

/// The tool and its settings, in the SDK builder's terms.
#[derive(Clone, Debug)]
pub enum Tool {
    Retopo { faces: Option<u64>, quad: bool, bake: Option<bool>, unwrap_uvs: bool, part_names: Vec<String> },
    Segment { smart: bool, granularity: Option<String>, split_by_connectivity: Option<bool>, prompt: Option<String> },
    Uv { bake: bool, orientation: Option<String>, compress: bool },
    Texture { tier: Option<String>, image_url: Option<String>, views: Vec<(String, String)>, alignment: Option<String>, pbr: Option<bool>, bake: Option<bool>, fast: bool, delight: Option<bool>, part_names: Vec<String>, seed: Option<i64> },
    Rig { rig_type: Option<String>, rig_spec: Option<String>, rig_format: Option<String> },
    Convert(ConvertOptions),
}

#[derive(Clone, Debug, Default)]
pub struct ConvertOptions {
    pub output_format: Option<String>,
    pub quad: bool,
    pub force_symmetry: Option<bool>,
    pub face_limit: Option<u64>,
    pub flatten_bottom: Option<bool>,
    pub flatten_bottom_threshold: Option<f64>,
    pub texture_size: Option<u64>,
    pub texture_format: Option<String>,
    pub pack_uv: Option<bool>,
    pub export_vertex_colors: Option<bool>,
    pub pivot_to_center_bottom: Option<bool>,
    pub scale_factor: Option<f64>,
    pub with_animation: Option<bool>,
    pub animate_in_place: Option<bool>,
    pub export_orientation: Option<String>,
    pub fbx_preset: Option<String>,
}

impl Tool {
    /// The tool's name as people see it.
    pub fn label(&self) -> &'static str {
        match self {
            Tool::Retopo { .. } => "Retopology",
            Tool::Segment { smart: true, .. } => "Smart Segmentation",
            Tool::Segment { .. } => "AI Segmentation",
            Tool::Uv { .. } => "Smart UV",
            Tool::Texture { .. } => "AI Texturing",
            Tool::Rig { .. } => "Auto Rigging",
            Tool::Convert(_) => "Format conversion",
        }
    }

    /// The source formats it reads.
    fn accepts(&self) -> &'static [&'static str] {
        match self {
            Tool::Segment { smart: true, .. } => &["GLB"],
            _ => &["GLB", "OBJ", "FBX"],
        }
    }
}

/// The convert tier: the advanced one as soon as a geometry or texture setting leaves its default.
pub fn convert_tier(o: &ConvertOptions) -> &'static str {
    let advanced = o.quad
        || o.face_limit.is_some()
        || o.flatten_bottom == Some(true)
        || o.texture_size.is_some_and(|s| s != 4096)
        || o.texture_format.as_deref().is_some_and(|f| f != "JPEG")
        || o.pivot_to_center_bottom == Some(true)
        || o.scale_factor.is_some_and(|s| s != 1.0);
    if advanced { "convert_format_advanced" } else { "convert_format" }
}

/// The format a URL's extension names.
pub fn mesh_format_from_url(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next().unwrap_or("");
    match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "glb" => Some("GLB"),
        "obj" => Some("OBJ"),
        "fbx" => Some("FBX"),
        _ => None,
    }
}

fn with_article(text: &str) -> String {
    format!("{} {text}", if "AEFHILMNORSX".contains(text.chars().next().unwrap_or('B')) { "an" } else { "a" })
}

fn format_list(formats: &[&str]) -> String {
    let list = if formats.len() == 1 { formats[0].to_string() } else { format!("{} or {}", formats[..formats.len() - 1].join(", "), formats[formats.len() - 1]) };
    with_article(&list)
}

const CONVERT_FORMATS: [&str; 6] = ["GLTF", "FBX", "USDZ", "OBJ", "STL", "3MF"];
const CONVERT_TEXTURE_FORMATS: [&str; 9] = ["JPEG", "PNG", "WEBP", "BMP", "DPX", "HDR", "OPEN_EXR", "TARGA", "TIFF"];
const TEXTURE_VIEW_SLOTS: [&str; 4] = ["front", "back", "left", "right"];

fn check_range(problems: &mut Vec<Problem>, field: &str, value: u64, min: u64, max: u64) -> bool {
    if value < min || value > max {
        problems.push(problem("OUT_OF_RANGE", format!("{field} must be between {} and {}.", format_count(min), format_count(max)), Some(field)));
        return false;
    }
    true
}

fn check_number(problems: &mut Vec<Problem>, field: &str, value: f64, min: f64, max: f64) -> bool {
    if !value.is_finite() || value < min || value > max {
        problems.push(problem("OUT_OF_RANGE", format!("{field} must be a number between {min} and {max}."), Some(field)));
        return false;
    }
    true
}

fn names(list: &[String]) -> Option<Vec<String>> {
    let names: Vec<String> = list.iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
    (!names.is_empty()).then_some(names)
}

/// Inputs for one refine job.
#[derive(Clone, Debug)]
pub struct RefineInput {
    pub tool: Tool,
    pub source_post_id: Option<u64>,
    pub source_file_url: Option<String>,
    pub source_formats: Vec<String>,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub availability: Option<String>,
}

/// The SDK's `buildRefineRequest`: the body the Studio's tool panels send, or every problem.
pub fn build_refine(input: &RefineInput) -> Result<generate::Built, Vec<Problem>> {
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    let tool = &input.tool;
    let label = tool.label();
    let mut request = Map::new();

    // The source.
    let url = input.source_file_url.as_deref().map(str::trim).unwrap_or("").to_string();
    let has_post = input.source_post_id.is_some();
    if has_post && !url.is_empty() {
        problems.push(problem("SOURCE_CONFLICT", "Use either sourcePostId or sourceFileUrl, not both.", Some("sourceFileUrl")));
    } else if !has_post && url.is_empty() {
        problems.push(problem("SOURCE_REQUIRED", "Name the mesh to work on: sourcePostId for one of your assets, or sourceFileUrl.", Some("sourcePostId")));
    }
    let mut formats: Vec<String> = input.source_formats.iter().map(|f| f.to_ascii_uppercase()).collect();
    if let Some(id) = input.source_post_id {
        if id < 1 {
            problems.push(problem("INVALID_SOURCE", "sourcePostId must be a positive whole number.", Some("sourcePostId")));
        } else {
            request.insert("sourcePostId".into(), json!(id));
        }
    }
    if !url.is_empty() {
        let checked = check_url(&mut problems, "sourceFileUrl", &url, "The mesh address");
        request.insert("sourceFileUrl".into(), json!(checked));
        match mesh_format_from_url(&url) {
            Some(f) => formats = vec![f.to_string()],
            None => problems.push(problem("SOURCE_FORMAT_UNKNOWN", "The mesh address must end in .glb, .obj or .fbx so its format can be read.", Some("sourceFileUrl"))),
        }
    }
    let accepted = tool.accepts();
    let held: Vec<&String> = formats.iter().filter(|f| ["GLB", "OBJ", "FBX"].contains(&f.as_str())).collect();
    if !held.is_empty() && !held.iter().any(|f| accepted.contains(&f.as_str())) {
        let convertible: Vec<&str> = accepted.iter().copied().filter(|f| CONVERT_FORMATS.contains(f)).collect();
        let held_list: Vec<&str> = held.iter().map(|s| s.as_str()).collect();
        problems.push(problem(
            "SOURCE_FORMAT_NOT_ACCEPTED",
            format!(
                "{label} needs {} mesh, and this one is {}. {}",
                format_list(accepted),
                held_list.join(" or "),
                if convertible.is_empty() { format!("Use a {} source instead.", accepted.join(" or ")) } else { format!("Convert it to {} with refine convert first.", convertible.join(" or ")) }
            ),
            Some(if url.is_empty() { "sourceFormat" } else { "sourceFileUrl" }),
        ));
    }

    // The tool.
    let (code, model): (String, Option<&str>) = match tool {
        Tool::Retopo { faces, quad, bake, unwrap_uvs, part_names } => {
            request.insert("model".into(), json!("r1"));
            let faces = faces.unwrap_or(8_000);
            let (min, max) = if *quad { (500, 10_000) } else { (500, 20_000) };
            if check_range(&mut problems, "faces", faces, min, max) {
                request.insert("faceCount".into(), json!(faces));
            }
            request.insert("polygonType".into(), json!(if *quad { "quadrilateral" } else { "triangle" }));
            if *bake == Some(false) {
                request.insert("bake".into(), json!(false));
            }
            if *unwrap_uvs {
                request.insert("unwrapUvs".into(), json!(true));
            }
            if let Some(n) = names(part_names) {
                request.insert("partNames".into(), json!(n));
            }
            ("smart_topology".into(), Some("r1"))
        }
        Tool::Segment { smart, granularity, split_by_connectivity, prompt } => {
            let prompt = prompt.as_deref().map(str::trim).unwrap_or("");
            if *smart {
                if split_by_connectivity.is_some() {
                    problems.push(problem("OPTION_NOT_APPLICABLE", "splitByConnectivity applies to mode ai only. Remove it.", Some("splitByConnectivity")));
                }
                if prompt.chars().count() > 1024 {
                    problems.push(problem("PROMPT_TOO_LONG", "The prompt must be 1,024 characters or fewer.", Some("prompt")));
                } else if !prompt.is_empty() {
                    request.insert("prompt".into(), json!(prompt));
                }
            } else if !prompt.is_empty() {
                problems.push(problem("OPTION_NOT_APPLICABLE", "prompt applies to mode smart only. Remove it.", Some("prompt")));
            }
            request.insert("segmentGranularity".into(), json!(granularity.as_deref().unwrap_or("balanced")));
            if !*smart && *split_by_connectivity == Some(false) {
                request.insert("splitByConnectivity".into(), json!(false));
            }
            ((if *smart { "smart_segmentation" } else { "ai_segmentation" }).into(), None)
        }
        Tool::Uv { bake, orientation, compress } => {
            // Off in the Studio while the server's default is on: so `false` travels unless asked.
            if !*bake {
                request.insert("bake".into(), json!(false));
            }
            if let Some(o) = orientation.as_deref().filter(|o| *o != "as-is") {
                request.insert("exportOrientation".into(), json!(o));
            }
            if *compress {
                request.insert("compressGeometry".into(), json!(true));
            }
            ("smart_uv".into(), None)
        }
        Tool::Texture { tier, image_url, views, alignment, pbr, bake, fast, delight, part_names, seed } => {
            let tier = tier.as_deref().unwrap_or("standard");
            let image_url = image_url.as_deref().map(str::trim).unwrap_or("");
            let views: Vec<&(String, String)> = views.iter().filter(|(_, u)| !u.trim().is_empty()).collect();
            if !views.is_empty() {
                if !image_url.is_empty() {
                    problems.push(problem("IMAGE_WITH_VIEWS", "Send views or imageUrl, not both. Put the main picture in views.front.", Some("imageUrl")));
                }
                let mut by_slot: Vec<(String, String)> = Vec::new();
                for (slot, raw) in &views {
                    if !TEXTURE_VIEW_SLOTS.contains(&slot.as_str()) {
                        problems.push(problem("VIEW_NOT_SUPPORTED", format!("AI Texturing takes {} views, not {slot}.", TEXTURE_VIEW_SLOTS.join(", ")), Some(&format!("views.{slot}"))));
                        continue;
                    }
                    let u = check_url(&mut problems, &format!("views.{slot}"), raw, &format!("The {slot} view address"));
                    by_slot.retain(|(s, _)| s != slot);
                    by_slot.push((slot.clone(), u));
                }
                if !by_slot.iter().any(|(s, _)| s == "front") {
                    problems.push(problem("FRONT_VIEW_REQUIRED", "Texturing from several views needs the front view.", Some("views.front")));
                }
                let ordered: Vec<Value> = TEXTURE_VIEW_SLOTS.iter().filter_map(|slot| by_slot.iter().find(|(s, _)| s == slot).map(|(s, u)| json!({ "viewType": s, "imageUrl": u }))).collect();
                request.insert("multiViewImages".into(), Value::Array(ordered));
            } else if image_url.is_empty() {
                problems.push(problem("REFERENCE_REQUIRED", "AI Texturing paints from a reference picture. Give imageUrl, or views.", Some("imageUrl")));
            } else {
                let u = check_url(&mut problems, "imageUrl", image_url, "The reference picture address");
                request.insert("imageUrl".into(), json!(u));
            }
            request.insert("textureAlignment".into(), json!(alignment.as_deref().unwrap_or("original_image")));
            if let Some(s) = seed {
                request.insert("textureSeed".into(), json!(s));
            }
            if *bake == Some(false) {
                request.insert("bake".into(), json!(false));
            }
            if let Some(n) = names(part_names) {
                request.insert("partNames".into(), json!(n));
            }
            request.insert("enablePBR".into(), json!(pbr.unwrap_or(true)));
            if *fast {
                if tier == "standard" {
                    request.insert("textureFast".into(), json!(true));
                } else {
                    warnings.push("textureFast only speeds up the standard tier, so it is not sent with hd or 8k.".to_string());
                }
            }
            request.insert("delight".into(), json!(delight.unwrap_or(true)));
            let code = match tier {
                "hd" => "retexture_hd",
                "8k" => "retexture_8k",
                _ => "retexture",
            };
            (code.into(), None)
        }
        Tool::Rig { rig_type, rig_spec, rig_format } => {
            let rig_type = rig_type.as_deref().unwrap_or("biped");
            if rig_type != "biped" {
                request.insert("rigType".into(), json!(rig_type));
            }
            if let Some(spec) = rig_spec.as_deref().filter(|s| *s != "standard") {
                if rig_type != "biped" {
                    problems.push(problem("RIG_SPEC_NEEDS_BIPED", format!("rigSpec {spec} names a humanoid skeleton. Use it with rigType biped, or leave it out."), Some("rigSpec")));
                } else {
                    request.insert("rigSpec".into(), json!(spec));
                }
            }
            if let Some(f) = rig_format.as_deref().filter(|f| *f != "glb") {
                request.insert("rigOutFormat".into(), json!(f));
            }
            ("auto_rigging".into(), None)
        }
        Tool::Convert(o) => {
            let format = o.output_format.as_deref();
            match format {
                None => problems.push(problem("OUTPUT_FORMAT_REQUIRED", format!("Choose an outputFormat: {}.", CONVERT_FORMATS.join(", ")), Some("outputFormat"))),
                Some(f) if CONVERT_FORMATS.contains(&f) => {
                    request.insert("outputFormat".into(), json!(f));
                }
                Some(_) => problems.push(problem("INVALID_OPTION", format!("outputFormat must be one of: {}.", CONVERT_FORMATS.join(", ")), Some("outputFormat"))),
            }
            if o.quad && format.is_some_and(|f| f != "FBX") {
                problems.push(problem("QUAD_NEEDS_FBX", "Quad output is written as FBX. Choose outputFormat FBX, or export triangles.", Some("quad")));
            }
            if o.force_symmetry == Some(true) && !o.quad {
                problems.push(problem("SYMMETRY_NEEDS_QUAD", "forceSymmetry applies to quad output only.", Some("forceSymmetry")));
            }
            if o.export_vertex_colors == Some(true) && format != Some("OBJ") && format != Some("GLTF") {
                problems.push(problem("VERTEX_COLORS_NEED_OBJ_OR_GLTF", "Vertex colours can only be written to OBJ or GLTF.", Some("exportVertexColors")));
            }
            if o.fbx_preset.is_some() && format != Some("FBX") {
                problems.push(problem("FBX_PRESET_NEEDS_FBX", "fbxPreset applies to FBX output only.", Some("fbxPreset")));
            }
            if o.flatten_bottom_threshold.is_some() && o.flatten_bottom != Some(true) {
                problems.push(problem("OPTION_NOT_APPLICABLE", "flattenBottomThreshold needs flattenBottom.", Some("flattenBottomThreshold")));
            }
            if o.animate_in_place == Some(true) && o.with_animation == Some(false) {
                problems.push(problem("OPTION_NOT_APPLICABLE", "animateInPlace needs withAnimation.", Some("animateInPlace")));
            }
            let mut model = None;
            if o.quad {
                request.insert("polygonType".into(), json!("quadrilateral"));
                model = Some("n25");
            }
            if let Some(limit) = o.face_limit {
                let max = if o.quad { 150_000 } else { 1_000_000 };
                if check_range(&mut problems, "faceLimit", limit, 1_000, max) {
                    request.insert("faceCount".into(), json!(limit));
                }
            }
            if let Some(v) = o.force_symmetry {
                request.insert("forceSymmetry".into(), json!(v));
            }
            if let Some(v) = o.flatten_bottom {
                request.insert("flattenBottom".into(), json!(v));
            }
            if let Some(t) = o.flatten_bottom_threshold
                && check_number(&mut problems, "flattenBottomThreshold", t, 0.0, 1.0)
            {
                request.insert("flattenBottomThreshold".into(), json!(t));
            }
            if let Some(size) = o.texture_size
                && check_range(&mut problems, "textureSize", size, 128, 4096)
            {
                request.insert("textureSize".into(), json!(size));
            }
            if let Some(f) = &o.texture_format {
                if CONVERT_TEXTURE_FORMATS.contains(&f.as_str()) {
                    request.insert("textureFormat".into(), json!(f));
                } else {
                    problems.push(problem("INVALID_OPTION", format!("textureFormat must be one of: {}.", CONVERT_TEXTURE_FORMATS.join(", ")), Some("textureFormat")));
                }
            }
            if let Some(v) = o.pack_uv {
                request.insert("packUv".into(), json!(v));
            }
            if let Some(v) = o.export_vertex_colors {
                request.insert("exportVertexColors".into(), json!(v));
            }
            if let Some(v) = o.pivot_to_center_bottom {
                request.insert("pivotToCenterBottom".into(), json!(v));
            }
            if let Some(s) = o.scale_factor
                && check_number(&mut problems, "scaleFactor", s, 0.001, 1000.0)
            {
                request.insert("scaleFactor".into(), json!(s));
            }
            if let Some(v) = o.with_animation {
                request.insert("withAnimation".into(), json!(v));
            }
            if let Some(v) = o.animate_in_place {
                request.insert("animateInPlace".into(), json!(v));
            }
            if let Some(v) = &o.export_orientation {
                request.insert("exportOrientation".into(), json!(v));
            }
            if let Some(v) = &o.fbx_preset {
                request.insert("fbxPreset".into(), json!(v));
            }
            if let Some(m) = model {
                request.insert("model".into(), json!(m));
            }
            (convert_tier(o).into(), model)
        }
    };

    let metadata = build_metadata(input.title.as_deref(), &input.tags, input.availability.as_deref(), &mut problems);
    if !problems.is_empty() {
        return Err(problems);
    }
    request.insert("spec".into(), json!({ "postProcess": [code] }));
    apply_metadata(&mut request, &metadata);
    request.insert("origin".into(), json!(generate::ORIGIN));
    let mut quote = json!({ "postProcess": [code] });
    if let Some(m) = model {
        quote["model"] = json!(m);
    }
    Ok(generate::Built { request: Value::Object(request), quote, warnings })
}

// ----------------------------------------------------------------------------- the commands

fn parse_texture_views(values: &[String]) -> ZResult<Vec<(String, String)>> {
    let mut views: Vec<(String, String)> = Vec::new();
    for value in values {
        let (side, source) = value.split_once('=').map(|(s, v)| (s.trim().to_ascii_lowercase(), v.trim().to_string())).unwrap_or_default();
        if !TEXTURE_VIEW_SLOTS.contains(&side.as_str()) || source.is_empty() {
            return Err(ZettaError::usage(format!("--view \"{value}\" should look like front=./front.png (sides: {}).", TEXTURE_VIEW_SLOTS.join(", "))));
        }
        views.retain(|(s, _)| *s != side);
        views.push((side, source));
    }
    Ok(views)
}

/// A picture for the image-edit route: `{sourcePostId}` for image:<id>, else the bytes inline.
fn reference_source(client: &Client, value: &str) -> ZResult<Value> {
    if let Some(id) = value.strip_prefix("image:").and_then(|n| n.parse::<u64>().ok()) {
        return Ok(json!({ "sourcePostId": id }));
    }
    if generate::is_url(value) {
        let bytes = generate::fetch_bytes(client, value)?;
        return Ok(json!({ "image": { "data": generate::base64_encode(&bytes), "contentType": generate::picture_type(&bytes) } }));
    }
    Ok(json!({ "image": generate::inline_picture(value)? }))
}

/// With --prompt and no --reference: the asset's thumbnail is the starting picture.
fn thumbnail_source(client: &Client, source: &str) -> ZResult<Value> {
    let Ok(id) = source.parse::<u64>() else {
        return Err(ZettaError::usage("With --prompt and no --reference, the source must be a library asset (its thumbnail is the starting picture)."));
    };
    let detail = jobs::get(client, id)?;
    let Some(url) = detail["generation"]["thumbnailURL"].as_str().filter(|u| !u.is_empty()) else {
        return Err(ZettaError::usage(format!("#{source} has no thumbnail; give --reference too.")));
    };
    let bytes = generate::fetch_bytes(client, url).map_err(|_| ZettaError::usage(format!("Couldn't fetch #{source}'s thumbnail; give --reference too.")))?;
    Ok(json!({ "image": { "data": generate::base64_encode(&bytes), "contentType": generate::picture_type(&bytes) } }))
}

/// Finishes the texture tool's reference once the spend is approved.
enum TexturePrep {
    None,
    Views { views: Vec<(String, String)>, remove_bg: bool },
    Reference { reference: String, remove_bg: bool },
    Prompt { prompt: String, reference: Option<String> },
}

fn run_tool(client: &Client, common: &Common, tool: Tool, prep: TexturePrep, out: Out) -> ZResult<u8> {
    let source = resolve_source(client, &common.source)?;
    let input = |tool: Tool, file_url: Option<String>| RefineInput {
        tool,
        source_post_id: source.post_id,
        source_file_url: file_url,
        source_formats: source.formats.clone(),
        title: common.title.clone(),
        tags: common.tag.clone(),
        availability: common.visibility.clone(),
    };
    let draft = build_refine(&input(tool.clone(), source.file_url.clone())).map_err(|p| fail_on_problems(&p, "These options don't work together"))?;
    if let Some(limits) = generate::plan_limits(client) {
        let problems = generate::check_entitlements(&draft.request, &limits);
        if !problems.is_empty() {
            return Err(fail_on_problems(&problems, "Your plan doesn't allow this"));
        }
    }
    for w in &draft.warnings {
        out.note(&format!("Note: {w}"));
    }
    let job = PaidJob { what: tool.label().to_string(), request: draft.request.clone(), quote: draft.quote.clone(), spend: &common.spend, wait: &common.wait, formats: &common.format };
    generate::run_paid_job(client, job, out, || {
        // Only once the spend is approved: upload a local model, make or upload the reference.
        let file_url = match &source.local {
            Some(path) => {
                let (bytes, kind) = uploads::read_local(Path::new(path))?;
                out.note(&format!("Uploading {path} ({} KB)...", bytes.len() / 1024));
                Some(uploads::upload(client, &bytes, kind.content_type(), Some("glb"))?.file_url)
            }
            None => source.file_url.clone(),
        };
        let tool = match (tool, prep) {
            (Tool::Texture { tier, alignment, pbr, bake, fast, delight, part_names, seed, .. }, prep) => {
                let (image_url, views) = match prep {
                    TexturePrep::Views { views, remove_bg } => {
                        let mut resolved = Vec::new();
                        for (side, src) in views {
                            resolved.push((side.clone(), generate::resolve_picture(client, &src, remove_bg, &format!("the {side} view"), out)?));
                        }
                        (None, resolved)
                    }
                    TexturePrep::Reference { reference, remove_bg } => (Some(generate::resolve_picture(client, &reference, remove_bg, "the reference", out)?), Vec::new()),
                    TexturePrep::Prompt { prompt, reference } => {
                        out.note("Making a reference picture from the description...");
                        let start = match &reference {
                            Some(r) => reference_source(client, r)?,
                            None => thumbnail_source(client, &common.source)?,
                        };
                        let mut body = json!({ "prompt": prompt.trim(), "for3D": true, "pipelineStep": true });
                        generate::merge(&mut body, start);
                        let result = generate::image_request(client, "/2d/img-edit", body)?;
                        (Some(generate::upload_first_image(client, &result, "the description")?), Vec::new())
                    }
                    TexturePrep::None => (None, Vec::new()),
                };
                Tool::Texture { tier, image_url, views, alignment, pbr, bake, fast, delight, part_names, seed }
            }
            (other, _) => other,
        };
        build_refine(&input(tool, file_url)).map(|b| b.request).map_err(|p| fail_on_problems(&p, "These options don't work together"))
    })
}

fn tri(yes: bool, no: bool) -> Option<bool> {
    if no {
        Some(false)
    } else if yes {
        Some(true)
    } else {
        None
    }
}

pub fn run(client: &Client, command: RefineCommand, out: Out) -> ZResult<u8> {
    match command {
        RefineCommand::Retopo { common, faces, quads, no_bake, unwrap_uvs, part } => {
            run_tool(client, &common, Tool::Retopo { faces, quad: quads, bake: no_bake.then_some(false), unwrap_uvs, part_names: part }, TexturePrep::None, out)
        }
        RefineCommand::Segment { common, smart, granularity, no_split_by_connectivity, prompt } => {
            run_tool(client, &common, Tool::Segment { smart, granularity, split_by_connectivity: no_split_by_connectivity.then_some(false), prompt }, TexturePrep::None, out)
        }
        RefineCommand::Uv { common, bake, orientation, compress } => run_tool(client, &common, Tool::Uv { bake, orientation, compress }, TexturePrep::None, out),
        RefineCommand::Texture { common, reference, view, prompt, tier, alignment, no_pbr, no_bake, fast, no_delight, remove_bg, part, seed } => {
            let views = parse_texture_views(&view)?;
            if !views.is_empty() && (reference.is_some() || prompt.is_some()) {
                return Err(ZettaError::usage("Use --view, or --reference/--prompt, not both."));
            }
            if views.is_empty() && reference.is_none() && prompt.is_none() {
                return Err(ZettaError::usage("Give --reference <picture>, --prompt <description> or --view side=<picture>."));
            }
            let placeholder = "https://placeholder.invalid/reference.png".to_string();
            let tool = |image_url: Option<String>, views: Vec<(String, String)>| Tool::Texture {
                tier: tier.clone(),
                image_url,
                views,
                alignment: alignment.as_deref().map(|a| if a == "image" { "original_image".to_string() } else { "geometry".to_string() }),
                pbr: no_pbr.then_some(false),
                bake: no_bake.then_some(false),
                fast,
                delight: no_delight.then_some(false),
                part_names: part.clone(),
                seed,
            };
            if !views.is_empty() {
                let placeholders = views.iter().map(|(s, _)| (s.clone(), "https://placeholder.invalid/view.png".to_string())).collect();
                return run_tool(client, &common, tool(None, placeholders), TexturePrep::Views { views, remove_bg }, out);
            }
            let prep = match prompt {
                Some(p) => TexturePrep::Prompt { prompt: p, reference },
                None => TexturePrep::Reference { reference: reference.unwrap_or_default(), remove_bg },
            };
            run_tool(client, &common, tool(Some(placeholder), Vec::new()), prep, out)
        }
        RefineCommand::Rig { common, rig_type, rig_spec, rig_format } => run_tool(client, &common, Tool::Rig { rig_type, rig_spec, rig_format }, TexturePrep::None, out),
        RefineCommand::Convert {
            common,
            to,
            quad,
            symmetry,
            faces,
            flatten_bottom,
            flatten_threshold,
            texture_size,
            texture_format,
            pack_uv,
            vertex_colors,
            pivot_bottom,
            scale,
            with_animation,
            no_animation,
            in_place,
            orientation,
            fbx_preset,
        } => {
            let to = to.to_ascii_uppercase();
            if !CONVERT_FORMATS.contains(&to.as_str()) {
                return Err(ZettaError::usage(format!("--to must be one of: {}.", CONVERT_FORMATS.join(", "))));
            }
            let texture_format = texture_format.map(|f| match f.to_ascii_uppercase().as_str() {
                "JPG" => "JPEG".to_string(),
                "EXR" => "OPEN_EXR".to_string(),
                "TGA" => "TARGA".to_string(),
                other => other.to_string(),
            });
            if let Some(f) = &texture_format
                && !CONVERT_TEXTURE_FORMATS.contains(&f.as_str())
            {
                return Err(ZettaError::usage(format!("--texture-format must be one of: {}.", CONVERT_TEXTURE_FORMATS.join(", "))));
            }
            let options = ConvertOptions {
                output_format: Some(to),
                quad,
                force_symmetry: symmetry.then_some(true),
                face_limit: faces,
                flatten_bottom: flatten_bottom.then_some(true),
                flatten_bottom_threshold: flatten_threshold,
                texture_size,
                texture_format,
                pack_uv: pack_uv.then_some(true),
                export_vertex_colors: vertex_colors.then_some(true),
                pivot_to_center_bottom: pivot_bottom.then_some(true),
                scale_factor: scale,
                with_animation: tri(with_animation, no_animation),
                animate_in_place: in_place.then_some(true),
                export_orientation: orientation,
                fbx_preset,
            };
            run_tool(client, &common, Tool::Convert(options), TexturePrep::None, out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testserver::{Route, TestServer};
    use super::super::exit;
    use super::*;

    const REF: &str = "https://cdn.example.com/oak.jpg";

    fn post(tool: Tool) -> RefineInput {
        RefineInput { tool, source_post_id: Some(5), source_file_url: None, source_formats: vec![], title: None, tags: vec![], availability: None }
    }

    fn texture(image_url: Option<&str>, views: Vec<(String, String)>, tier: Option<&str>) -> Tool {
        Tool::Texture { tier: tier.map(str::to_string), image_url: image_url.map(str::to_string), views, alignment: None, pbr: None, bake: None, fast: false, delight: None, part_names: vec![], seed: None }
    }

    fn codes(i: &RefineInput) -> Vec<String> {
        build_refine(i).err().unwrap_or_default().into_iter().map(|p| p.code).collect()
    }

    #[test]
    fn each_tools_body_matches_the_sdk_builder() {
        let r = build_refine(&post(Tool::Retopo { faces: None, quad: false, bake: None, unwrap_uvs: false, part_names: vec![] })).unwrap();
        assert_eq!(r.request, json!({ "spec": { "postProcess": ["smart_topology"] }, "sourcePostId": 5, "model": "r1", "faceCount": 8_000, "polygonType": "triangle", "origin": "z3d" }));
        assert_eq!(r.quote, json!({ "postProcess": ["smart_topology"], "model": "r1" }));
        assert_eq!(codes(&post(Tool::Retopo { faces: Some(20_001), quad: false, bake: None, unwrap_uvs: false, part_names: vec![] })), ["OUT_OF_RANGE"]);
        assert_eq!(codes(&post(Tool::Retopo { faces: Some(10_001), quad: true, bake: None, unwrap_uvs: false, part_names: vec![] })), ["OUT_OF_RANGE"]);
        let s = build_refine(&post(Tool::Segment { smart: false, granularity: None, split_by_connectivity: None, prompt: None })).unwrap();
        assert_eq!(s.request, json!({ "spec": { "postProcess": ["ai_segmentation"] }, "sourcePostId": 5, "segmentGranularity": "balanced", "origin": "z3d" }));
        let smart = build_refine(&post(Tool::Segment { smart: true, granularity: Some("detailed".into()), split_by_connectivity: None, prompt: Some(" a robot ".into()) })).unwrap();
        assert_eq!((smart.request["prompt"].clone(), smart.request["spec"]["postProcess"][0].clone()), (json!("a robot"), json!("smart_segmentation")));
        assert_eq!(codes(&post(Tool::Segment { smart: false, granularity: None, split_by_connectivity: None, prompt: Some("a robot".into()) })), ["OPTION_NOT_APPLICABLE"]);
        let uv = build_refine(&post(Tool::Uv { bake: false, orientation: None, compress: false })).unwrap();
        assert_eq!(uv.request, json!({ "spec": { "postProcess": ["smart_uv"] }, "sourcePostId": 5, "bake": false, "origin": "z3d" }));
        let t = build_refine(&post(texture(Some(REF), vec![], None))).unwrap();
        assert_eq!(t.request, json!({ "spec": { "postProcess": ["retexture"] }, "sourcePostId": 5, "imageUrl": REF, "textureAlignment": "original_image", "enablePBR": true, "delight": true, "origin": "z3d" }));
        assert_eq!(build_refine(&post(texture(Some(REF), vec![], Some("8k")))).unwrap().quote, json!({ "postProcess": ["retexture_8k"] }));
        assert_eq!(codes(&post(texture(None, vec![], None))), ["REFERENCE_REQUIRED"]);
        assert_eq!(codes(&post(texture(None, vec![("left".into(), REF.into()), ("back".into(), REF.into())], None))), ["FRONT_VIEW_REQUIRED"]);
        assert_eq!(codes(&post(texture(None, vec![("front".into(), "cdn.example.com/f.png".into())], None))), ["INVALID_URL"]);
        let rig = build_refine(&post(Tool::Rig { rig_type: Some("quadruped".into()), rig_spec: None, rig_format: Some("fbx".into()) })).unwrap();
        assert_eq!((rig.request["rigType"].clone(), rig.request["rigOutFormat"].clone()), (json!("quadruped"), json!("fbx")));
        assert_eq!(codes(&post(Tool::Rig { rig_type: Some("avian".into()), rig_spec: Some("unreal".into()), rig_format: None })), ["RIG_SPEC_NEEDS_BIPED"]);
        let c = build_refine(&post(Tool::Convert(ConvertOptions { output_format: Some("USDZ".into()), ..ConvertOptions::default() }))).unwrap();
        assert_eq!(c.request["spec"]["postProcess"][0], "convert_format");
        let adv = build_refine(&post(Tool::Convert(ConvertOptions { output_format: Some("FBX".into()), quad: true, ..ConvertOptions::default() }))).unwrap();
        assert_eq!((adv.quote.clone(), adv.request["polygonType"].clone()), (json!({ "postProcess": ["convert_format_advanced"], "model": "n25" }), json!("quadrilateral")));
        assert_eq!(codes(&post(Tool::Convert(ConvertOptions { output_format: Some("OBJ".into()), quad: true, ..ConvertOptions::default() }))), ["QUAD_NEEDS_FBX"]);
        let url = RefineInput { source_post_id: None, source_file_url: Some("https://x.example/m.fbx".into()), ..post(Tool::Segment { smart: true, granularity: None, split_by_connectivity: None, prompt: None }) };
        assert_eq!(codes(&url), ["SOURCE_FORMAT_NOT_ACCEPTED"]);
    }

    fn command(argv: &[&str]) -> RefineCommand {
        use clap::Parser;
        #[derive(clap::Parser)]
        struct T {
            #[command(subcommand)]
            c: RefineCommand,
        }
        let mut all = vec!["t"];
        all.extend_from_slice(argv);
        T::parse_from(all).c
    }

    #[test]
    fn a_rig_is_priced_approved_submitted_and_downloaded() {
        let storage = TestServer::start(vec![Route::bytes("GET", "/files/rigged.fbx", "FBX-bytes")]);
        let sb = storage.base.clone();
        let api = TestServer::start(vec![
            Route::json("GET", "/api/3d/generations/12", json!({ "generation": { "id": 12, "status": "success", "result": { "files": [{ "key": "u/a.glb", "type": "glb" }] } } })),
            Route::json("GET", "/api/3d/entitlements", json!({ "entitlements": { "allowsPrivateGenerations": true, "allowsPostProcess": true } })),
            Route::json("POST", "/api/3d/quote", json!({ "credits": 27, "lines": [] })),
            Route::json("POST", "/api/3d/generations", json!({ "generation": { "id": 13, "status": "queued" }, "quote": { "credits": 27 }, "charged": true })),
            Route::json("GET", "/api/3d/generations/13", json!({ "generation": { "id": 13, "status": "success", "title": "Hero", "result": { "files": [{ "key": "u/rigged.fbx", "type": "fbx" }] } } })),
            Route::json("GET", "/api/3d/generations/13/download", json!({ "url": format!("{sb}/files/rigged.fbx") })),
        ]);
        let client = api.client();
        let out = Out { json: true };
        assert_eq!(run(&client, command(&["rig", "12", "--rig-format", "fbx", "--dry-run"]), out).unwrap(), exit::OK);
        assert!(api.last("POST", "/api/3d/generations").is_none());
        assert_eq!(run(&client, command(&["rig", "12"]), out).unwrap_err().code, "SPEND_NOT_CONFIRMED");
        let dir = std::env::temp_dir().join(format!("z3d-rig-{}", super::super::client::new_key()));
        let code = run(&client, command(&["rig", "12", "--rig-format", "fbx", "--max-credits", "30", "--out", dir.to_str().unwrap()]), out).unwrap();
        assert_eq!(code, exit::OK);
        let sent = api.last("POST", "/api/3d/generations").unwrap();
        assert_eq!(sent.json(), json!({ "spec": { "postProcess": ["auto_rigging"] }, "sourcePostId": 12, "rigOutFormat": "fbx", "origin": "z3d" }));
        assert!(sent.header("idempotency-key").is_some_and(|k| k.starts_with("z3d-")));
        assert_eq!(std::fs::read(dir.join("13-hero-rigged.fbx")).unwrap(), b"FBX-bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unfinished_source_and_texture_flags_are_refused_early() {
        let api = TestServer::start(vec![Route::json("GET", "/api/3d/generations/3", json!({ "generation": { "id": 3, "status": "processing" } }))]);
        let out = Out { json: true };
        let e = run(&api.client(), command(&["retopo", "3", "--yes"]), out).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit_code()), ("GEN3D_NOT_READY", exit::CONFLICT));
        assert_eq!(run(&api.client(), command(&["texture", "3", "--yes"]), out).unwrap_err().exit_code(), exit::USAGE);
        assert_eq!(run(&api.client(), command(&["convert", "3", "--to", "dwg", "--yes"]), out).unwrap_err().exit_code(), exit::USAGE);
        assert_eq!(run(&api.client(), command(&["retopo", "model.obj", "--yes"]), out).unwrap_err().exit_code(), exit::USAGE);
    }

    #[test]
    fn a_texture_from_a_reference_uploads_it_after_approval() {
        let dir = std::env::temp_dir().join(format!("z3d-tex-{}", super::super::client::new_key()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&256u32.to_be_bytes());
        png.extend_from_slice(&256u32.to_be_bytes());
        let reference = dir.join("oak.png");
        std::fs::write(&reference, &png).unwrap();
        let storage = TestServer::start(vec![Route::json("PUT", "/put", json!({}))]);
        let api = TestServer::start(vec![
            Route::json("GET", "/api/3d/generations/5", json!({ "generation": { "id": 5, "status": "success", "result": { "files": [{ "key": "u/a.glb" }] } } })),
            Route::json("POST", "/api/3d/quote", json!({ "credits": 61, "lines": [] })),
            Route::json("POST", "/api/3d/uploads", json!({ "uploadUrl": format!("{}/put", storage.base), "method": "PUT", "headers": {}, "key": "k", "fileUrl": "https://files.example/oak.png" })),
            Route::json("POST", "/api/3d/generations", json!({ "generation": { "id": 6, "status": "queued" }, "quote": { "credits": 61 }, "charged": true })),
        ]);
        let out = Out { json: true };
        run(&api.client(), command(&["texture", "5", "--reference", reference.to_str().unwrap(), "--tier", "hd", "--dry-run"]), out).unwrap();
        assert!(storage.last("PUT", "/put").is_none(), "a dry run uploads nothing");
        run(&api.client(), command(&["texture", "5", "--reference", reference.to_str().unwrap(), "--tier", "hd", "--yes"]), out).unwrap();
        assert_eq!(storage.last("PUT", "/put").unwrap().body, png);
        let body = api.last("POST", "/api/3d/generations").unwrap().json();
        assert_eq!((body["imageUrl"].clone(), body["spec"]["postProcess"][0].clone()), (json!("https://files.example/oak.png"), json!("retexture_hd")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
