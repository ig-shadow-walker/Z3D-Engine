//! `z3d zetta asset …`: the person's Zetta 3D library. List, inspect, wait for and download
//! models; rename, tag, share and delete them; import models of their own and save edited ones
//! back; ask the AI for tags or the skeleton a model needs; make PBR texture maps from a model's
//! base colour; and convert a GLB to OBJ or STL locally, for free. The same commands, flags and
//! requests as the zetta CLI's `asset` commands.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};

use super::client::{Client, Req, new_key};
use super::images::{base64_decode, base64_encode, confirm, extension_for, fetch_bytes, require_dir, target_path};
use super::jobs;
use super::uploads::{self, MODEL_MAX_BYTES};
use super::{Out, ZResult, ZettaError, exit};

/// What a library item can be (the server's `feature`).
#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum AssetKind {
    #[value(name = "img23d")]
    Img23d,
    #[value(name = "txt23d")]
    Txt23d,
    #[value(name = "multiView23d")]
    MultiView23d,
    #[value(name = "retopology")]
    Retopology,
    #[value(name = "segmentation")]
    Segmentation,
    #[value(name = "smartSegmentation")]
    SmartSegmentation,
    #[value(name = "uvUnwrap")]
    UvUnwrap,
    #[value(name = "retexture")]
    Retexture,
    #[value(name = "autoRigging")]
    AutoRigging,
    #[value(name = "convertFormat")]
    ConvertFormat,
    #[value(name = "upload")]
    Upload,
}

impl AssetKind {
    fn code(self) -> &'static str {
        match self {
            AssetKind::Img23d => "img23d",
            AssetKind::Txt23d => "txt23d",
            AssetKind::MultiView23d => "multiView23d",
            AssetKind::Retopology => "retopology",
            AssetKind::Segmentation => "segmentation",
            AssetKind::SmartSegmentation => "smartSegmentation",
            AssetKind::UvUnwrap => "uvUnwrap",
            AssetKind::Retexture => "retexture",
            AssetKind::AutoRigging => "autoRigging",
            AssetKind::ConvertFormat => "convertFormat",
            AssetKind::Upload => "upload",
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum Status {
    Pending,
    Queued,
    Processing,
    Saving,
    Success,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Private,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum Sort {
    Created,
    Updated,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum StoredFormat {
    Glb,
    Fbx,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum ExportFormat {
    Obj,
    Stl,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq, Hash)]
pub enum TextureMap {
    Normal,
    Roughness,
    Metalness,
    Emissive,
    Ao,
}

impl TextureMap {
    fn code(self) -> &'static str {
        match self {
            TextureMap::Normal => "normal",
            TextureMap::Roughness => "roughness",
            TextureMap::Metalness => "metalness",
            TextureMap::Emissive => "emissive",
            TextureMap::Ao => "ao",
        }
    }

    fn label(self) -> &'static str {
        match self {
            TextureMap::Ao => "ambient occlusion",
            other => other.code(),
        }
    }

    /// How the Studio asks for each map, word for word.
    fn prompt(self) -> &'static str {
        match self {
            TextureMap::Normal => {
                "Convert this texture into a tangent-space normal map. Output must be flat lavender-blue (RGB 128,128,255) wherever the surface is flat, with red and green deviating only to encode the slope of the surface detail visible here. Keep the same layout and scale. No shading, no colour from the original, no lighting."
            }
            TextureMap::Roughness => {
                "Convert this texture into a greyscale roughness map. Black is mirror-smooth, white is fully matte. Base the values on the material each area appears to be — polished metal dark, raw wood or cloth light. Keep the same layout. Greyscale only, no colour, no shading."
            }
            TextureMap::Metalness => {
                "Convert this texture into a greyscale metalness mask. Pure white where the surface is metal, pure black everywhere else, with no midtones except at a genuine boundary. Keep the same layout. Greyscale only."
            }
            TextureMap::Emissive => {
                "Convert this texture into an emissive map. Pure black everywhere the surface does not emit light, and the emitted colour only where it genuinely glows — screens, lamps, hot metal, runes. If nothing in this texture would emit light, return solid black. Keep the same layout."
            }
            TextureMap::Ao => {
                "Convert this texture into a greyscale ambient occlusion map. White where light reaches freely, darkening only inside crevices, seams and contact areas implied by the detail here. Keep the same layout. Greyscale only, no colour, no directional shading."
            }
        }
    }
}

/// The frame size to ask a map for: the nearest offered size at or above the texture's longest edge.
fn map_resolution(longest_edge: u32) -> &'static str {
    if longest_edge > 2048 {
        "4K"
    } else if longest_edge > 1024 {
        "2K"
    } else {
        "1K"
    }
}

/// The skeletons `refine rig` takes.
pub const RIG_TYPES: [&str; 8] = ["biped", "quadruped", "hexapod", "octopod", "avian", "serpentine", "aquatic", "others"];
/// Features whose result is one GLB per part.
const SEGMENTED_FEATURES: [&str; 2] = ["segmentation", "smartSegmentation"];

#[derive(Subcommand, Clone, Debug)]
pub enum AssetCommand {
    /// List the 3D library (newest first). Filters combine.
    List {
        /// Page number (from 1).
        #[arg(long)]
        page: Option<u32>,
        /// Items per page (default 24).
        #[arg(long)]
        limit: Option<u32>,
        /// Only these statuses (repeat for several).
        #[arg(long, value_enum)]
        status: Vec<Status>,
        /// Only this kind: img23d, txt23d, multiView23d, retopology, segmentation, smartSegmentation,
        /// uvUnwrap, retexture, autoRigging, convertFormat, upload.
        #[arg(long, value_enum)]
        kind: Option<AssetKind>,
        /// Search ids, titles and tags (e.g. 412 or dragon).
        #[arg(long)]
        search: Option<String>,
        /// Only shared (public) or private items.
        #[arg(long, value_enum)]
        visibility: Option<Visibility>,
        /// Show each pipeline run as one entry, with the ids of the models it made.
        #[arg(long)]
        group_runs: bool,
        /// Order by when items were created (default) or last changed.
        #[arg(long, value_enum)]
        sort: Option<Sort>,
        /// Oldest first.
        #[arg(long)]
        oldest_first: bool,
    },
    /// Show one asset: status, queue position, files.
    Get {
        /// The asset id (from `z3d zetta asset list`).
        id: u64,
        /// Read anyone's shared asset (no sign-in needed).
        #[arg(long)]
        public: bool,
    },
    /// Wait until an asset finishes. Exits 0 on success, 9 if the job failed or was cancelled
    /// (refunded), 10 if --timeout passed first (the job keeps running: wait again).
    Wait {
        id: u64,
        /// Stop waiting after this long, e.g. 90s, 10m.
        #[arg(long)]
        timeout: Option<String>,
        /// Download the results into this folder when done.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Download the results into the current folder when done.
        #[arg(long)]
        download: bool,
        /// When downloading: only these formats (glb, fbx, obj, usdz …).
        #[arg(long)]
        format: Vec<String>,
    },
    /// Download an asset's result files (every file, or --format, or --primary for the best model file).
    Download {
        id: u64,
        /// Folder to save into (default: the current folder).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Only these formats, e.g. glb, fbx, obj, usdz, ply.
        #[arg(long)]
        format: Vec<String>,
        /// Only the single best model file (GLB, then FBX, glTF, OBJ).
        #[arg(long)]
        primary: bool,
        /// Replace existing files instead of adding -2, -3 …
        #[arg(long)]
        overwrite: bool,
    },
    /// Give an asset a title.
    Rename {
        id: u64,
        /// The new title (up to 200 characters).
        title: String,
    },
    /// Set, add or remove an asset's tags.
    Tag {
        id: u64,
        /// Replace all tags with these (repeat, or separate with commas).
        #[arg(long, value_delimiter = ',')]
        set: Option<Vec<String>>,
        /// Add these tags.
        #[arg(long, value_delimiter = ',')]
        add: Vec<String>,
        /// Remove these tags.
        #[arg(long, value_delimiter = ',')]
        remove: Vec<String>,
    },
    /// Make an asset public and get its share link.
    Share { id: u64 },
    /// Make an asset private again (needs a paid plan).
    Unshare { id: u64 },
    /// Cancel a job that hasn't started yet (full refund).
    Cancel { id: u64 },
    /// Delete assets and their files (asks first in a terminal; otherwise needs --yes). A job
    /// that's still running isn't refunded.
    Delete {
        #[arg(required = true)]
        ids: Vec<u64>,
        /// Delete without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Upload a model of the person's own into the library (free): GLB, glTF, FBX, OBJ, STL, PLY,
    /// DAE, 3DS, 3MF, AMF, USD/USDZ, VRML, LWO, KMZ or a zip. One file is stored as it is; several
    /// files or a folder (an OBJ with its .mtl and textures) go as one zip. Up to 512 MB.
    Import {
        /// The model file; or the model and its companion files; or a folder; or a .zip.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Title in the library (default: the model's file name).
        #[arg(long)]
        title: Option<String>,
        /// The library asset this model was made from, recorded with it.
        #[arg(long)]
        source: Option<u64>,
        /// It's a rig made from --source: filed as a rig rather than an upload.
        #[arg(long)]
        rigged: bool,
    },
    /// Save a model file over an asset's stored GLB or FBX, in place (the old file can't be got
    /// back; asks first in a terminal, otherwise needs --yes).
    Replace {
        id: u64,
        /// The new model: a .glb (or .fbx), up to 512 MB.
        file: PathBuf,
        /// For a segmented asset: which part (1 = the first).
        #[arg(long)]
        part: Option<u32>,
        /// Which stored file to replace: glb (default) or fbx. Must match the file.
        #[arg(long, value_enum)]
        format: Option<StoredFormat>,
        /// Replace without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Suggest a category and tags with AI (paid plans; uses AI tokens). Looks at the thumbnail,
    /// or 1–4 --frame pictures. --apply saves the tags.
    AutoTag {
        id: u64,
        /// Pictures of the model (1–4) to look at instead of the thumbnail.
        #[arg(long)]
        frame: Vec<PathBuf>,
        /// Save the suggested tags on the asset.
        #[arg(long)]
        apply: bool,
    },
    /// Guess which skeleton an asset needs before rigging (paid plans): biped, quadruped, hexapod,
    /// octopod, avian, serpentine, aquatic, others, or unknown.
    RigCheck {
        id: u64,
        /// 1–4 pictures of the model (front, side, back …) instead of the thumbnail.
        #[arg(long)]
        frame: Vec<PathBuf>,
    },
    /// Make PBR maps (normal, roughness, metalness, emissive, AO) from a model's base-colour
    /// texture with AI (paid plans). --apply also puts them on the model and saves it: over the
    /// asset's GLB (can't be undone), or as <name>-maps.glb for a local file.
    TextureMap {
        /// An asset id, a local .glb, or a base-colour picture (PNG, JPEG or WebP).
        source: String,
        /// Which map(s): normal, roughness, metalness, emissive, ao (repeat, or separate with commas).
        #[arg(long, value_enum, value_delimiter = ',', required = true)]
        map: Vec<TextureMap>,
        /// Only this material: its number (from 0) or its name.
        #[arg(long)]
        material: Option<String>,
        /// For a segmented asset: which part (1 = the first).
        #[arg(long)]
        part: Option<u32>,
        /// Folder to save the maps into (default: the current folder).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Also put the maps on the model and save it.
        #[arg(long)]
        apply: bool,
    },
    /// Featured public assets from the community.
    Featured {
        /// How many (1–50).
        #[arg(long)]
        limit: Option<u32>,
    },
    /// Convert a GLB to OBJ (with its materials and textures) or STL, locally and for free. For
    /// FBX, USDZ or 3MF use `z3d zetta refine convert` (on the server).
    Export {
        /// An asset id, or a local .glb.
        source: String,
        /// Target format: obj or stl.
        #[arg(long, value_enum)]
        format: ExportFormat,
        /// Folder to save into (default: the current folder).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

pub fn run(client: &Client, command: AssetCommand, out: Out) -> ZResult<u8> {
    match command {
        AssetCommand::List { page, limit, status, kind, search, visibility, group_runs, sort, oldest_first } => list(client, page, limit, &status, kind, search.as_deref(), visibility, group_runs, sort, oldest_first, out),
        AssetCommand::Get { id, public } => {
            let value = if public {
                let r = Client::anonymous(client.profile.clone()).get_with(&format!("/3d/public/generations/{id}"), Req { auth: false, ..Req::default() })?;
                summarize(&r["generation"], &client.profile.site_url)
            } else {
                let detail = jobs::get(client, id)?;
                let mut s = summarize(&detail["generation"], &client.profile.site_url);
                s["queuePosition"] = detail["queuePosition"].clone();
                s
            };
            out.result(&value, || render(&value));
            Ok(exit::OK)
        }
        AssetCommand::Wait { id, timeout, out: folder, download, format } => wait(client, id, timeout.as_deref(), folder, download, &format, out),
        AssetCommand::Download { id, out: folder, format, primary, overwrite } => {
            let detail = jobs::get(client, id)?;
            let generation = &detail["generation"];
            succeeded(generation)?;
            let dir = require_dir(folder.as_deref())?;
            let files = download_files(client, generation, &dir, &format, primary, overwrite)?;
            let value = json!({ "id": id, "files": files });
            out.result(&value, || saved_lines(&files));
            Ok(exit::OK)
        }
        AssetCommand::Rename { id, title } => {
            if title.is_empty() || title.chars().count() > 200 {
                return Err(ZettaError::usage("The title must be 1 to 200 characters."));
            }
            update(client, id, json!({ "title": title }), out)
        }
        AssetCommand::Tag { id, set, add, remove } => {
            if set.is_none() && add.is_empty() && remove.is_empty() {
                return Err(ZettaError::usage("Give --set, --add or --remove."));
            }
            let tags = match set {
                Some(s) => s,
                None => {
                    let detail = jobs::get(client, id)?;
                    let mut current: Vec<String> = detail["generation"]["tags"].as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect()).unwrap_or_default();
                    for t in add {
                        if !current.contains(&t) {
                            current.push(t);
                        }
                    }
                    current.retain(|t| !remove.contains(t));
                    current
                }
            };
            update(client, id, json!({ "tags": tags }), out)
        }
        AssetCommand::Share { id } => update(client, id, json!({ "availability": "public" }), out),
        AssetCommand::Unshare { id } => update(client, id, json!({ "availability": "private" }), out),
        AssetCommand::Cancel { id } => {
            let r = client.post(&format!("/3d/generations/{id}/cancel"), Req::default().once())?;
            let value = summarize(&r["generation"], &client.profile.site_url);
            out.result(&value, || format!("#{id} is {}.", value["status"].as_str().unwrap_or("?")));
            Ok(exit::OK)
        }
        AssetCommand::Delete { ids, yes } => delete(client, &ids, yes, out),
        AssetCommand::Import { files, title, source, rigged } => import(client, &files, title.as_deref(), source, rigged, out),
        AssetCommand::Replace { id, file, part, format, yes } => {
            let what = format!("#{id}{}", part.map(|p| format!(" part {p}")).unwrap_or_default());
            let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("the file").to_string();
            confirm(yes, &format!("Replace {what}'s model with {name}? The old file can't be got back."), "Cancelled; nothing was replaced.")?;
            let bytes = std::fs::read(&file).map_err(|e| ZettaError::new("FILE_NOT_FOUND", format!("Couldn't read {}: {e}", file.display())))?;
            let saved = replace(client, id, &bytes, &name, part, format, None)?;
            let mut value = json!({ "id": id, "format": saved.0, "key": saved.1, "bytes": bytes.len() });
            if let Some(p) = part {
                value["part"] = json!(p);
            }
            out.result(&value, || format!("Saved over {what} ({}, {} KB).", saved.0.to_uppercase(), bytes.len() / 1024));
            Ok(exit::OK)
        }
        AssetCommand::AutoTag { id, frame, apply } => {
            let frames = frames_for(client, id, &frame)?;
            let result = client.post("/ai/tags", Req::body(json!({ "frames": frames })).once().timeout(120))?;
            let tags = result["tags"].clone();
            if apply {
                client.patch(&format!("/3d/generations/{id}"), Req::body(json!({ "tags": tags })))?;
            }
            let value = json!({ "id": id, "category": result["category"], "tags": tags, "applied": apply, "aiTokensCharged": result["tokens"] });
            out.result(&value, || {
                let list: Vec<&str> = value["tags"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                format!("{}: {}{}", value["category"].as_str().unwrap_or("?"), list.join(", "), if apply { " (saved)" } else { "" })
            });
            Ok(exit::OK)
        }
        AssetCommand::RigCheck { id, frame } => {
            let frames = frames_for(client, id, &frame)?;
            let count = frames.len();
            let result = client.post("/ai/rigging-precheck", Req::body(json!({ "frames": frames })).once().timeout(120))?;
            let body = result["bodyType"].as_str().unwrap_or("unknown").to_string();
            let next = if RIG_TYPES.contains(&body.as_str()) { format!("z3d zetta refine rig {id} --rig-type {body}") } else { format!("z3d zetta refine rig {id} --rig-type <type>") };
            let value = json!({ "id": id, "bodyType": body, "confidence": result["confidence"], "reason": result["reason"], "frames": count, "next": next });
            out.result(&value, || format!("{} ({} confidence): {}\nnext: {next}", body, value["confidence"].as_str().unwrap_or("?"), value["reason"].as_str().unwrap_or("")));
            Ok(exit::OK)
        }
        AssetCommand::TextureMap { source, map, material, part, out: folder, apply } => texture_map(client, &source, &map, material.as_deref(), part, folder.as_deref(), apply, out),
        AssetCommand::Featured { limit } => {
            let r = Client::anonymous(client.profile.clone()).get_with("/3d/public/featured", Req { auth: false, ..Req::query(&[("limit", limit.map(|l| l.clamp(1, 50).to_string()))]) })?;
            let items: Vec<Value> = r["generations"].as_array().map(|a| a.iter().map(|g| summarize(g, &client.profile.site_url)).collect()).unwrap_or_default();
            let value = json!({ "items": items });
            out.result(&value, || items.iter().map(|a| format!("#{:<8} {:<40} {}", a["id"], a["title"].as_str().unwrap_or(""), a["shareUrl"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n"));
            Ok(exit::OK)
        }
        AssetCommand::Export { source, format, out: folder } => export(client, &source, format, folder.as_deref(), out),
    }
}

// ── summaries ─────────────────────────────────────────────────────────────

fn engine_label(id: &str) -> String {
    match id {
        "n1" => "Zetta N1",
        "n2" => "Zetta N2",
        "n3" => "Zetta N3",
        "n25" => "Zetta N2.5",
        "np1" => "Zetta Np1",
        "np15" => "Zetta Np1.5",
        "r1" => "Zetta R1",
        other => other,
    }
    .to_string()
}

pub fn feature_label(code: &str) -> String {
    match code {
        "img23d" => "image to 3D",
        "txt23d" => "text to 3D",
        "multiView23d" => "multi-view to 3D",
        "retopology" => "retopology",
        "segmentation" => "segmentation",
        "smartSegmentation" => "smart segmentation",
        "uvUnwrap" => "Smart UV",
        "retexture" => "texturing",
        "autoRigging" => "auto rig",
        "convertFormat" => "format conversion",
        "upload" => "upload",
        other => other,
    }
    .to_string()
}

/// A library item as people and agents see it (the zetta CLI's summary).
pub fn summarize(g: &Value, site_url: &str) -> Value {
    let files: Vec<Value> = g["result"]["files"].as_array().map(|a| a.iter().map(|f| json!({ "key": f["key"], "format": jobs::file_format(f), "bytes": f["bytes"], "label": f["label"] })).collect()).unwrap_or_default();
    let engine = g["selectedModel"].as_str();
    let mut s = json!({
        "id": g["id"],
        "status": g["status"],
        "kind": g["selectedFeature"],
        "engine": engine,
        "engineLabel": engine.map(engine_label),
        "title": g["title"],
        "tags": g["tags"].as_array().cloned().unwrap_or_default(),
        "availability": g["availability"],
        "prompt": g["inputPrompt"],
        "error": g["errorMessage"],
        "files": files,
        "thumbnailUrl": g["thumbnailURL"],
        "pipelineRunId": g["pipelineRunId"],
        "createdAt": g["createdAt"],
        "updatedAt": g["updatedAt"],
    });
    if g["availability"] == "public" {
        s["shareUrl"] = json!(format!("{}/view/{}", site_url.trim_end_matches('/'), g["id"].as_u64().unwrap_or(0)));
    }
    s
}

fn render(a: &Value) -> String {
    let mut lines = vec![format!(
        "#{} {}· {}{}",
        a["id"],
        a["title"].as_str().map(|t| format!("\u{201c}{t}\u{201d} ")).unwrap_or_default(),
        a["kind"].as_str().map(feature_label).unwrap_or_else(|| "asset".into()),
        a["engineLabel"].as_str().map(|e| format!(" · {e}")).unwrap_or_default()
    )];
    lines.push(format!("  status:   {}{}", a["status"].as_str().unwrap_or("?"), a["error"].as_str().map(|e| format!(" — {e}")).unwrap_or_default()));
    let tags: Vec<&str> = a["tags"].as_array().map(|t| t.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if !tags.is_empty() {
        lines.push(format!("  tags:     {}", tags.join(", ")));
    }
    lines.push(format!("  visible:  {}{}", a["availability"].as_str().unwrap_or("?"), a["shareUrl"].as_str().map(|u| format!(" ({u})")).unwrap_or_default()));
    let formats: Vec<&str> = a["files"].as_array().map(|f| f.iter().filter_map(|x| x["format"].as_str()).collect()).unwrap_or_default();
    if !formats.is_empty() {
        lines.push(format!("  files:    {}", formats.join(", ")));
    }
    if let Some(q) = a["queuePosition"].as_u64() {
        lines.push(format!("  queue:    {q}"));
    }
    lines.push(format!("  created:  {}", a["createdAt"].as_str().unwrap_or("")));
    lines.join("\n")
}

fn saved_lines(files: &[Value]) -> String {
    files.iter().map(|f| format!("Saved {}", f["path"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n")
}

fn succeeded(g: &Value) -> ZResult<()> {
    match g["status"].as_str() {
        Some("success") => Ok(()),
        Some("failed" | "cancelled") => Err(jobs::failed(g)),
        Some(s) => Err(ZettaError::new("GEN3D_NOT_READY", format!("#{} isn't finished yet ({s}).", g["id"])).hint(format!("Wait for it: `z3d zetta asset wait {}`.", g["id"]))),
        None => Err(ZettaError::new("INVALID_RESPONSE", "The asset had no status.")),
    }
}

// ── listing, waiting, downloading ─────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn list(client: &Client, page: Option<u32>, limit: Option<u32>, status: &[Status], kind: Option<AssetKind>, search: Option<&str>, visibility: Option<Visibility>, group_runs: bool, sort: Option<Sort>, oldest_first: bool, out: Out) -> ZResult<u8> {
    let page_number = page.unwrap_or(1);
    let mut req = Req::query(&[
        ("page", Some(page_number.to_string())),
        ("pageSize", Some(limit.unwrap_or(24).to_string())),
        ("feature", kind.map(|k| k.code().to_string())),
        ("search", search.map(|s| s.trim().to_string())),
        ("availability", visibility.map(|v| if v == Visibility::Public { "public".to_string() } else { "private".to_string() })),
        ("groupRuns", group_runs.then(|| "true".to_string())),
        ("sortBy", sort.map(|s| if s == Sort::Updated { "updatedAt".to_string() } else { "createdAt".to_string() })),
        ("sortDir", Some(if oldest_first { "ASC" } else { "DESC" }.to_string())),
    ]);
    // Several statuses repeat the key (status=a&status=b): the server refuses `status[]=`.
    for s in status {
        let v = s.to_possible_value().map(|p| p.get_name().to_string()).unwrap_or_default();
        req.query.push(("status".into(), v));
    }
    let result = client.get_with("/3d/generations", req)?;
    let items: Vec<Value> = result["items"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|g| {
                    let mut s = summarize(g, &client.profile.site_url);
                    let group = &g["runGroup"];
                    if let Some(run) = group["runId"].as_u64() {
                        let members: Vec<Value> = group["members"].as_array().map(|m| m.iter().map(|x| x["id"].clone()).collect()).unwrap_or_default();
                        s["run"] = json!({ "id": run, "pipelineId": group["pipelineId"], "pipeline": group["pipelineTitle"], "count": group["count"], "members": members });
                    }
                    s
                })
                .collect()
        })
        .unwrap_or_default();
    let total = result["total"].as_u64().unwrap_or(0);
    let size = result["pageSize"].as_u64().unwrap_or(24).max(1);
    let shown = result["page"].as_u64().unwrap_or(page_number as u64);
    let value = json!({ "items": items, "total": total, "page": shown, "pageSize": size, "hasMore": shown * size < total });
    out.result(&value, || {
        let mut lines: Vec<String> = items
            .iter()
            .map(|a| {
                format!(
                    "#{:<7} {:<10} {:<18} {:<12} {}  {}",
                    a["id"],
                    a["status"].as_str().unwrap_or(""),
                    a["kind"].as_str().map(feature_label).unwrap_or_default(),
                    a["engineLabel"].as_str().unwrap_or(""),
                    a["createdAt"].as_str().and_then(|c| c.get(..16)).unwrap_or("").replace('T', " "),
                    a["title"].as_str().unwrap_or("")
                )
            })
            .collect();
        lines.push(format!("{total} item(s){}", if value["hasMore"] == true { format!(" · next page: --page {}", shown + 1) } else { String::new() }));
        lines.join("\n")
    });
    Ok(exit::OK)
}

fn wait(client: &Client, id: u64, timeout: Option<&str>, folder: Option<PathBuf>, download: bool, formats: &[String], out: Out) -> ZResult<u8> {
    // Without --timeout it waits as long as the job takes (agents: pass --timeout).
    let limit = match timeout {
        Some(t) => jobs::parse_duration(t)?,
        None => Duration::from_secs(24 * 3600),
    };
    let mut last = String::new();
    let detail = jobs::wait(client, id, limit, |d| {
        let status = d["generation"]["status"].as_str().unwrap_or("").to_string();
        if status != last {
            let queue = d["queuePosition"].as_u64().map(|q| format!(" (queue position {q})")).unwrap_or_default();
            out.note(&format!("#{id}: {status}{queue}"));
            last = status;
        }
    })?;
    let generation = &detail["generation"];
    let mut value = summarize(generation, &client.profile.site_url);
    let target = folder.or_else(|| download.then(|| PathBuf::from(".")));
    if let Some(dir) = target {
        let dir = require_dir(Some(&dir))?;
        value["saved"] = Value::Array(download_files(client, generation, &dir, formats, false, false)?);
    }
    out.result(&value, || {
        let mut text = render(&value);
        for f in value["saved"].as_array().into_iter().flatten() {
            text.push_str(&format!("\n  saved:    {}", f["path"].as_str().unwrap_or("")));
        }
        text
    });
    Ok(exit::OK)
}

/// Downloads an item's chosen result files into `dir` (new names get -2, -3 … unless `overwrite`).
pub fn download_files(client: &Client, generation: &Value, dir: &Path, formats: &[String], primary: bool, overwrite: bool) -> ZResult<Vec<Value>> {
    let id = generation["id"].as_u64().ok_or_else(|| ZettaError::new("INVALID_RESPONSE", "The item had no id."))?;
    let files = jobs::select_files(generation, formats, primary);
    if files.is_empty() {
        let have: Vec<String> = generation["result"]["files"].as_array().map(|a| a.iter().map(jobs::file_format).collect()).unwrap_or_default();
        return Err(ZettaError::new("NOT_FOUND", format!("#{id} has no {} files (it has: {}).", if formats.is_empty() { "result".to_string() } else { formats.join(", ") }, if have.is_empty() { "nothing".into() } else { have.join(", ") })));
    }
    let mut done = Vec::new();
    for file in &files {
        let key = file["key"].as_str().unwrap_or_default();
        let url = jobs::download_link(client, id, Some(key))?;
        let path = target_path(dir, &jobs::local_name(generation, file), overwrite);
        let bytes = client.download(&url, &path)?;
        done.push(json!({ "key": key, "format": jobs::file_format(file), "path": path.display().to_string(), "bytes": bytes }));
    }
    Ok(done)
}

fn update(client: &Client, id: u64, body: Value, out: Out) -> ZResult<u8> {
    let r = client.patch(&format!("/3d/generations/{id}"), Req::body(body.clone()))?;
    let g = if r["generation"].is_object() { &r["generation"] } else { &r };
    let value = summarize(g, &client.profile.site_url);
    out.result(&value, || {
        if body["availability"] == "public" {
            format!("#{id} is public: {}", value["shareUrl"].as_str().unwrap_or(""))
        } else if body["availability"] == "private" {
            format!("#{id} is private.")
        } else {
            render(&value)
        }
    });
    Ok(exit::OK)
}

fn delete(client: &Client, ids: &[u64], yes: bool, out: Out) -> ZResult<u8> {
    let mut unique: Vec<u64> = Vec::new();
    for id in ids {
        if !unique.contains(id) {
            unique.push(*id);
        }
    }
    let refs: Vec<String> = unique.iter().map(|i| format!("#{i}")).collect();
    confirm(yes, &format!("Delete {} asset(s) ({})?", unique.len(), refs.join(", ")), "Cancelled; nothing was deleted.")?;
    let mut deleted = Vec::new();
    let mut failed = Vec::new();
    for id in &unique {
        match client.delete(&format!("/3d/generations/{id}")) {
            Ok(_) => deleted.push(*id),
            Err(e) => failed.push(json!({ "id": id, "error": e.message })),
        }
    }
    let value = json!({ "deleted": deleted, "failed": failed });
    out.result(&value, || {
        let mut lines = Vec::new();
        if !deleted.is_empty() {
            lines.push(format!("Deleted {}.", deleted.iter().map(|i| format!("#{i}")).collect::<Vec<_>>().join(", ")));
        }
        for f in &failed {
            lines.push(format!("Couldn't delete #{}: {}", f["id"], f["error"].as_str().unwrap_or("")));
        }
        lines.join("\n")
    });
    Ok(if failed.is_empty() { exit::OK } else { exit::ERROR })
}

// ── importing and replacing ───────────────────────────────────────────────

/// Model formats the library imports, most complete first (the one picked among several).
const MODEL_FORMATS: [&str; 17] = ["glb", "gltf", "fbx", "obj", "stl", "ply", "dae", "3ds", "3mf", "amf", "usdz", "usd", "usda", "usdc", "wrl", "lwo", "kmz"];
const FORMAT_HINT: &str = "GLB, glTF, FBX, OBJ, STL, PLY, DAE, 3DS, 3MF, AMF, USD/USDA/USDC/USDZ, VRML (.wrl), LWO, KMZ, or a .zip of a model and its textures";

fn extension_of(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    base.rfind('.').map(|d| base[d + 1..].to_ascii_lowercase()).unwrap_or_default()
}

/// The model among several file names: the most complete format wins.
pub fn pick_main_model(names: &[String]) -> Option<String> {
    names.iter().filter(|n| MODEL_FORMATS.contains(&extension_of(n).as_str())).min_by_key(|n| MODEL_FORMATS.iter().position(|f| *f == extension_of(n)).unwrap_or(99)).cloned()
}

/// The content type and extension an upload ticket is asked for.
fn model_upload_type(extension: &str) -> ZResult<(&'static str, Option<String>)> {
    let ext = extension.trim_start_matches('.').to_ascii_lowercase();
    if ext == "glb" {
        return Ok(("model/gltf-binary", None));
    }
    if ext == "zip" || (MODEL_FORMATS.contains(&ext.as_str()) && ext != "glb") {
        return Ok(("application/octet-stream", Some(ext)));
    }
    Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!(".{} isn't a model format the library imports. Import one of: {FORMAT_HINT}.", if ext.is_empty() { "?" } else { &ext })))
}

fn walk(dir: &Path, root: &Path, out: &mut Vec<(PathBuf, String)>) -> ZResult<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        // Hidden files and the metadata macOS adds aren't part of a model.
        if name.starts_with('.') || name == "__MACOSX" {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk(&path, root, out)?;
        } else if path.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path).components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/");
            out.push((path, rel));
        }
    }
    Ok(())
}

fn zip_names(path: &Path) -> ZResult<Vec<String>> {
    let file = std::fs::File::open(path)?;
    let archive = zip::ZipArchive::new(file).map_err(|_| ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{} isn't a zip file that can be read.", path.display())))?;
    Ok(archive
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .filter(|n| !n.ends_with('/') && !n.contains("__MACOSX/") && !n.rsplit('/').next().unwrap_or("").starts_with("._"))
        .collect())
}

/// A model ready to upload: one file as it is, or several as one zip.
pub struct PreparedModel {
    pub bytes: Vec<u8>,
    pub extension: String,
    pub main: String,
    pub title: String,
    pub files: usize,
    pub zipped: bool,
}

pub fn prepare_import(paths: &[PathBuf]) -> ZResult<PreparedModel> {
    if paths.is_empty() {
        return Err(ZettaError::usage("Give a model file, several files, or a folder."));
    }
    let mut chosen: Vec<(PathBuf, String)> = Vec::new();
    for path in paths {
        if !path.exists() {
            return Err(ZettaError::new("FILE_NOT_FOUND", format!("No such file or folder: {}", path.display())));
        }
        if path.is_dir() {
            let before = chosen.len();
            walk(path, path, &mut chosen)?;
            if chosen.len() == before {
                return Err(ZettaError::usage(format!("{} is empty.", path.display())));
            }
        } else {
            chosen.push((path.clone(), path.file_name().and_then(|n| n.to_str()).unwrap_or("model").to_string()));
        }
    }
    let mut names = Vec::new();
    for (full, name) in &chosen {
        if extension_of(name) == "zip" {
            names.extend(zip_names(full)?.into_iter().map(|n| n.rsplit('/').next().unwrap_or(&n).to_string()));
        } else {
            names.push(name.rsplit('/').next().unwrap_or(name).to_string());
        }
    }
    let main = pick_main_model(&names).ok_or_else(|| ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("That isn't a 3D model the library can import. Import one of: {FORMAT_HINT}.")))?;
    let title = main.rfind('.').map_or(main.clone(), |d| main[..d].to_string());
    if paths.len() == 1 && chosen.len() == 1 && !paths[0].is_dir() {
        let (full, name) = &chosen[0];
        let extension = extension_of(name);
        model_upload_type(&extension)?;
        let bytes = std::fs::read(full)?;
        if extension == "glb" && !bytes.starts_with(b"glTF") {
            return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{name} isn't a GLB file.")));
        }
        check_size(name, bytes.len() as u64)?;
        return Ok(PreparedModel { bytes, extension, main, title, files: 1, zipped: false });
    }
    let mut seen: Vec<String> = Vec::new();
    for (_, name) in &chosen {
        let key = name.to_ascii_lowercase();
        if seen.contains(&key) {
            return Err(ZettaError::usage(format!("Two of the files are both called {name}; rename one, or import their folder instead.")));
        }
        seen.push(key);
    }
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        for (full, name) in &chosen {
            let stored = ["png", "jpg", "jpeg", "webp", "gif", "ktx2", "zip", "glb", "usdz", "kmz", "3mf"].contains(&extension_of(name).as_str());
            let options = zip::write::SimpleFileOptions::default().compression_method(if stored { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated });
            writer.start_file(name.as_str(), options).map_err(|e| ZettaError::new("IO_ERROR", format!("Couldn't pack {name}: {e}")))?;
            writer.write_all(&std::fs::read(full)?)?;
        }
        writer.finish().map_err(|e| ZettaError::new("IO_ERROR", format!("Couldn't pack the files: {e}")))?;
    }
    let bytes = buffer.into_inner();
    check_size(&format!("{title}.zip"), bytes.len() as u64)?;
    Ok(PreparedModel { bytes, extension: "zip".into(), main, title, files: chosen.len(), zipped: true })
}

fn check_size(label: &str, bytes: u64) -> ZResult<()> {
    if bytes > MODEL_MAX_BYTES {
        return Err(ZettaError::new("FILE_TOO_LARGE", format!("{label} is {} MB; the limit is 512 MB.", bytes / 1_048_576)).details(json!({ "bytes": bytes, "limit": MODEL_MAX_BYTES })));
    }
    Ok(())
}

/// Uploads a prepared model and registers it as a library item (free); returns the item.
pub fn import_prepared(client: &Client, prepared: &PreparedModel, title: Option<&str>, source: Option<u64>, rigged: bool) -> ZResult<Value> {
    let (content_type, extension) = model_upload_type(&prepared.extension)?;
    let uploaded = uploads::upload(client, &prepared.bytes, content_type, extension.as_deref())?;
    let title = title.unwrap_or(&prepared.title).trim().chars().take(120).collect::<String>();
    let mut body = json!({ "key": uploaded.key, "bytes": uploaded.bytes, "feature": if rigged { "autoRigging" } else { "upload" } });
    if !title.is_empty() {
        body["title"] = json!(title);
    }
    if let Some(s) = source {
        body["sourcePostId"] = json!(s);
    }
    let r = client.post("/3d/uploads/post", Req::body(body).once())?;
    Ok(r["generation"].clone())
}

fn import(client: &Client, files: &[PathBuf], title: Option<&str>, source: Option<u64>, rigged: bool, out: Out) -> ZResult<u8> {
    if rigged && source.is_none() {
        return Err(ZettaError::usage("--rigged needs --source <id>: the asset the rig was made from."));
    }
    let prepared = prepare_import(files)?;
    let label = if prepared.zipped { format!("{}.zip", prepared.title) } else { prepared.main.clone() };
    out.note(&format!("Uploading {label} ({} KB)...", prepared.bytes.len() / 1024));
    let generation = import_prepared(client, &prepared, title, source, rigged)?;
    let mut value = summarize(&generation, &client.profile.site_url);
    value["imported"] = json!({ "model": prepared.main, "format": prepared.extension, "files": prepared.files, "zipped": prepared.zipped, "bytes": prepared.bytes.len() });
    out.result(&value, || {
        format!(
            "Imported {}{} ({} KB) as #{}.",
            prepared.main,
            if prepared.zipped { format!(" with {} other file(s), as one zip", prepared.files - 1) } else { String::new() },
            prepared.bytes.len() / 1024,
            value["id"]
        )
    });
    Ok(exit::OK)
}

fn model_file_format(head: &[u8]) -> Option<StoredFormat> {
    let text: String = head.iter().take(64).map(|b| *b as char).collect();
    if text.starts_with("glTF") {
        Some(StoredFormat::Glb)
    } else if text.starts_with("Kaydara FBX Binary") || text.trim_start().starts_with(';') && text.contains("FBX") {
        Some(StoredFormat::Fbx)
    } else {
        None
    }
}

/// Saves bytes over an item's stored GLB or FBX (`part` from 1); returns (format, key).
pub fn replace(client: &Client, id: u64, bytes: &[u8], label: &str, part: Option<u32>, format: Option<StoredFormat>, expected_key: Option<&str>) -> ZResult<(String, String)> {
    let detected = model_file_format(&bytes[..bytes.len().min(64)]).ok_or_else(|| ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{label} isn't a GLB or FBX file.")))?;
    let format = format.unwrap_or(detected);
    if format != detected {
        return Err(ZettaError::usage(format!("{label} is {}, not {}.", if detected == StoredFormat::Fbx { "an FBX" } else { "a GLB" }, if format == StoredFormat::Fbx { "an FBX" } else { "a GLB" })));
    }
    if part.is_some() && format == StoredFormat::Fbx {
        return Err(ZettaError::usage("Parts are saved as GLBs; --part can't go with an FBX."));
    }
    if part == Some(0) {
        return Err(ZettaError::usage("Parts count from 1."));
    }
    check_size(label, bytes.len() as u64)?;
    let mut body = json!({ "format": if format == StoredFormat::Fbx { "fbx" } else { "glb" } });
    if let Some(p) = part {
        body["part"] = json!(p - 1);
    }
    let ticket_for = || -> ZResult<Value> {
        let ticket = client.post(&format!("/3d/generations/{id}/result-upload"), Req::body(body.clone()).once())?;
        if let Some(expected) = expected_key
            && ticket["key"].as_str() != Some(expected)
        {
            return Err(ZettaError { code: "CONFLICT".into(), message: format!("#{id} couldn't be saved: the server offered a different file than expected. Nothing was written."), status: 409, details: json!({ "expected": expected, "offered": ticket["key"] }), hint: None });
        }
        Ok(ticket)
    };
    let mut ticket = ticket_for()?;
    match uploads::send(client, &ticket, bytes) {
        Err(e) if e.code == "UPLOAD_TICKET_EXPIRED" => {
            ticket = ticket_for()?;
            uploads::send(client, &ticket, bytes)?;
        }
        other => other?,
    }
    Ok((if format == StoredFormat::Fbx { "fbx" } else { "glb" }.to_string(), ticket["key"].as_str().unwrap_or("").to_string()))
}

// ── AI looks (tags, rig check) ────────────────────────────────────────────

/// The AI routes take frames of at most 4 MiB of base64 each.
const MAX_FRAME_BASE64: usize = 4 * 1024 * 1024;

fn frames_for(client: &Client, id: u64, files: &[PathBuf]) -> ZResult<Vec<Value>> {
    if !files.is_empty() {
        if files.len() > 4 {
            return Err(ZettaError::usage("Give at most 4 --frame pictures."));
        }
        return files
            .iter()
            .map(|f| {
                let inline = super::images::inline_picture(f)?;
                if inline["data"].as_str().map_or(0, str::len) > MAX_FRAME_BASE64 {
                    return Err(ZettaError::new("FILE_TOO_LARGE", format!("{} is too large to look at; each picture must be under 3 MB.", f.display())));
                }
                Ok(json!({ "data": inline["data"], "mediaType": inline["contentType"] }))
            })
            .collect();
    }
    let detail = jobs::get(client, id)?;
    let url = detail["generation"]["thumbnailURL"].as_str().ok_or_else(|| ZettaError::usage(format!("#{id} has no thumbnail to look at. Render 1–4 pictures of the model and pass them with --frame.")))?;
    let bytes = fetch_bytes(client, url).map_err(|_| ZettaError::usage(format!("Couldn't fetch #{id}'s thumbnail. Pass pictures with --frame instead.")))?;
    let kind = uploads::detect(&bytes[..bytes.len().min(64)], "");
    let data = base64_encode(&bytes);
    if data.len() > MAX_FRAME_BASE64 {
        return Err(ZettaError::usage(format!("#{id}'s thumbnail is too large to send. Pass 1–4 smaller pictures with --frame.")));
    }
    Ok(vec![json!({ "data": data, "mediaType": kind.map_or("image/png", |k| k.content_type()) })])
}

// ── GLB reading and writing ───────────────────────────────────────────────

/// A GLB's JSON and binary chunk.
pub struct Glb {
    pub json: Value,
    pub bin: Vec<u8>,
}

/// Reads a GLB; `geometry: false` reads it for materials and textures only (compressed meshes are fine).
pub fn parse_glb(data: &[u8], geometry: bool) -> ZResult<Glb> {
    if data.len() < 20 || &data[0..4] != b"glTF" {
        return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", "Not a GLB file."));
    }
    let mut offset = 12;
    let mut json: Option<Value> = None;
    let mut bin = Vec::new();
    while offset + 8 <= data.len() {
        let length = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
        let kind = u32::from_le_bytes(data[offset + 4..offset + 8].try_into().unwrap());
        let end = (offset + 8 + length).min(data.len());
        let chunk = &data[offset + 8..end];
        if kind == 0x4E4F534A {
            json = Some(serde_json::from_slice(chunk).map_err(|_| ZettaError::new("UNSUPPORTED_FILE_TYPE", "The GLB's JSON couldn't be read."))?);
        } else if kind == 0x004E4942 {
            bin = chunk.to_vec();
        }
        offset += 8 + length;
    }
    let json = json.ok_or_else(|| ZettaError::new("UNSUPPORTED_FILE_TYPE", "The GLB has no JSON chunk."))?;
    let compressed: Vec<String> = json["extensionsRequired"].as_array().map(|a| a.iter().filter_map(Value::as_str).filter(|e| { let l = e.to_ascii_lowercase(); l.contains("draco") || l.contains("meshopt") || l.contains("quantization") }).map(str::to_string).collect()).unwrap_or_default();
    if !compressed.is_empty() && geometry {
        return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("This model uses compressed geometry ({}), which local export can't read. Convert it on the server with `z3d zetta refine convert`.", compressed.join(", "))));
    }
    Ok(Glb { json, bin })
}

/// A GLB from its JSON and binary chunk (each padded to 4 bytes).
pub fn write_glb(json: &Value, bin: &[u8]) -> Vec<u8> {
    let mut text = json.to_string().into_bytes();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let mut bin = bin.to_vec();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + text.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    out.extend_from_slice(&text);
    if !bin.is_empty() {
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E4942u32.to_le_bytes());
        out.extend_from_slice(&bin);
    }
    out
}

fn read_accessor(glb: &Glb, index: usize) -> ZResult<(Vec<f64>, usize, usize)> {
    let accessor = &glb.json["accessors"][index];
    if accessor.is_null() {
        return Err(ZettaError::new("INVALID_INPUT", format!("Accessor {index} is missing.")));
    }
    let size = match accessor["type"].as_str().unwrap_or("SCALAR") {
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        "MAT4" => 16,
        _ => 1,
    };
    let count = accessor["count"].as_u64().unwrap_or(0) as usize;
    let mut values = vec![0.0; count * size];
    let Some(view_index) = accessor["bufferView"].as_u64() else { return Ok((values, size, count)) };
    let view = &glb.json["bufferViews"][view_index as usize];
    let component = accessor["componentType"].as_u64().unwrap_or(5126);
    let normalized = accessor["normalized"].as_bool().unwrap_or(false);
    let component_bytes = match component {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        _ => 4,
    };
    let stride = view["byteStride"].as_u64().map_or(component_bytes * size, |s| s as usize);
    let base = view["byteOffset"].as_u64().unwrap_or(0) as usize + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
    let bin = &glb.bin;
    for i in 0..count {
        for c in 0..size {
            let at = base + i * stride + c * component_bytes;
            if at + component_bytes > bin.len() {
                return Err(ZettaError::new("INVALID_INPUT", "The GLB's data is shorter than its accessors say."));
            }
            let b = &bin[at..at + component_bytes];
            let value = match component {
                5126 => f32::from_le_bytes(b.try_into().unwrap()) as f64,
                5125 => u32::from_le_bytes(b.try_into().unwrap()) as f64,
                5123 => {
                    let v = u16::from_le_bytes(b.try_into().unwrap()) as f64;
                    if normalized { v / 65535.0 } else { v }
                }
                5122 => {
                    let v = i16::from_le_bytes(b.try_into().unwrap()) as f64;
                    if normalized { (v / 32767.0).max(-1.0) } else { v }
                }
                5121 => {
                    let v = b[0] as f64;
                    if normalized { v / 255.0 } else { v }
                }
                5120 => {
                    let v = b[0] as i8 as f64;
                    if normalized { (v / 127.0).max(-1.0) } else { v }
                }
                _ => 0.0,
            };
            values[i * size + c] = value;
        }
    }
    Ok((values, size, count))
}

type Mat4 = [f64; 16];
const IDENTITY: Mat4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

fn multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0; 16];
    for col in 0..4 {
        for row in 0..4 {
            for k in 0..4 {
                out[col * 4 + row] += a[k * 4 + row] * b[col * 4 + k];
            }
        }
    }
    out
}

fn num_array(v: &Value, n: usize, default: &[f64]) -> Vec<f64> {
    match v.as_array() {
        Some(a) if a.len() == n => a.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect(),
        _ => default.to_vec(),
    }
}

fn local_matrix(node: &Value) -> Mat4 {
    if let Some(m) = node["matrix"].as_array().filter(|m| m.len() == 16) {
        let mut out = [0.0; 16];
        for (i, v) in m.iter().enumerate() {
            out[i] = v.as_f64().unwrap_or(0.0);
        }
        return out;
    }
    let t = num_array(&node["translation"], 3, &[0.0, 0.0, 0.0]);
    let q = num_array(&node["rotation"], 4, &[0.0, 0.0, 0.0, 1.0]);
    let s = num_array(&node["scale"], 3, &[1.0, 1.0, 1.0]);
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
        2.0 * (x * y - z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + x * w),
        2.0 * (x * z + y * w),
        2.0 * (y * z - x * w),
        1.0 - 2.0 * (x * x + y * y),
    ];
    [r[0] * s[0], r[1] * s[0], r[2] * s[0], 0.0, r[3] * s[1], r[4] * s[1], r[5] * s[1], 0.0, r[6] * s[2], r[7] * s[2], r[8] * s[2], 0.0, t[0], t[1], t[2], 1.0]
}

/// One triangle primitive with its world transform applied.
pub struct MeshPart {
    pub name: String,
    pub material: Option<usize>,
    pub positions: Vec<f64>,
    pub normals: Option<Vec<f64>>,
    pub uvs: Option<Vec<f64>>,
    pub triangles: Vec<usize>,
}

/// Every triangle primitive in the default scene, with world transforms applied.
pub fn collect_parts(glb: &Glb) -> ZResult<Vec<MeshPart>> {
    let mut parts = Vec::new();
    let nodes = glb.json["nodes"].as_array().cloned().unwrap_or_default();
    let scene = glb.json["scene"].as_u64().unwrap_or(0) as usize;
    let roots: Vec<usize> = match glb.json["scenes"][scene]["nodes"].as_array() {
        Some(r) => r.iter().filter_map(|n| n.as_u64().map(|n| n as usize)).collect(),
        None => (0..nodes.len()).collect(),
    };
    let mut stack: Vec<(usize, Mat4, usize)> = roots.into_iter().rev().map(|r| (r, IDENTITY, 0)).collect();
    while let Some((index, parent, depth)) = stack.pop() {
        let Some(node) = nodes.get(index) else { continue };
        if depth > 64 {
            continue;
        }
        let world = multiply(&parent, &local_matrix(node));
        if let Some(mesh_index) = node["mesh"].as_u64() {
            let mesh = &glb.json["meshes"][mesh_index as usize];
            let primitives = mesh["primitives"].as_array().cloned().unwrap_or_default();
            for (p, primitive) in primitives.iter().enumerate() {
                if primitive["mode"].as_u64().is_some_and(|m| m != 4) {
                    continue;
                }
                let Some(position) = primitive["attributes"]["POSITION"].as_u64() else { continue };
                let (pos, _, count) = read_accessor(glb, position as usize)?;
                let normal = match primitive["attributes"]["NORMAL"].as_u64() {
                    Some(n) => Some(read_accessor(glb, n as usize)?.0),
                    None => None,
                };
                let uv = match primitive["attributes"]["TEXCOORD_0"].as_u64() {
                    Some(n) => Some(read_accessor(glb, n as usize)?.0),
                    None => None,
                };
                let mut positions = Vec::with_capacity(count * 3);
                let mut normals = normal.as_ref().map(|_| Vec::with_capacity(count * 3));
                for i in 0..count {
                    let (x, y, z) = (pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]);
                    positions.extend_from_slice(&[world[0] * x + world[4] * y + world[8] * z + world[12], world[1] * x + world[5] * y + world[9] * z + world[13], world[2] * x + world[6] * y + world[10] * z + world[14]]);
                    if let (Some(n), Some(out)) = (&normal, &mut normals) {
                        let (x, y, z) = (n[i * 3], n[i * 3 + 1], n[i * 3 + 2]);
                        let v = [world[0] * x + world[4] * y + world[8] * z, world[1] * x + world[5] * y + world[9] * z, world[2] * x + world[6] * y + world[10] * z];
                        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                        let len = if len == 0.0 { 1.0 } else { len };
                        out.extend_from_slice(&[v[0] / len, v[1] / len, v[2] / len]);
                    }
                }
                let triangles = match primitive["indices"].as_u64() {
                    Some(i) => read_accessor(glb, i as usize)?.0.into_iter().map(|v| v as usize).collect(),
                    None => (0..count).collect(),
                };
                let base = node["name"].as_str().or(mesh["name"].as_str()).map(str::to_string).unwrap_or_else(|| format!("mesh{mesh_index}"));
                parts.push(MeshPart { name: if primitives.len() > 1 { format!("{base}_{p}") } else { base }, material: primitive["material"].as_u64().map(|m| m as usize), positions, normals, uvs: uv, triangles });
            }
        }
        if let Some(children) = node["children"].as_array() {
            for child in children.iter().rev() {
                if let Some(c) = child.as_u64() {
                    stack.push((c as usize, world, depth + 1));
                }
            }
        }
    }
    Ok(parts)
}

fn clean_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    if s.is_empty() { "part".into() } else { s }
}

/// An embedded image's bytes and type.
fn image_bytes(glb: &Glb, image_index: usize) -> Option<(Vec<u8>, String)> {
    let image = &glb.json["images"][image_index];
    if image.is_null() {
        return None;
    }
    let bytes = if let Some(view) = image["bufferView"].as_u64() {
        let view = &glb.json["bufferViews"][view as usize];
        let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
        let end = (start + view["byteLength"].as_u64().unwrap_or(0) as usize).min(glb.bin.len());
        glb.bin.get(start..end)?.to_vec()
    } else {
        base64_decode(image["uri"].as_str().filter(|u| u.starts_with("data:"))?).ok()?
    };
    let mime = image["mimeType"].as_str().map(str::to_string).unwrap_or_else(|| uploads::detect(&bytes[..bytes.len().min(64)], "").map_or("image/png", |k| k.content_type()).to_string());
    Some((bytes, mime))
}

/// The glTF image a texture shows (its own source, or an extension's).
fn texture_source(json: &Value, texture: Option<u64>) -> Option<usize> {
    let texture = &json["textures"][texture? as usize];
    if let Some(s) = texture["source"].as_u64() {
        return Some(s as usize);
    }
    texture["extensions"].as_object()?.values().find_map(|e| e["source"].as_u64()).map(|s| s as usize)
}

/// GLB → `<base>.obj`, `<base>.mtl` and its embedded textures.
pub fn glb_to_obj(data: &[u8], base: &str) -> ZResult<Vec<(String, Vec<u8>)>> {
    let glb = parse_glb(data, true)?;
    let parts = collect_parts(&glb)?;
    if parts.is_empty() {
        return Err(ZettaError::new("INVALID_INPUT", "The model has no triangles to export."));
    }
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut texture_names: Vec<(u64, String)> = Vec::new();
    let mut mtl: Vec<String> = Vec::new();
    for (index, material) in glb.json["materials"].as_array().cloned().unwrap_or_default().iter().enumerate() {
        let c = num_array(&material["pbrMetallicRoughness"]["baseColorFactor"], 4, &[1.0, 1.0, 1.0, 1.0]);
        mtl.push(format!("newmtl material{index}"));
        mtl.push(format!("Kd {:.6} {:.6} {:.6}", c[0], c[1], c[2]));
        mtl.push(format!("d {:.6}", c[3]));
        mtl.push("illum 2".into());
        if let Some(texture) = material["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64() {
            let known = texture_names.iter().find(|(t, _)| *t == texture).map(|(_, n)| n.clone());
            let name = match known {
                Some(n) => Some(n),
                None => {
                    let image = &glb.json["images"][glb.json["textures"][texture as usize]["source"].as_u64().unwrap_or(u64::MAX) as usize];
                    match image["bufferView"].as_u64() {
                        Some(view) => {
                            let view = &glb.json["bufferViews"][view as usize];
                            let ext = match image["mimeType"].as_str() {
                                Some("image/jpeg") => "jpg",
                                Some("image/webp") => "webp",
                                _ => "png",
                            };
                            let name = format!("{base}_texture{}.{ext}", texture_names.len());
                            let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
                            let end = (start + view["byteLength"].as_u64().unwrap_or(0) as usize).min(glb.bin.len());
                            files.push((name.clone(), glb.bin[start.min(end)..end].to_vec()));
                            texture_names.push((texture, name.clone()));
                            Some(name)
                        }
                        None => None,
                    }
                }
            };
            if let Some(n) = name {
                mtl.push(format!("map_Kd {n}"));
            }
        }
        mtl.push(String::new());
    }
    let material_count = glb.json["materials"].as_array().map_or(0, Vec::len);
    let mut obj = vec![format!("mtllib {base}.mtl")];
    let (mut v_offset, mut t_offset, mut n_offset) = (1usize, 1usize, 1usize);
    for part in &parts {
        obj.push(format!("o {}", clean_name(&part.name)));
        for p in part.positions.chunks(3) {
            obj.push(format!("v {:.6} {:.6} {:.6}", p[0], p[1], p[2]));
        }
        if let Some(uvs) = &part.uvs {
            for t in uvs.chunks(2) {
                obj.push(format!("vt {:.6} {:.6}", t[0], 1.0 - t.get(1).copied().unwrap_or(0.0)));
            }
        }
        if let Some(normals) = &part.normals {
            for n in normals.chunks(3) {
                obj.push(format!("vn {:.6} {:.6} {:.6}", n[0], n[1], n[2]));
            }
        }
        if let Some(m) = part.material.filter(|m| *m < material_count) {
            obj.push(format!("usemtl material{m}"));
        }
        let reference = |i: usize| {
            let v = i + v_offset;
            match (part.uvs.is_some(), part.normals.is_some()) {
                (true, true) => format!("{v}/{}/{}", i + t_offset, i + n_offset),
                (true, false) => format!("{v}/{}", i + t_offset),
                (false, true) => format!("{v}//{}", i + n_offset),
                (false, false) => format!("{v}"),
            }
        };
        for t in part.triangles.chunks(3).filter(|t| t.len() == 3) {
            obj.push(format!("f {} {} {}", reference(t[0]), reference(t[1]), reference(t[2])));
        }
        let count = part.positions.len() / 3;
        v_offset += count;
        if part.uvs.is_some() {
            t_offset += count;
        }
        if part.normals.is_some() {
            n_offset += count;
        }
    }
    let mut out = vec![(format!("{base}.obj"), format!("{}\n", obj.join("\n")).into_bytes()), (format!("{base}.mtl"), mtl.join("\n").into_bytes())];
    out.extend(files);
    Ok(out)
}

/// GLB → binary STL (geometry only, metres as stored).
pub fn glb_to_stl(data: &[u8], base: &str) -> ZResult<Vec<(String, Vec<u8>)>> {
    let parts = collect_parts(&parse_glb(data, true)?)?;
    let triangles: usize = parts.iter().map(|p| p.triangles.len() / 3).sum();
    if triangles == 0 {
        return Err(ZettaError::new("INVALID_INPUT", "The model has no triangles to export."));
    }
    let mut out = Vec::with_capacity(84 + triangles * 50);
    let mut header = format!("{:<80}", "Exported by Zetta 3D").into_bytes();
    header.truncate(80);
    out.extend_from_slice(&header);
    out.extend_from_slice(&(triangles as u32).to_le_bytes());
    for part in &parts {
        let p = &part.positions;
        for t in part.triangles.chunks(3).filter(|t| t.len() == 3) {
            let (a, b, c) = (t[0] * 3, t[1] * 3, t[2] * 3);
            let u = [p[b] - p[a], p[b + 1] - p[a + 1], p[b + 2] - p[a + 2]];
            let v = [p[c] - p[a], p[c + 1] - p[a + 1], p[c + 2] - p[a + 2]];
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let len = if len == 0.0 { 1.0 } else { len };
            for value in [n[0] / len, n[1] / len, n[2] / len, p[a], p[a + 1], p[a + 2], p[b], p[b + 1], p[b + 2], p[c], p[c + 1], p[c + 2]] {
                out.extend_from_slice(&(value as f32).to_le_bytes());
            }
            out.extend_from_slice(&[0, 0]);
        }
    }
    Ok(vec![(format!("{base}.stl"), out)])
}

/// The GLB of a library item (its primary GLB, or one part of a segmented item), with its key.
fn fetch_item_glb(client: &Client, id: u64, part: Option<u32>) -> ZResult<(Vec<u8>, String, bool)> {
    let detail = jobs::get(client, id)?;
    let generation = &detail["generation"];
    succeeded(generation)?;
    let segmented = generation["selectedFeature"].as_str().is_some_and(|f| SEGMENTED_FEATURES.contains(&f));
    let file = if segmented {
        let mut parts: Vec<Value> = generation["result"]["files"].as_array().cloned().unwrap_or_default().into_iter().filter(|f| jobs::file_format(f) == "glb").collect();
        let number = |f: &Value| -> i64 {
            let key = f["key"].as_str().unwrap_or("");
            let stem = key.strip_suffix(".glb").or_else(|| key.strip_suffix(".GLB")).unwrap_or(key);
            stem.rsplit('-').next().and_then(|n| n.parse().ok()).unwrap_or(-1)
        };
        parts.sort_by_key(number);
        let Some(p) = part else { return Err(ZettaError::usage(format!("#{id} is in {} parts; say which with --part (1–{}).", parts.len(), parts.len()))) };
        parts.get(p.max(1) as usize - 1).cloned().ok_or_else(|| ZettaError::usage(format!("#{id} has no part {p}; it has {}.", parts.len())))?
    } else {
        if part.is_some() {
            return Err(ZettaError::usage(format!("#{id} is one model, not parts; leave out --part.")));
        }
        jobs::select_files(generation, &["glb".to_string()], true).into_iter().next().ok_or_else(|| {
            let has: Vec<String> = generation["result"]["files"].as_array().map(|a| a.iter().map(jobs::file_format).collect()).unwrap_or_default();
            ZettaError::usage(format!("#{id} has no GLB (it has: {}). Try `z3d zetta refine convert {id}`.", if has.is_empty() { "nothing".into() } else { has.join(", ") }))
        })?
    };
    let key = file["key"].as_str().unwrap_or("").to_string();
    let url = jobs::download_link(client, id, Some(&key))?;
    Ok((fetch_bytes(client, &url)?, key, segmented))
}

fn export(client: &Client, source: &str, format: ExportFormat, folder: Option<&Path>, out: Out) -> ZResult<u8> {
    let (data, base) = if let Ok(id) = source.parse::<u64>() {
        out.note(&format!("Fetching #{id}..."));
        let (data, key, _) = fetch_item_glb(client, id, None)?;
        let name = key.rsplit('/').next().unwrap_or("model");
        let name = name.strip_suffix(".glb").or_else(|| name.strip_suffix(".GLB")).unwrap_or(name).to_string();
        (data, format!("{id}-{name}"))
    } else {
        let path = Path::new(source);
        let data = std::fs::read(path).map_err(|e| ZettaError::new("FILE_NOT_FOUND", format!("Couldn't read {source}: {e}")))?;
        let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("model");
        (data, stem.strip_suffix(".glb").or_else(|| stem.strip_suffix(".GLB")).unwrap_or(stem).to_string())
    };
    let files = match format {
        ExportFormat::Obj => glb_to_obj(&data, &base)?,
        ExportFormat::Stl => glb_to_stl(&data, &base)?,
    };
    let dir = require_dir(folder)?;
    let mut saved = Vec::new();
    for (name, bytes) in files {
        let path = target_path(&dir, &name, true);
        std::fs::write(&path, &bytes)?;
        saved.push(json!({ "path": path.display().to_string(), "bytes": bytes.len() }));
    }
    let value = json!({ "format": if format == ExportFormat::Obj { "obj" } else { "stl" }, "files": saved });
    out.result(&value, || saved_lines(&saved));
    Ok(exit::OK)
}

// ── texture maps ──────────────────────────────────────────────────────────

/// One generated map for one material: (material, map, bytes, content type).
pub type MapEdit = (usize, TextureMap, Vec<u8>, String);

/// A base-colour picture the maps are made from, and the materials sharing it.
struct TextureSource {
    label: String,
    materials: Vec<usize>,
    bytes: Vec<u8>,
    mime: String,
}

/// The picture the Studio sends for a texture: its own bytes, or, for a PNG over 1024 px, a
/// 1024×1024 copy (the map is still asked for at the source's full size).
fn texture_picture(bytes: &[u8], mime: &str) -> ZResult<(Value, u32)> {
    if !["image/png", "image/jpeg", "image/webp"].contains(&mime) {
        return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("The base-colour texture is {mime}; maps can be made from PNG, JPEG or WebP textures only.")));
    }
    let (w, h) = uploads::image_size(bytes).unwrap_or((1024, 1024));
    let longest = w.max(h);
    let mut data = bytes.to_vec();
    if mime == "image/png" && longest > 1024 {
        let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map_err(|e| ZettaError::new("INVALID_IMAGE", format!("The base-colour texture couldn't be read: {e}")))?;
        let small = image::imageops::resize(&img.to_rgba8(), 1024, 1024, image::imageops::FilterType::Triangle);
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(small).write_to(&mut buf, image::ImageFormat::Png).map_err(|e| ZettaError::new("IO_ERROR", e.to_string()))?;
        data = buf.into_inner();
    }
    let b64 = base64_encode(&data);
    if b64.len() > 10_000_000 {
        return Err(ZettaError::new("FILE_TOO_LARGE", format!("The base-colour texture is {} MB, more than the image service takes (about 7 MB). Save it smaller and pass the picture itself.", data.len() / 1_048_576)));
    }
    Ok((json!({ "data": b64, "contentType": mime }), longest))
}

/// The base-colour textures of a GLB's materials (materials sharing a picture share an entry).
fn texture_sources(glb: &Glb, material: Option<&str>) -> ZResult<Vec<TextureSource>> {
    let materials = glb.json["materials"].as_array().cloned().unwrap_or_default();
    let mut chosen: Vec<(usize, String)> = materials.iter().enumerate().map(|(i, m)| (i, m["name"].as_str().map(str::to_string).unwrap_or_else(|| format!("material{i}")))).collect();
    if let Some(wanted) = material {
        let w = wanted.trim();
        chosen.retain(|(i, name)| if let Ok(n) = w.parse::<usize>() { *i == n } else { name.eq_ignore_ascii_case(w) });
        if chosen.is_empty() {
            let all: Vec<String> = materials.iter().enumerate().map(|(i, m)| format!("{i} {}", m["name"].as_str().unwrap_or(&format!("material{i}")))).collect();
            return Err(ZettaError::usage(format!("There's no material \"{w}\". Materials: {}.", if all.is_empty() { "none".into() } else { all.join(", ") })));
        }
    }
    let mut sources: Vec<(usize, TextureSource)> = Vec::new();
    for (index, name) in chosen {
        let Some(image) = texture_source(&glb.json, materials[index]["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64()) else { continue };
        if let Some((_, known)) = sources.iter_mut().find(|(i, _)| *i == image) {
            known.materials.push(index);
            known.label.push_str(&format!("+{name}"));
            continue;
        }
        let Some((bytes, mime)) = image_bytes(glb, image) else { continue };
        sources.push((image, TextureSource { label: name, materials: vec![index], bytes, mime }));
    }
    if sources.is_empty() {
        return Err(ZettaError::usage("The model has no base-colour texture to make maps from. Texture it first (`z3d zetta refine texture`), or pass a picture."));
    }
    Ok(sources.into_iter().map(|(_, s)| s).collect())
}

fn file_safe(text: &str) -> String {
    let s: String = text.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    let s = s.trim_matches('_').chars().take(60).collect::<String>();
    if s.is_empty() { "material".into() } else { s }
}

#[allow(clippy::too_many_arguments)]
fn texture_map(client: &Client, source: &str, maps: &[TextureMap], material: Option<&str>, part: Option<u32>, folder: Option<&Path>, apply: bool, out: Out) -> ZResult<u8> {
    let mut unique: Vec<TextureMap> = Vec::new();
    for m in maps {
        if !unique.contains(m) {
            unique.push(*m);
        }
    }
    // The model (an item's GLB or a local one), or just a picture.
    let mut glb_bytes: Option<Vec<u8>> = None;
    let mut target_item: Option<(u64, Option<u32>, String)> = None;
    let mut target_file: Option<PathBuf> = None;
    let mut picture: Option<(Vec<u8>, String)> = None;
    let stem;
    if let Ok(id) = source.parse::<u64>() {
        out.note(&format!("Fetching #{id}..."));
        let (bytes, key, segmented) = fetch_item_glb(client, id, part)?;
        stem = format!("{id}{}", if segmented { format!("-part{}", part.unwrap_or(1)) } else { String::new() });
        glb_bytes = Some(bytes);
        target_item = Some((id, if segmented { part } else { None }, key));
    } else {
        let path = Path::new(source);
        let bytes = std::fs::read(path).map_err(|e| ZettaError::new("FILE_NOT_FOUND", format!("Couldn't read {source}: {e}")))?;
        stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("texture").to_string();
        if part.is_some() {
            return Err(ZettaError::usage("--part is for segmented library assets."));
        }
        match uploads::detect(&bytes[..bytes.len().min(64)], source) {
            Some(uploads::FileKind::Glb) => {
                glb_bytes = Some(bytes);
                target_file = Some(path.to_path_buf());
            }
            Some(k) if k.is_image() => picture = Some((bytes, k.content_type().to_string())),
            _ => return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{source} isn't a GLB or a PNG, JPEG or WebP picture."))),
        }
    }
    if apply && glb_bytes.is_none() {
        return Err(ZettaError::usage("--apply needs a model (an asset id or a .glb); a picture has nothing to put the maps on."));
    }
    if material.is_some() && glb_bytes.is_none() {
        return Err(ZettaError::usage("--material is for a model, not a picture."));
    }
    let sources = match (&glb_bytes, picture) {
        (Some(bytes), _) => texture_sources(&parse_glb(bytes, false)?, material)?,
        (None, Some((bytes, mime))) => vec![TextureSource { label: stem.clone(), materials: vec![], bytes, mime }],
        (None, None) => unreachable!(),
    };
    let dir = require_dir(folder)?;
    let mut made: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    let mut edits: Vec<MapEdit> = Vec::new();
    let mut first_error: Option<ZettaError> = None;
    for s in &sources {
        let (image, longest) = texture_picture(&s.bytes, &s.mime)?;
        for map in &unique {
            let about = if sources.len() > 1 { format!(" for {}", s.label) } else { String::new() };
            out.note(&format!("Making the {} map{about}...", map.label()));
            let body = json!({ "prompt": map.prompt(), "image": image, "textureMap": true, "aspectRatio": "1:1", "resolution": map_resolution(longest) });
            let attempt = client.post("/2d/img-edit", Req::body(body).once().timeout(180).key(new_key())).and_then(|r| {
                let first = r["images"].get(0).cloned().ok_or_else(|| ZettaError::new("IMAGE_GEN_NO_IMAGE", format!("No {} map came back.", map.label())))?;
                let content_type = first["contentType"].as_str().unwrap_or("image/png").to_string();
                let bytes = base64_decode(first["base64"].as_str().unwrap_or(""))?;
                Ok((r["postId"].as_u64(), bytes, content_type))
            });
            match attempt {
                Ok((post, bytes, content_type)) => {
                    let name = format!("{stem}{}-{}.{}", if sources.len() > 1 { format!("-{}", file_safe(&s.label)) } else { String::new() }, map.code(), extension_for(&content_type));
                    let path = target_path(&dir, &name, false);
                    std::fs::write(&path, &bytes)?;
                    made.push(json!({ "map": map.code(), "material": s.label, "imageId": post, "path": path.display().to_string(), "bytes": bytes.len(), "contentType": content_type }));
                    for m in &s.materials {
                        edits.push((*m, *map, bytes.clone(), content_type.clone()));
                    }
                }
                // A plan or sign-in refusal applies to every map; anything else is this map's alone.
                Err(e) if e.status == 401 || e.status == 403 => return Err(e),
                Err(e) => {
                    failed.push(json!({ "map": map.code(), "material": s.label, "error": e.message }));
                    first_error.get_or_insert(e);
                }
            }
        }
    }
    if made.is_empty() {
        return Err(first_error.unwrap_or_else(|| ZettaError::new("IMAGE_GEN_NO_IMAGE", "No maps came back.")));
    }
    let mut applied = Value::Null;
    if apply
        && let Some(bytes) = &glb_bytes
        && !edits.is_empty()
    {
        out.note("Putting the maps on the model...");
        let (glb, notes) = apply_texture_maps(bytes, &edits)?;
        if let Some((id, part, key)) = &target_item {
            let (_, saved_key) = replace(client, *id, &glb, &format!("#{id}"), *part, Some(StoredFormat::Glb), Some(key))?;
            applied = json!({ "id": id, "part": part, "key": saved_key, "bytes": glb.len(), "notes": notes });
        } else if target_file.is_some() {
            let path = target_path(&dir, &format!("{stem}-maps.glb"), false);
            std::fs::write(&path, &glb)?;
            applied = json!({ "path": path.display().to_string(), "bytes": glb.len(), "notes": notes });
        }
    }
    let mut value = json!({ "maps": made });
    if !applied.is_null() {
        value["applied"] = applied.clone();
    }
    if !failed.is_empty() {
        value["failed"] = json!(failed);
    }
    out.result(&value, || {
        let mut lines: Vec<String> = made.iter().map(|m| format!("Saved {}{}", m["path"].as_str().unwrap_or(""), m["imageId"].as_u64().map(|i| format!(" (image:{i})")).unwrap_or_default())).collect();
        if let Some(id) = applied["id"].as_u64() {
            lines.push(format!("Applied the maps and saved #{id}{}.", applied["part"].as_u64().map(|p| format!(" part {p}")).unwrap_or_default()));
        } else if let Some(p) = applied["path"].as_str() {
            lines.push(format!("Applied the maps: {p}"));
        }
        for n in applied["notes"].as_array().into_iter().flatten() {
            lines.push(format!("  note: {}", n.as_str().unwrap_or("")));
        }
        for f in &failed {
            lines.push(format!("Couldn't make the {} map for {}: {}", f["map"].as_str().unwrap_or(""), f["material"].as_str().unwrap_or(""), f["error"].as_str().unwrap_or("")));
        }
        lines.join("\n")
    });
    Ok(if failed.is_empty() { exit::OK } else { exit::ERROR })
}

/// Appends an image to a GLB's binary chunk; returns its index in `images`.
fn append_image(json: &mut Value, bin: &mut Vec<u8>, bytes: &[u8], mime: &str) -> ZResult<usize> {
    if mime != "image/png" && mime != "image/jpeg" {
        return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("A {mime} map can't be embedded in a GLB; use PNG or JPEG.")));
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    if !json["bufferViews"].is_array() {
        json["bufferViews"] = json!([]);
    }
    let views = json["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": bytes.len() }));
    let view = views.len() - 1;
    if !json["images"].is_array() {
        json["images"] = json!([]);
    }
    let images = json["images"].as_array_mut().expect("an array");
    images.push(json!({ "bufferView": view, "mimeType": mime }));
    Ok(images.len() - 1)
}

fn decode_png(bytes: &[u8], what: &str) -> ZResult<image::RgbaImage> {
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{what} isn't a PNG, and roughness and metalness can only be packed from PNGs here. Generate both maps together (--map roughness --map metalness), or apply them in the Studio.")));
    }
    Ok(image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map_err(|e| ZettaError::new("INVALID_IMAGE", format!("{what} couldn't be read: {e}")))?.to_rgba8())
}

/// Puts generated maps on a GLB's materials, as the Studio's inspector does before Save. Normal,
/// emissive and AO each get a texture; roughness and metalness share glTF's metal/rough texture
/// (green = roughness, blue = metalness), packed into a new PNG.
pub fn apply_texture_maps(data: &[u8], edits: &[MapEdit]) -> ZResult<(Vec<u8>, Vec<String>)> {
    let glb = parse_glb(data, false)?;
    let mut json = glb.json.clone();
    if json["buffers"][0]["uri"].is_string() {
        return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", "This GLB keeps its data in an external file; maps can't be embedded."));
    }
    let mut notes = Vec::new();
    let mut bin = glb.bin.clone();
    let new_texture = |json: &mut Value, image: usize, like: &Value| -> usize {
        let sampler = like["index"].as_u64().and_then(|i| json["textures"][i as usize]["sampler"].as_u64());
        if !json["textures"].is_array() {
            json["textures"] = json!([]);
        }
        let textures = json["textures"].as_array_mut().unwrap();
        let mut t = json!({ "source": image });
        if let Some(s) = sampler {
            t["sampler"] = json!(s);
        }
        textures.push(t);
        textures.len() - 1
    };
    // The slot's own placement when it had a texture, else the base colour's.
    let placed = |existing: &Value, base: &Value, index: usize| -> Value {
        let like = if existing.is_object() { existing } else { base };
        let mut info = if existing.is_object() { existing.clone() } else { json!({}) };
        info["index"] = json!(index);
        if let Some(t) = like["texCoord"].as_u64() {
            info["texCoord"] = json!(t);
        }
        if like["extensions"].is_object() {
            info["extensions"] = like["extensions"].clone();
        }
        info
    };
    let materials_count = json["materials"].as_array().map_or(0, Vec::len);
    let mut by_material: Vec<(usize, Vec<MapEdit>)> = Vec::new();
    for (material, map, bytes, mime) in edits {
        if *material >= materials_count {
            return Err(ZettaError::new("INVALID_INPUT", format!("The model has no material {material}.")));
        }
        match by_material.iter_mut().find(|(m, _)| m == material) {
            Some((_, maps)) => {
                maps.retain(|(_, k, _, _)| k != map);
                maps.push((*material, *map, bytes.clone(), mime.clone()));
            }
            None => by_material.push((*material, vec![(*material, *map, bytes.clone(), mime.clone())])),
        }
    }
    for (index, maps) in by_material {
        let label = json["materials"][index]["name"].as_str().map(str::to_string).unwrap_or_else(|| format!("material{index}"));
        let base = json["materials"][index]["pbrMetallicRoughness"]["baseColorTexture"].clone();
        let get = |k: TextureMap| maps.iter().find(|(_, m, _, _)| *m == k).map(|(_, _, b, t)| (b.clone(), t.clone()));
        for (map, slot) in [(TextureMap::Normal, "normalTexture"), (TextureMap::Ao, "occlusionTexture"), (TextureMap::Emissive, "emissiveTexture")] {
            if let Some((bytes, mime)) = get(map) {
                let existing = json["materials"][index][slot].clone();
                let like = if existing.is_object() { existing.clone() } else { base.clone() };
                let image = append_image(&mut json, &mut bin, &bytes, &mime)?;
                let texture = new_texture(&mut json, image, &like);
                json["materials"][index][slot] = placed(&existing, &base, texture);
                if map == TextureMap::Emissive {
                    let zero = json["materials"][index]["emissiveFactor"].as_array().is_none_or(|f| f.iter().all(|v| v.as_f64() == Some(0.0)));
                    if zero {
                        json["materials"][index]["emissiveFactor"] = json!([1, 1, 1]);
                        notes.push(format!("{label}: emissive colour set to white, so the emissive map shows."));
                    }
                }
            }
        }
        let roughness = get(TextureMap::Roughness);
        let metalness = get(TextureMap::Metalness);
        if roughness.is_some() || metalness.is_some() {
            if !json["materials"][index]["pbrMetallicRoughness"].is_object() {
                json["materials"][index]["pbrMetallicRoughness"] = json!({});
            }
            let existing = json["materials"][index]["pbrMetallicRoughness"]["metallicRoughnessTexture"].clone();
            let old = if existing.is_object() && !(roughness.is_some() && metalness.is_some()) {
                match texture_source(&glb.json, existing["index"].as_u64()).and_then(|s| image_bytes(&glb, s)) {
                    Some((bytes, _)) => Some(decode_png(&bytes, &format!("{label}'s current metal/rough texture"))?),
                    None => None,
                }
            } else {
                None
            };
            let rough = roughness.as_ref().map(|(b, _)| decode_png(b, "The roughness map")).transpose()?;
            let metal = metalness.as_ref().map(|(b, _)| decode_png(b, "The metalness map")).transpose()?;
            let width = [&old, &rough, &metal].iter().filter_map(|i| i.as_ref().map(|i| i.width())).max().unwrap_or(1);
            let height = [&old, &rough, &metal].iter().filter_map(|i| i.as_ref().map(|i| i.height())).max().unwrap_or(1);
            let fit = |i: &Option<image::RgbaImage>| i.as_ref().map(|i| if i.width() == width && i.height() == height { i.clone() } else { image::imageops::resize(i, width, height, image::imageops::FilterType::Triangle) });
            let (o, r, m) = (fit(&old), fit(&rough), fit(&metal));
            let mut packed = image::RgbImage::new(width, height);
            for (x, y, px) in packed.enumerate_pixels_mut() {
                let get_px = |img: &Option<image::RgbaImage>| img.as_ref().map(|i| *i.get_pixel(x, y));
                let (op, rp, mp) = (get_px(&o), get_px(&r), get_px(&m));
                *px = image::Rgb([op.map_or(0, |p| p[0]), rp.map_or_else(|| op.map_or(255, |p| p[1]), |p| p[1]), mp.map_or_else(|| op.map_or(255, |p| p[2]), |p| p[2])]);
            }
            let mut buf = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(packed).write_to(&mut buf, image::ImageFormat::Png).map_err(|e| ZettaError::new("IO_ERROR", e.to_string()))?;
            let png = buf.into_inner();
            let like = if existing.is_object() { existing.clone() } else { base.clone() };
            let image = append_image(&mut json, &mut bin, &png, "image/png")?;
            let texture = new_texture(&mut json, image, &like);
            let pbr = &mut json["materials"][index]["pbrMetallicRoughness"];
            pbr["metallicRoughnessTexture"] = placed(&existing, &base, texture);
            if metalness.is_some() && pbr["metallicFactor"].as_f64() == Some(0.0) {
                pbr["metallicFactor"] = json!(1);
                notes.push(format!("{label}: metallic factor set to 1, so the metalness map shows."));
            }
            if roughness.is_some() && pbr["roughnessFactor"].as_f64() == Some(0.0) {
                pbr["roughnessFactor"] = json!(1);
                notes.push(format!("{label}: roughness factor set to 1, so the roughness map shows."));
            }
        }
    }
    if !json["buffers"].as_array().is_some_and(|b| !b.is_empty()) {
        json["buffers"] = json!([{ "byteLength": 0 }]);
    }
    json["buffers"][0]["byteLength"] = json!(bin.len());
    Ok((write_glb(&json, &bin), notes))
}

#[cfg(test)]
mod tests {
    use super::super::testserver::{Route, TestServer};
    use super::*;

    fn out() -> Out {
        Out { json: true }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("z3d-assets-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A one-triangle GLB, moved up by 2 by its node, with a material.
    fn triangle_glb() -> Vec<u8> {
        let mut bin = Vec::new();
        for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for i in [0u16, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let json = json!({
            "asset": { "version": "2.0" },
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "Tri", "mesh": 0, "translation": [0, 2, 0] }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 }, "indices": 1, "material": 0 }] }],
            "materials": [{ "name": "Wood", "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.25, 0.1, 1] } }],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" },
                { "bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR" }
            ],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }, { "buffer": 0, "byteOffset": 36, "byteLength": 6 }],
            "buffers": [{ "byteLength": 42 }]
        });
        write_glb(&json, &bin)
    }

    fn generation(id: u64, status: &str, files: Value) -> Value {
        json!({ "id": id, "status": status, "selectedFeature": "img23d", "selectedModel": "n25", "title": "Chest", "tags": ["prop"], "availability": "private", "result": { "files": files }, "createdAt": "2026-11-28T10:00:00Z", "updatedAt": "2026-11-28T10:00:00Z" })
    }

    #[test]
    fn a_glb_exports_to_obj_and_stl_with_its_node_transform() {
        let glb = triangle_glb();
        let obj = glb_to_obj(&glb, "tri").unwrap();
        let text = String::from_utf8(obj[0].1.clone()).unwrap();
        assert!(text.starts_with("mtllib tri.mtl\no Tri\nv 0.000000 2.000000 0.000000\n"), "{text}");
        assert!(text.contains("usemtl material0") && text.contains("f 1 2 3"));
        assert!(String::from_utf8(obj[1].1.clone()).unwrap().contains("Kd 0.500000 0.250000 0.100000"));
        let stl = &glb_to_stl(&glb, "tri").unwrap()[0].1;
        assert_eq!(stl.len(), 84 + 50);
        assert_eq!(u32::from_le_bytes(stl[80..84].try_into().unwrap()), 1);
        // The normal of a triangle in the XY plane points along +Z.
        assert_eq!(f32::from_le_bytes(stl[92..96].try_into().unwrap()), 1.0);
        assert!(parse_glb(b"not a glb at all, really", true).is_err());
    }

    #[test]
    fn export_writes_files_locally() {
        let dir = scratch("export");
        let glb = dir.join("chair.glb");
        std::fs::write(&glb, triangle_glb()).unwrap();
        let server = TestServer::start(vec![]);
        run(&server.client(), AssetCommand::Export { source: glb.display().to_string(), format: ExportFormat::Obj, out: Some(dir.clone()) }, out()).unwrap();
        assert!(dir.join("chair.obj").is_file() && dir.join("chair.mtl").is_file());
        assert!(server.requests().is_empty());
    }

    #[test]
    fn list_repeats_status_and_maps_the_filters() {
        let server = TestServer::start(vec![Route::json("GET", "/api/3d/generations", json!({ "items": [generation(5, "success", json!([]))], "total": 30, "page": 1, "pageSize": 24 }))]);
        run(&server.client(), AssetCommand::List { page: None, limit: None, status: vec![Status::Processing, Status::Queued], kind: Some(AssetKind::AutoRigging), search: Some("dragon".into()), visibility: Some(Visibility::Public), group_runs: true, sort: Some(Sort::Updated), oldest_first: true }, out()).unwrap();
        let target = server.last("GET", "/api/3d/generations").unwrap().target;
        for part in ["status=processing", "status=queued", "feature=autoRigging", "search=dragon", "availability=public", "groupRuns=true", "sortBy=updatedAt", "sortDir=ASC", "pageSize=24"] {
            assert!(target.contains(part), "{part} missing from {target}");
        }
        assert!(!target.contains("status%5B%5D"));
    }

    #[test]
    fn wait_stops_at_its_timeout_with_exit_code_10() {
        let server = TestServer::start(vec![Route::json("GET", "/api/3d/generations/7", json!({ "generation": generation(7, "processing", json!([])), "queuePosition": 3 }))]);
        let error = run(&server.client(), AssetCommand::Wait { id: 7, timeout: Some("1s".into()), out: None, download: false, format: vec![] }, out()).unwrap_err();
        assert_eq!((error.code.as_str(), error.exit_code()), ("WAIT_TIMEOUT", exit::WAIT_TIMEOUT));
        let failed = TestServer::start(vec![Route::json("GET", "/api/3d/generations/8", json!({ "generation": generation(8, "failed", json!([])), "queuePosition": null }))]);
        assert_eq!(run(&failed.client(), AssetCommand::Wait { id: 8, timeout: Some("5s".into()), out: None, download: false, format: vec![] }, out()).unwrap_err().exit_code(), exit::JOB_FAILED);
    }

    #[test]
    fn download_fetches_fresh_links_and_writes_files_without_clobbering() {
        let files = TestServer::start(vec![Route::bytes("GET", "/blob/model.glb", "GLBBYTES")]);
        let link = format!("{}/blob/model.glb", files.base);
        let server = TestServer::start(vec![
            Route::json("GET", "/api/3d/generations/12", json!({ "generation": generation(12, "success", json!([{ "key": "u/1/model.glb", "type": "glb" }, { "key": "u/1/model.fbx", "type": "fbx" }])), "queuePosition": null })),
            Route::json("GET", "/api/3d/generations/12/download", json!({ "key": "u/1/model.glb", "url": link, "expiresInSeconds": 300 })),
        ]);
        let dir = scratch("download");
        let cmd = || AssetCommand::Download { id: 12, out: Some(dir.clone()), format: vec!["glb".into()], primary: false, overwrite: false };
        run(&server.client(), cmd(), out()).unwrap();
        run(&server.client(), cmd(), out()).unwrap();
        assert_eq!(std::fs::read(dir.join("12-chest-model.glb")).unwrap(), b"GLBBYTES");
        assert!(dir.join("12-chest-model-2.glb").is_file());
        assert!(server.last("GET", "/api/3d/generations/12/download").unwrap().target.contains("key=u%2F1%2Fmodel.glb"));
    }

    #[test]
    fn delete_needs_yes_and_tag_merges() {
        let server = TestServer::start(vec![
            Route::json("GET", "/api/3d/generations/3", json!({ "generation": generation(3, "success", json!([])), "queuePosition": null })),
            Route::json("PATCH", "/api/3d/generations/3", json!({ "generation": generation(3, "success", json!([])) })),
            Route::json("DELETE", "/api/3d/generations/3", Value::Null),
        ]);
        let client = server.client();
        assert_eq!(run(&client, AssetCommand::Delete { ids: vec![3], yes: false }, out()).unwrap_err().code, "USAGE");
        assert!(server.last("DELETE", "/api/3d/generations/3").is_none());
        run(&client, AssetCommand::Delete { ids: vec![3], yes: true }, out()).unwrap();
        assert!(server.last("DELETE", "/api/3d/generations/3").is_some());
        run(&client, AssetCommand::Tag { id: 3, set: None, add: vec!["chair".into(), "prop".into()], remove: vec!["prop".into()] }, out()).unwrap();
        assert_eq!(server.last("PATCH", "/api/3d/generations/3").unwrap().json()["tags"], json!(["chair"]));
        run(&client, AssetCommand::Share { id: 3 }, out()).unwrap();
        assert_eq!(server.last("PATCH", "/api/3d/generations/3").unwrap().json()["availability"], "public");
    }

    #[test]
    fn import_uploads_then_registers_and_zips_companions() {
        // The ticket points at a stand-in for the upload relay.
        let relay = TestServer::start(vec![Route::json("PUT", "/put", json!({}))]);
        let server2 = TestServer::start(vec![
            Route::json("POST", "/api/3d/uploads", json!({ "uploadUrl": format!("{}/put", relay.base), "method": "PUT", "headers": { "x-ticket": "t" }, "key": "uploads/u1/chair.zip", "fileUrl": "https://files/chair.zip" })),
            Route::json("POST", "/api/3d/uploads/post", json!({ "generation": generation(40, "success", json!([])) })),
        ]);
        let dir = scratch("import");
        std::fs::write(dir.join("chair.obj"), "o chair\nv 0 0 0\n").unwrap();
        std::fs::write(dir.join("chair.mtl"), "newmtl a\n").unwrap();
        std::fs::write(dir.join(".DS_Store"), "junk").unwrap();
        run(&server2.client(), AssetCommand::Import { files: vec![dir.clone()], title: None, source: Some(9), rigged: true }, out()).unwrap();
        let ticket = server2.last("POST", "/api/3d/uploads").unwrap().json();
        assert_eq!((ticket["contentType"].as_str(), ticket["extension"].as_str()), (Some("application/octet-stream"), Some("zip")));
        let put = relay.last("PUT", "/put").unwrap();
        assert_eq!(put.header("x-ticket"), Some("t"));
        assert!(put.header("authorization").is_none());
        let names = zip::ZipArchive::new(std::io::Cursor::new(put.body.clone())).unwrap().file_names().filter_map(|n| n.ok().map(|n| n.into_owned())).collect::<Vec<_>>();
        assert_eq!(names.len(), 2, "{names:?}");
        let registered = server2.last("POST", "/api/3d/uploads/post").unwrap().json();
        assert_eq!(registered["key"], "uploads/u1/chair.zip");
        assert_eq!((registered["title"].as_str(), registered["feature"].as_str(), registered["sourcePostId"].as_u64()), (Some("chair"), Some("autoRigging"), Some(9)));
        assert_eq!(run(&server2.client(), AssetCommand::Import { files: vec![dir.join("chair.mtl")], title: None, source: None, rigged: false }, out()).unwrap_err().code, "UNSUPPORTED_FILE_TYPE");
        assert_eq!(pick_main_model(&["a.fbx".into(), "a.glb".into(), "a.png".into()]).as_deref(), Some("a.glb"));
    }

    #[test]
    fn replace_needs_yes_and_sends_the_part_from_zero() {
        let relay = TestServer::start(vec![Route::json("PUT", "/put", json!({}))]);
        let server = TestServer::start(vec![Route::json("POST", "/api/3d/generations/50/result-upload", json!({ "uploadUrl": format!("{}/put", relay.base), "method": "PUT", "headers": {}, "key": "u/50/part-2.glb" }))]);
        let dir = scratch("replace");
        let file = dir.join("fixed.glb");
        std::fs::write(&file, triangle_glb()).unwrap();
        assert_eq!(run(&server.client(), AssetCommand::Replace { id: 50, file: file.clone(), part: Some(2), format: None, yes: false }, out()).unwrap_err().code, "USAGE");
        run(&server.client(), AssetCommand::Replace { id: 50, file: file.clone(), part: Some(2), format: None, yes: true }, out()).unwrap();
        assert_eq!(server.last("POST", "/api/3d/generations/50/result-upload").unwrap().json(), json!({ "format": "glb", "part": 1 }));
        assert_eq!(relay.last("PUT", "/put").unwrap().body, triangle_glb());
        assert_eq!(run(&server.client(), AssetCommand::Replace { id: 50, file, part: None, format: Some(StoredFormat::Fbx), yes: true }, out()).unwrap_err().code, "USAGE");
    }

    #[test]
    fn rig_check_sends_frames_and_suggests_the_rig_command() {
        let server = TestServer::start(vec![Route::json("POST", "/api/ai/rigging-precheck", json!({ "bodyType": "quadruped", "confidence": "high", "reason": "four legs" }))]);
        let dir = scratch("rig");
        let png: Vec<u8> = {
            let mut buf = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image::RgbaImage::new(4, 4)).write_to(&mut buf, image::ImageFormat::Png).unwrap();
            buf.into_inner()
        };
        std::fs::write(dir.join("front.png"), &png).unwrap();
        run(&server.client(), AssetCommand::RigCheck { id: 3, frame: vec![dir.join("front.png")] }, out()).unwrap();
        let frames = server.last("POST", "/api/ai/rigging-precheck").unwrap().json();
        assert_eq!(frames["frames"][0]["mediaType"], "image/png");
        assert_eq!(base64_decode(frames["frames"][0]["data"].as_str().unwrap()).unwrap(), png);
    }

    #[test]
    fn maps_are_applied_to_a_glb() {
        let png = |w: u32, value: u8| {
            let img = image::RgbaImage::from_pixel(w, w, image::Rgba([value, value, value, 255]));
            let mut buf = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(img).write_to(&mut buf, image::ImageFormat::Png).unwrap();
            buf.into_inner()
        };
        let edits = vec![(0usize, TextureMap::Normal, png(2, 128), "image/png".to_string()), (0, TextureMap::Roughness, png(2, 200), "image/png".to_string()), (0, TextureMap::Metalness, png(4, 10), "image/png".to_string())];
        let (glb, _) = apply_texture_maps(&triangle_glb(), &edits).unwrap();
        let parsed = parse_glb(&glb, true).unwrap();
        let material = &parsed.json["materials"][0];
        assert!(material["normalTexture"]["index"].is_u64());
        let packed_index = texture_source(&parsed.json, material["pbrMetallicRoughness"]["metallicRoughnessTexture"]["index"].as_u64()).unwrap();
        let (bytes, mime) = image_bytes(&parsed, packed_index).unwrap();
        assert_eq!(mime, "image/png");
        let packed = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!((packed.width(), packed.get_pixel(0, 0)[1], packed.get_pixel(0, 0)[2]), (4, 200, 10));
        // The geometry is untouched.
        assert_eq!(collect_parts(&parsed).unwrap()[0].positions[1], 2.0);
        assert_eq!(map_resolution(2048), "2K");
        assert_eq!(map_resolution(4096), "4K");
    }
}
