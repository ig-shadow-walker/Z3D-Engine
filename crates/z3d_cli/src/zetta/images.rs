//! `z3d zetta image …`: Zetta 3D's Image Studio. Make pictures from a prompt (concept art,
//! references to turn into 3D), edit and combine them, run the picture tools (cut out, select,
//! scene, effect, sticker, layers, vector, upscale, reframe), remove backgrounds, and use the image
//! library, where every result is kept as `image:<id>` (any command that takes a picture takes
//! that). The same commands, flags and requests as the zetta CLI's `image` commands.
//!
//! Paid plans make pictures without limit. A free account has 10 free pictures in all (generated,
//! edited, combined, tool results and pictures drawn for 3D alike), on flash at 1K: they are
//! checked first, as the server checks them, so a refused one costs nothing.
//!
//! Pictures come back with the reply, so saving them costs nothing: they are saved into the
//! current folder (or --out) unless --no-download keeps them in the library only.

use std::path::{Path, PathBuf};

use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};

use super::client::{Client, Req, new_key};
use super::uploads;
use super::{Out, ZResult, ZettaError, exit};

/// How long a picture may take to make.
const IMAGE_TIMEOUT_SECS: u64 = 180;
/// Layer splits and 8K upscales take longest.
const PICTURE_TOOL_TIMEOUT_SECS: u64 = 300;
/// The one size a free account's pictures come in.
pub const FREE_IMAGE_RESOLUTION: &str = "1K";
/// Background removal takes pictures up to this size.
const REMOVE_BG_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_COMPOSE_PICTURES: usize = 14;

/// Aspect ratios the image routes take.
#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum AspectRatio {
    #[value(name = "9:16")]
    R9x16,
    #[value(name = "2:3")]
    R2x3,
    #[value(name = "3:4")]
    R3x4,
    #[value(name = "4:5")]
    R4x5,
    #[value(name = "1:1")]
    R1x1,
    #[value(name = "5:4")]
    R5x4,
    #[value(name = "4:3")]
    R4x3,
    #[value(name = "3:2")]
    R3x2,
    #[value(name = "16:9")]
    R16x9,
    #[value(name = "21:9")]
    R21x9,
}

impl AspectRatio {
    pub fn as_str(self) -> &'static str {
        match self {
            AspectRatio::R9x16 => "9:16",
            AspectRatio::R2x3 => "2:3",
            AspectRatio::R3x4 => "3:4",
            AspectRatio::R4x5 => "4:5",
            AspectRatio::R1x1 => "1:1",
            AspectRatio::R5x4 => "5:4",
            AspectRatio::R4x3 => "4:3",
            AspectRatio::R3x2 => "3:2",
            AspectRatio::R16x9 => "16:9",
            AspectRatio::R21x9 => "21:9",
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum Resolution {
    #[value(name = "1K", alias = "1k")]
    K1,
    #[value(name = "2K", alias = "2k")]
    K2,
    #[value(name = "4K", alias = "4k")]
    K4,
}

impl Resolution {
    pub fn as_str(self) -> &'static str {
        match self {
            Resolution::K1 => "1K",
            Resolution::K2 => "2K",
            Resolution::K4 => "4K",
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum Subject {
    /// An object on a plain background.
    Object,
    /// A whole environment.
    Environment,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum ListKind {
    Generate,
    Edit,
    Compose,
    #[value(name = "genImg")]
    GenImg,
    #[value(name = "editImg")]
    EditImg,
    #[value(name = "composeImg")]
    ComposeImg,
}

impl ListKind {
    fn feature(self) -> &'static str {
        match self {
            ListKind::Generate | ListKind::GenImg => "genImg",
            ListKind::Edit | ListKind::EditImg => "editImg",
            ListKind::Compose | ListKind::ComposeImg => "composeImg",
        }
    }
}

/// The options every image-making route shares.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct ImageOptions {
    /// Aspect ratio: 9:16, 2:3, 3:4, 4:5, 1:1, 5:4, 4:3, 3:2, 16:9 or 21:9.
    #[arg(long, value_enum)]
    pub aspect_ratio: Option<AspectRatio>,
    /// Resolution: 1K, 2K or 4K. Free accounts make 1K only; 4K needs a paid plan and the pro engine.
    #[arg(long, value_enum)]
    pub resolution: Option<Resolution>,
    /// Image engine by name: flash or pro (default: the best the plan allows; flash on a free
    /// account). Some accounts also have image-1, image-2 …: `z3d zetta catalog engines --images`
    /// lists them.
    #[arg(long)]
    pub engine: Option<String>,
    /// A clean, square 1K picture made to be turned into 3D (sets the aspect ratio, resolution and
    /// engine itself, so it can't go with --engine).
    #[arg(long = "for-3d")]
    pub for_3d: bool,
    /// With --for-3d: an object on a plain background (default), or a whole environment.
    #[arg(long, value_enum)]
    pub subject: Option<Subject>,
    /// Prefer the faster engine (an explicit --engine wins).
    #[arg(long)]
    pub fast: bool,
    /// Folder to save the picture(s) into (default: the current folder).
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Keep the picture(s) in the image library only; don't save them here.
    #[arg(long)]
    pub no_download: bool,
}

#[derive(Subcommand, Clone, Debug)]
pub enum ImageCommand {
    /// Make a picture from a text prompt. --for-3d makes a square picture ready for
    /// `z3d zetta generate --image`. Free accounts have 10 free pictures in all (generate, edit,
    /// compose and tools together), on flash at 1K; paid plans are unlimited.
    Generate {
        /// What to draw (up to 5,000 characters).
        #[arg(short, long)]
        prompt: String,
        #[command(flatten)]
        options: ImageOptions,
        /// Up to 3 style reference pictures (files).
        #[arg(long)]
        style: Vec<PathBuf>,
    },
    /// Change a picture with an instruction (free accounts: from their 10 free pictures). For an
    /// exact job (cut out, remove or replace one part, a new scene, layers, upscale, a new shape)
    /// use `z3d zetta image tool`.
    Edit {
        /// The picture: a file, a URL, or image:<id> from the image library.
        image: String,
        /// What to change.
        #[arg(short, long)]
        prompt: String,
        #[command(flatten)]
        options: ImageOptions,
    },
    /// Combine 2–14 pictures into one, following a prompt (free accounts: from their 10 free pictures).
    Compose {
        /// 2–14 pictures: files, URLs or image:<id>, in any mix.
        #[arg(required = true, num_args = 2..)]
        images: Vec<String>,
        /// How to combine them.
        #[arg(short, long)]
        prompt: String,
        #[command(flatten)]
        options: ImageOptions,
    },
    /// Run an Image Studio picture tool. Each result is a new picture in the image library.
    ///
    /// cutout: one object on a transparent background. select: one part edited, removed or
    /// replaced. scene: the subject in a new scene. effect: lighting, shadow, reflection or a graphic
    /// on a surface. sticker: a new picture on a transparent background, from words. layers: the
    /// picture split into layers, one picture each. vector: an editable vector picture. upscale: the
    /// picture at 2K, 4K or 8K. reframe: the same picture in a new aspect ratio.
    ///
    /// Needs per tool: cutout [--target] · select --action and --target or --mask (plus
    /// --instruction unless removing) · scene --scene · effect --instruction [--graphic] · sticker
    /// --description (no picture) · layers [--names, 2–5] · vector a picture and/or --description ·
    /// upscale --size · reframe --aspect-ratio [--instruction]. Counted in pictures as on
    /// zetta3d.ai: 1 each (2 at 4K), 1 per layer, 5 for vector, 1 / 3 / 10 to upscale to 2K / 4K /
    /// 8K. Free accounts spend their 10 free pictures.
    Tool(ToolArgs),
    /// Remove a picture's background (saves a PNG: <name>-nobg.png beside it, or --out).
    RemoveBg {
        /// A PNG, JPEG or WebP picture (at most 8 MB).
        file: PathBuf,
        /// Where to save the PNG.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// List the image library (newest first).
    List {
        /// Page number (from 1).
        #[arg(long)]
        page: Option<u32>,
        /// Entries per page (default 18).
        #[arg(long)]
        limit: Option<u32>,
        /// Only this kind: generate, edit or compose.
        #[arg(long, value_enum)]
        kind: Option<ListKind>,
        /// Search prompts.
        #[arg(long)]
        search: Option<String>,
    },
    /// Show one picture set from the image library.
    Get {
        /// Image id (from `z3d zetta image list`).
        id: u64,
    },
    /// Download the pictures of an image-library entry.
    Download {
        /// Image id.
        id: u64,
        /// Folder to save into (default: the current folder).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Delete image-library entries (asks first in a terminal; otherwise needs --yes).
    Delete {
        /// Image ids.
        #[arg(required = true)]
        ids: Vec<u64>,
        /// Delete without asking.
        #[arg(long)]
        yes: bool,
    },
}

/// The Image Studio's picture tools.
#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum PictureTool {
    /// One object on a transparent background.
    Cutout,
    /// One part edited, removed or replaced.
    Select,
    /// The subject in a new scene.
    Scene,
    /// Lighting, shadow, reflection or a graphic on a surface.
    Effect,
    /// A new picture on a transparent background, from words.
    Sticker,
    /// The picture split into layers, one picture each.
    Layers,
    /// An editable vector picture.
    Vector,
    /// The picture at 2K, 4K or 8K.
    Upscale,
    /// The same picture in a new aspect ratio.
    Reframe,
}

impl PictureTool {
    pub fn as_str(self) -> &'static str {
        match self {
            PictureTool::Cutout => "cutout",
            PictureTool::Select => "select",
            PictureTool::Scene => "scene",
            PictureTool::Effect => "effect",
            PictureTool::Sticker => "sticker",
            PictureTool::Layers => "layers",
            PictureTool::Vector => "vector",
            PictureTool::Upscale => "upscale",
            PictureTool::Reframe => "reframe",
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum Placement {
    /// Keep the object where it is (the default).
    #[value(name = "inPlace")]
    InPlace,
    /// Centre it.
    Centered,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum SelectAction {
    Edit,
    Remove,
    Replace,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
pub enum UpscaleSize {
    #[value(name = "2K", alias = "2k")]
    K2,
    #[value(name = "4K", alias = "4k")]
    K4,
    #[value(name = "8K", alias = "8k")]
    K8,
}

impl UpscaleSize {
    fn as_str(self) -> &'static str {
        match self {
            UpscaleSize::K2 => "2K",
            UpscaleSize::K4 => "4K",
            UpscaleSize::K8 => "8K",
        }
    }
}

/// `z3d zetta image tool <tool> [image]`.
#[derive(clap::Args, Clone, Debug)]
pub struct ToolArgs {
    /// The tool.
    #[arg(value_enum)]
    pub tool: PictureTool,
    /// The picture: a file, a URL, or image:<id> (image:<id>/<n> for layer n of a split, from 0).
    /// Not for sticker.
    pub image: Option<String>,
    /// cutout, select: the thing meant, in words ("the red car").
    #[arg(long)]
    pub target: Option<String>,
    /// cutout: keep the object where it is (inPlace, default) or centre it.
    #[arg(long, value_enum)]
    pub placement: Option<Placement>,
    /// select: what to do to the part.
    #[arg(long, value_enum)]
    pub action: Option<SelectAction>,
    /// select: a black-and-white PNG the picture's size; white is what may change.
    #[arg(long)]
    pub mask: Option<PathBuf>,
    /// select (edit, replace): the change. effect: the effect. reframe: what fills the new space.
    #[arg(long)]
    pub instruction: Option<String>,
    /// scene: where to put the subject (place, light, mood).
    #[arg(long)]
    pub scene: Option<String>,
    /// sticker, vector: the picture to make.
    #[arg(long)]
    pub description: Option<String>,
    /// effect: a logo or label to wrap onto the object (a file, URL or image:<id>).
    #[arg(long)]
    pub graphic: Option<String>,
    /// layers: 2–5 things to lift, back to front (repeat; the background is added). Left out,
    /// they are found.
    #[arg(long = "names")]
    pub names: Vec<String>,
    /// upscale: the size. 4K and 8K need a paid plan.
    #[arg(long, value_enum)]
    pub size: Option<UpscaleSize>,
    /// reframe: the new shape. scene, sticker, vector: the shape.
    #[arg(long, value_enum)]
    pub aspect_ratio: Option<AspectRatio>,
    /// Resolution: 1K, 2K or 4K. Free accounts make 1K only.
    #[arg(long, value_enum)]
    pub resolution: Option<Resolution>,
    /// Image engine by name: flash or pro (default: the best the plan allows; flash on a free account).
    #[arg(long)]
    pub engine: Option<String>,
    /// Folder to save the picture(s) into (default: the current folder).
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Keep the picture(s) in the image library only; don't save them here.
    #[arg(long)]
    pub no_download: bool,
}

pub fn run(client: &Client, command: ImageCommand, out: Out) -> ZResult<u8> {
    match command {
        ImageCommand::Tool(args) => tool(client, &args, out),
        ImageCommand::Generate { prompt, options, style } => generate(client, &prompt, &options, &style, out),
        ImageCommand::Edit { image, prompt, options } => edit(client, &image, &prompt, &options, out),
        ImageCommand::Compose { images, prompt, options } => compose(client, &images, &prompt, &options, out),
        ImageCommand::RemoveBg { file, out: target } => remove_bg(client, &file, target.as_deref(), out),
        ImageCommand::List { page, limit, kind, search } => list(client, page, limit, kind, search.as_deref(), out),
        ImageCommand::Get { id } => {
            let post = find(client, id)?;
            let value = summary(&post);
            out.result(&value, || render_post(&value));
            Ok(exit::OK)
        }
        ImageCommand::Download { id, out: folder } => download(client, id, folder.as_deref(), out),
        ImageCommand::Delete { ids, yes } => delete(client, &ids, yes, out),
    }
}

// ── base64 (no crate for it in z3d) ───────────────────────────────────────

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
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

/// Decodes base64 (standard or URL-safe; padding and whitespace ignored, a `data:` prefix too).
pub fn base64_decode(text: &str) -> ZResult<Vec<u8>> {
    let text = match text.find("base64,") {
        Some(i) if text.starts_with("data:") => &text[i + 7..],
        _ => text,
    };
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return Err(ZettaError::new("INVALID_RESPONSE", "The server sent a picture that couldn't be read (bad base64).")),
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

// ── shared pieces ─────────────────────────────────────────────────────────

/// A free file name in `dir` (`name`, else `stem-2.ext`, `stem-3.ext` …), made safe; `overwrite`
/// takes `name` as it is.
pub fn target_path(dir: &Path, name: &str, overwrite: bool) -> PathBuf {
    let clean: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') { c } else { '_' }).collect();
    let clean = clean.trim_start_matches('.').to_string();
    let clean = if clean.is_empty() { "file".to_string() } else { clean };
    let first = dir.join(&clean);
    if overwrite || !first.exists() {
        return first;
    }
    let (stem, ext) = match clean.rfind('.') {
        Some(dot) if dot > 0 => (&clean[..dot], &clean[dot..]),
        _ => (clean.as_str(), ""),
    };
    (2..).map(|i| dir.join(format!("{stem}-{i}{ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// A folder to save into (made if missing).
pub fn require_dir(dir: Option<&Path>) -> ZResult<PathBuf> {
    let dir = match dir {
        Some(d) => d.to_path_buf(),
        None => std::env::current_dir()?,
    };
    if dir.exists() && !dir.is_dir() {
        return Err(ZettaError::usage(format!("{} exists and isn't a folder.", dir.display())));
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The extension for a picture's content type.
pub fn extension_for(content_type: &str) -> &'static str {
    match content_type {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    }
}

/// A local picture as the image routes take it: `{data (base64), contentType}`.
pub fn inline_picture(path: &Path) -> ZResult<Value> {
    let (bytes, kind) = uploads::read_local(path)?;
    if !kind.is_image() {
        return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{} isn't a PNG, JPEG or WebP picture.", path.display())));
    }
    Ok(json!({ "data": base64_encode(&bytes), "contentType": kind.content_type() }))
}

/// Fetches a URL (no sign-in: pictures elsewhere, pre-signed links) as bytes.
pub fn fetch_bytes(client: &Client, url: &str) -> ZResult<Vec<u8>> {
    let temp = std::env::temp_dir().join(format!("z3d-zetta-{}.bin", &new_key()[4..20]));
    let result = client.download(url, &temp).and_then(|_| std::fs::read(&temp).map_err(Into::into));
    let _ = std::fs::remove_file(&temp);
    result
}

fn is_url(text: &str) -> bool {
    text.starts_with("https://") || text.starts_with("http://")
}

/// A picture for the image routes: `image:<id>` (the library), a URL, or a local file.
fn picture_input(client: &Client, value: &str) -> ZResult<Value> {
    if let Some(id) = value.strip_prefix("image:").and_then(|n| n.parse::<u64>().ok()) {
        return Ok(json!({ "sourcePostId": id }));
    }
    if is_url(value) {
        let bytes = fetch_bytes(client, value).map_err(|e| ZettaError::usage(format!("Couldn't fetch {value}: {}", e.message)))?;
        let kind = uploads::detect(&bytes[..bytes.len().min(64)], "").filter(|k| k.is_image()).ok_or_else(|| ZettaError::usage(format!("{value} isn't a PNG, JPEG or WebP picture.")))?;
        return Ok(json!({ "image": { "data": base64_encode(&bytes), "contentType": kind.content_type() } }));
    }
    Ok(json!({ "image": inline_picture(Path::new(value))? }))
}

/// The engines `GET /2d/models` offers, in public terms: flash and pro, others image-1, image-2 …
pub fn public_engines(response: &Value) -> Vec<Value> {
    let default = response["default"].as_str().unwrap_or("");
    let mut extra = 0;
    response["models"]
        .as_array()
        .map(|models| {
            models
                .iter()
                .map(|m| {
                    let label = m["label"].as_str().unwrap_or("").trim().to_ascii_lowercase();
                    let name = if label == "flash" || label == "pro" {
                        label
                    } else {
                        extra += 1;
                        format!("image-{extra}")
                    };
                    json!({
                        "name": name,
                        "id": m["id"],
                        "resolutions": m["resolutions"].as_array().cloned().unwrap_or_default(),
                        "locked": m["locked"].as_bool().unwrap_or(false),
                        "lockedReason": m["lockedReason"],
                        "default": m["id"].as_str() == Some(default),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// --engine (a public name, any case, or a unique prefix) as the `model` to send. Locked engines
/// and resolutions an engine can't make are refused before anything is sent.
fn engine_id(client: &Client, name: Option<&str>, resolution: Option<Resolution>) -> ZResult<Option<String>> {
    let Some(name) = name else { return Ok(None) };
    let engines = public_engines(&client.get("/2d/models")?);
    let wanted = name.trim().to_ascii_lowercase();
    let prefixed: Vec<&Value> = engines.iter().filter(|e| e["name"].as_str().is_some_and(|n| n.starts_with(&wanted))).collect();
    let found = engines.iter().find(|e| e["name"] == wanted.as_str()).or(if prefixed.len() == 1 { Some(prefixed[0]) } else { None });
    let names: Vec<&str> = engines.iter().filter_map(|e| e["name"].as_str()).collect();
    let engine = found.ok_or_else(|| ZettaError::usage(format!("Unknown image engine \"{name}\". Engines: {}.", names.join(", "))))?;
    let engine_name = engine["name"].as_str().unwrap_or(name);
    if engine["locked"] == true {
        return Err(ZettaError { code: "IMAGE_PRO_MODEL_REQUIRES_PLAN".into(), message: format!("{engine_name} needs a paid plan."), status: 403, details: json!({}), hint: Some("`z3d zetta billing plans` lists the plans.".into()) });
    }
    if let Some(r) = resolution {
        let made: Vec<&str> = engine["resolutions"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        if !made.is_empty() && !made.contains(&r.as_str()) {
            return Err(ZettaError::usage(format!("{engine_name} can't make {} pictures; it makes {}.", r.as_str(), made.join(", "))));
        }
    }
    Ok(engine["id"].as_str().map(str::to_string))
}

/// A free account's picture allowance: 10 in all, at 1K.
#[derive(Clone, Debug, PartialEq)]
pub struct FreePictures {
    pub limit: u64,
    pub left: u64,
    pub max_resolution: String,
}

/// The allowance from `GET /2d/entitlements`, or `None` on a paid plan (unlimited) or when it can't
/// be read: then nothing is refused here and the server decides.
pub fn free_pictures_of(response: &Value) -> Option<FreePictures> {
    let e = &response["entitlements"];
    let left = e["freeImagesLeft"].as_i64()?;
    Some(FreePictures { limit: e["freeImageLimit"].as_u64().unwrap_or(10), left: left.max(0) as u64, max_resolution: e["maxImageResolution"].as_str().unwrap_or(FREE_IMAGE_RESOLUTION).to_string() })
}

fn free_pictures(client: &Client) -> Option<FreePictures> {
    client.get("/2d/entitlements").ok().and_then(|r| free_pictures_of(&r))
}

fn free_images_used(message: String) -> ZettaError {
    ZettaError { code: "FREE_IMAGES_USED".into(), message, status: 403, details: json!({}), hint: Some("Free accounts have 10 pictures in all (generated, edited, composed and drawn for 3D alike). Choose a plan for unlimited pictures: `z3d zetta billing plans`, or `z3d zetta account redeem <code>` for a trial.".into()) }
}

/// Refuses what a free account can't make (none left, or a size above 1K) before anything is sent.
fn check_free(free: Option<&FreePictures>, needed: u64, resolution: Option<Resolution>) -> ZResult<()> {
    let Some(free) = free else { return Ok(()) };
    if free.left < needed {
        return Err(free_images_used(if free.left == 0 {
            format!("You have used your {} free pictures. Choose a plan for unlimited pictures.", free.limit)
        } else {
            format!("This needs {needed} of your free pictures and {} are left. Choose a plan for unlimited pictures.", free.left)
        }));
    }
    if let Some(r) = resolution.filter(|r| r.as_str() != free.max_resolution) {
        return Err(ZettaError {
            code: "IMAGE_RESOLUTION_REQUIRES_PLAN".into(),
            message: format!("{} pictures come with a plan. Free accounts make pictures at {}.", r.as_str(), free.max_resolution),
            status: 403,
            details: json!({}),
            hint: Some("Free accounts make pictures at 1K: leave out --resolution (or use 1K), or see `z3d zetta billing plans`.".into()),
        });
    }
    Ok(())
}

/// The result, with the free pictures left after this one on a free account.
fn with_allowance(mut value: Value, free: Option<&FreePictures>, used: u64) -> Value {
    if let Some(free) = free {
        value["freeImagesLeft"] = json!(free.left.saturating_sub(used));
    }
    value
}

/// The options every image route shares, as the request wants them. On a free account the
/// allowance is checked first; with no size given, 1K is sent.
fn request_options(client: &Client, o: &ImageOptions, free: Option<&FreePictures>) -> ZResult<serde_json::Map<String, Value>> {
    if o.subject.is_some() && !o.for_3d {
        return Err(ZettaError::usage("--subject goes with --for-3d."));
    }
    if o.for_3d && o.engine.is_some() {
        return Err(ZettaError::usage("--for-3d always uses the fast engine; leave out --engine."));
    }
    check_free(free, 1, o.resolution)?;
    let model = if o.for_3d { None } else { engine_id(client, o.engine.as_deref(), o.resolution)? };
    let mut map = serde_json::Map::new();
    if let Some(a) = o.aspect_ratio {
        map.insert("aspectRatio".into(), json!(a.as_str()));
    }
    if let Some(r) = o.resolution {
        map.insert("resolution".into(), json!(r.as_str()));
    } else if free.is_some() && !o.for_3d {
        map.insert("resolution".into(), json!(FREE_IMAGE_RESOLUTION));
    }
    if let Some(m) = model {
        map.insert("model".into(), json!(m));
    }
    if o.for_3d {
        map.insert("for3D".into(), json!(true));
        if let Some(s) = o.subject {
            map.insert("subject".into(), json!(if s == Subject::Object { "object" } else { "environment" }));
        }
    }
    if o.fast {
        map.insert("fast".into(), json!(true));
    }
    Ok(map)
}

/// Saves the pictures a reply carries (unless --no-download), as `<stem>-<id>.<ext>`.
fn save_images(result: &Value, o: &ImageOptions, stem: &str) -> ZResult<Value> {
    let post_id = result["postId"].as_u64();
    let save = o.out.is_some() || post_id.is_none() || !o.no_download;
    let text = result["text"].clone();
    if !save {
        let id = post_id.unwrap_or(0);
        return Ok(json!({ "imageId": id, "ref": format!("image:{id}"), "files": [], "text": text, "next": format!("z3d zetta image download {id}") }));
    }
    let dir = require_dir(o.out.as_deref())?;
    let id = post_id.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0));
    let images = result["images"].as_array().cloned().unwrap_or_default();
    let mut files = Vec::new();
    for (index, image) in images.iter().enumerate() {
        let content_type = image["contentType"].as_str().unwrap_or("image/png");
        let suffix = if images.len() > 1 { format!("-{}", index + 1) } else { String::new() };
        let path = target_path(&dir, &format!("{stem}-{id}{suffix}.{}", extension_for(content_type)), false);
        let bytes = base64_decode(image["base64"].as_str().unwrap_or(""))?;
        std::fs::write(&path, &bytes)?;
        files.push(json!({ "path": path.display().to_string(), "bytes": bytes.len(), "contentType": content_type }));
    }
    Ok(json!({ "imageId": post_id, "ref": post_id.map(|i| format!("image:{i}")), "files": files, "text": text }))
}

fn render_saved(r: &Value) -> String {
    let mut lines = vec![match r["imageId"].as_u64() {
        Some(id) => format!("Image #{id} (image:{id})"),
        None => "Image (not recorded in the image library)".to_string(),
    }];
    for f in r["files"].as_array().into_iter().flatten() {
        lines.push(format!("  saved: {}", f["path"].as_str().unwrap_or("")));
    }
    if let Some(t) = r["text"].as_str().filter(|t| !t.is_empty()) {
        lines.push(format!("  note: {t}"));
    }
    if let Some(left) = r["freeImagesLeft"].as_u64() {
        lines.push(format!("  free pictures left: {left}"));
    }
    if let Some(n) = r["next"].as_str() {
        lines.push(format!("  next:  {n}"));
    }
    lines.join("\n")
}

fn check_prompt(prompt: &str) -> ZResult<()> {
    let n = prompt.chars().count();
    if n == 0 || n > 5000 {
        return Err(ZettaError::usage("The prompt must be 1 to 5,000 characters."));
    }
    Ok(())
}

fn post_image(client: &Client, path: &str, body: Value) -> ZResult<Value> {
    client.post(path, Req::body(body).once().timeout(IMAGE_TIMEOUT_SECS).key(new_key()))
}

// ── commands ──────────────────────────────────────────────────────────────

fn generate(client: &Client, prompt: &str, o: &ImageOptions, style: &[PathBuf], out: Out) -> ZResult<u8> {
    check_prompt(prompt)?;
    if style.len() > 3 {
        return Err(ZettaError::usage("Give at most 3 --style pictures."));
    }
    let free = free_pictures(client);
    let mut body = request_options(client, o, free.as_ref())?;
    body.insert("prompt".into(), json!(prompt));
    if !style.is_empty() {
        body.insert("styleReferences".into(), Value::Array(style.iter().map(|p| inline_picture(p)).collect::<ZResult<_>>()?));
    }
    out.note("Making the picture...");
    let result = post_image(client, "/2d/generate", Value::Object(body))?;
    let value = with_allowance(save_images(&result, o, "image")?, free.as_ref(), 1);
    out.result(&value, || render_saved(&value));
    Ok(exit::OK)
}

fn edit(client: &Client, image: &str, prompt: &str, o: &ImageOptions, out: Out) -> ZResult<u8> {
    check_prompt(prompt)?;
    let free = free_pictures(client);
    let mut body = request_options(client, o, free.as_ref())?;
    let source = picture_input(client, image)?;
    body.insert("prompt".into(), json!(prompt));
    if let Value::Object(s) = source {
        body.extend(s);
    }
    out.note("Editing the picture...");
    let result = post_image(client, "/2d/img-edit", Value::Object(body))?;
    let value = with_allowance(save_images(&result, o, "edit")?, free.as_ref(), 1);
    out.result(&value, || render_saved(&value));
    Ok(exit::OK)
}

fn compose(client: &Client, pictures: &[String], prompt: &str, o: &ImageOptions, out: Out) -> ZResult<u8> {
    check_prompt(prompt)?;
    if pictures.len() < 2 || pictures.len() > MAX_COMPOSE_PICTURES {
        return Err(ZettaError::usage(format!("Give 2 to {MAX_COMPOSE_PICTURES} pictures to combine.")));
    }
    let free = free_pictures(client);
    let mut body = request_options(client, o, free.as_ref())?;
    let mut images = Vec::new();
    let mut ids = Vec::new();
    for p in pictures {
        let source = picture_input(client, p)?;
        if let Some(image) = source.get("image") {
            images.push(image.clone());
        }
        if let Some(id) = source["sourcePostId"].as_u64() {
            ids.push(id);
        }
    }
    body.insert("prompt".into(), json!(prompt));
    if !images.is_empty() {
        body.insert("images".into(), Value::Array(images));
    }
    if !ids.is_empty() {
        body.insert("sourcePostIds".into(), json!(ids));
    }
    out.note(&format!("Combining {} pictures...", pictures.len()));
    let result = post_image(client, "/2d/img-compose", Value::Object(body))?;
    let value = with_allowance(save_images(&result, o, "compose")?, free.as_ref(), 1);
    out.result(&value, || render_saved(&value));
    Ok(exit::OK)
}

/// What a picture tool counts as before it runs (the Studio's numbers).
pub fn pictures_for(tool: PictureTool, size: Option<UpscaleSize>, names: usize, resolution: Option<Resolution>) -> u64 {
    match tool {
        PictureTool::Vector => 5,
        PictureTool::Upscale => match size {
            Some(UpscaleSize::K8) => 10,
            Some(UpscaleSize::K4) => 3,
            _ => 1,
        },
        PictureTool::Layers if names > 0 => names as u64 + 1,
        _ if resolution == Some(Resolution::K4) => 2,
        _ => 1,
    }
}

fn said(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
}

/// `z3d zetta image tool`: `POST /2d/tools`.
fn tool(client: &Client, a: &ToolArgs, out: Out) -> ZResult<u8> {
    let name = a.tool.as_str();
    if a.tool == PictureTool::Sticker && a.image.is_some() {
        return Err(ZettaError::usage("sticker makes a new picture from --description; leave out the picture."));
    }
    if !matches!(a.tool, PictureTool::Sticker | PictureTool::Vector) && a.image.is_none() {
        return Err(ZettaError::usage(format!("{name} needs a picture: a file, a URL or image:<id>.")));
    }
    if a.names.len() > 5 {
        return Err(ZettaError::usage("Give at most 5 --names."));
    }
    let free = free_pictures(client);
    check_free(free.as_ref(), pictures_for(a.tool, a.size, a.names.len(), a.resolution), a.resolution)?;
    let model = engine_id(client, a.engine.as_deref(), a.resolution)?;
    let mut body = serde_json::Map::new();
    body.insert("tool".into(), json!(name));
    if let Some(image) = &a.image {
        // image:<id>/<n>: one layer of a split.
        let layer = image.strip_prefix("image:").and_then(|rest| rest.split_once('/')).and_then(|(id, n)| Some((id.parse::<u64>().ok()?, n.parse::<u64>().ok()?)));
        match layer {
            Some((id, index)) => {
                body.insert("sourcePostId".into(), json!(id));
                body.insert("sourceIndex".into(), json!(index));
            }
            None => {
                if let Value::Object(source) = picture_input(client, image)? {
                    body.extend(source);
                }
            }
        }
    }
    if let Some(graphic) = &a.graphic {
        let source = picture_input(client, graphic)?;
        if let Some(id) = source["sourcePostId"].as_u64() {
            body.insert("graphicPostId".into(), json!(id));
        } else if let Some(image) = source.get("image") {
            body.insert("graphic".into(), image.clone());
        }
    }
    if let Some(mask) = &a.mask {
        body.insert("mask".into(), inline_picture(mask)?);
    }
    for (key, value) in [("target", said(&a.target)), ("instruction", said(&a.instruction)), ("scene", said(&a.scene)), ("description", said(&a.description))] {
        if let Some(v) = value {
            body.insert(key.into(), json!(v));
        }
    }
    if let Some(p) = a.placement {
        body.insert("placement".into(), json!(if p == Placement::InPlace { "inPlace" } else { "centered" }));
    }
    if let Some(action) = a.action {
        body.insert("action".into(), json!(match action {
            SelectAction::Edit => "edit",
            SelectAction::Remove => "remove",
            SelectAction::Replace => "replace",
        }));
    }
    if !a.names.is_empty() {
        body.insert("names".into(), json!(a.names));
    }
    if let Some(size) = a.size {
        body.insert("size".into(), json!(size.as_str()));
    }
    if let Some(ratio) = a.aspect_ratio {
        body.insert("aspectRatio".into(), json!(ratio.as_str()));
    }
    if let Some(r) = a.resolution {
        body.insert("resolution".into(), json!(r.as_str()));
    } else if free.is_some() {
        body.insert("resolution".into(), json!(FREE_IMAGE_RESOLUTION));
    }
    if let Some(m) = model {
        body.insert("model".into(), json!(m));
    }
    out.note(&format!("Running {name}..."));
    let result = client.post("/2d/tools", Req::body(Value::Object(body)).once().timeout(PICTURE_TOOL_TIMEOUT_SECS).key(new_key()))?;
    let save = ImageOptions { out: a.out.clone(), no_download: a.no_download, ..ImageOptions::default() };
    let mut value = save_images(&result, &save, name)?;
    let pictures = result["pictures"].as_u64().unwrap_or(1);
    value["tool"] = json!(name);
    value["layers"] = result["layers"].clone();
    value["pictures"] = json!(pictures);
    let value = with_allowance(value, free.as_ref(), pictures.max(1));
    out.result(&value, || {
        let mut text = render_saved(&value);
        if let Some(layers) = value["layers"].as_array().filter(|l| !l.is_empty()) {
            let names: Vec<&str> = layers.iter().filter_map(Value::as_str).collect();
            text.push_str(&format!("\n  layers: {} (back to front; image:{}/<n> picks one, from 0)", names.join(", "), value["imageId"]));
        }
        text.push_str(&format!("\n  counted as {pictures} picture{}", if pictures == 1 { "" } else { "s" }));
        text
    });
    Ok(exit::OK)
}

fn remove_bg(client: &Client, file: &Path, target: Option<&Path>, out: Out) -> ZResult<u8> {
    let (bytes, kind) = uploads::read_local(file)?;
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("picture").to_string();
    if !kind.is_image() {
        return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{name} isn't a PNG, JPEG or WebP picture.")));
    }
    if bytes.len() > REMOVE_BG_MAX_BYTES {
        return Err(ZettaError::new("FILE_TOO_LARGE", format!("{name} is {} MB; the limit is 8 MB.", bytes.len() / 1_048_576)).details(json!({ "bytes": bytes.len(), "limit": REMOVE_BG_MAX_BYTES })));
    }
    out.note("Removing the background...");
    let result = client.post("/tools/rembg", Req::body(json!({ "image": base64_encode(&bytes) })).timeout(120))?;
    let png = base64_decode(result["image"].as_str().unwrap_or(""))?;
    let path = match target {
        Some(t) => t.to_path_buf(),
        None => {
            let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("picture");
            file.with_file_name(format!("{stem}-nobg.png"))
        }
    };
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, &png)?;
    let value = json!({ "path": path.display().to_string(), "bytes": png.len(), "source": name });
    out.result(&value, || format!("Saved {}", path.display()));
    Ok(exit::OK)
}

/// An image-library entry as people and agents see it.
pub fn summary(post: &Value) -> Value {
    let kind = match post["feature"].as_str() {
        Some("genImg") => json!("generate"),
        Some("editImg") => json!("edit"),
        Some("composeImg") => json!("compose"),
        _ => post["feature"].clone(),
    };
    json!({
        "id": post["id"],
        "ref": format!("image:{}", post["id"].as_u64().unwrap_or(0)),
        "kind": kind,
        "prompt": post["prompt"],
        "aspectRatio": post["aspectRatio"],
        "resolution": post["resolution"],
        "pictures": post["images"].as_array().map_or(0, Vec::len),
        "error": post["errorMessage"],
        "createdAt": post["createdAt"],
    })
}

fn render_post(s: &Value) -> String {
    format!(
        "{} · {} · {}\n  prompt:  {}\n  created: {}",
        s["ref"].as_str().unwrap_or(""),
        s["kind"].as_str().unwrap_or(""),
        s["pictures"],
        s["prompt"].as_str().unwrap_or(""),
        s["createdAt"].as_str().unwrap_or("")
    )
}

fn list(client: &Client, page: Option<u32>, limit: Option<u32>, kind: Option<ListKind>, search: Option<&str>, out: Out) -> ZResult<u8> {
    let page_number = page.unwrap_or(1);
    let result = client.get_with(
        "/2d",
        Req::query(&[
            ("page", Some(page_number.to_string())),
            ("pageSize", Some(limit.unwrap_or(18).to_string())),
            ("feature", kind.map(|k| k.feature().to_string())),
            ("search", search.map(|s| s.trim().to_string())),
        ]),
    )?;
    let items: Vec<Value> = result["items"].as_array().map(|a| a.iter().map(summary).collect()).unwrap_or_default();
    let total = result["total"].as_u64().unwrap_or(0);
    let size = result["pageSize"].as_u64().unwrap_or(18).max(1);
    let shown = result["page"].as_u64().unwrap_or(page_number as u64);
    let value = json!({ "items": items, "total": total, "page": shown, "hasMore": shown * size < total });
    out.result(&value, || {
        let mut lines: Vec<String> = items
            .iter()
            .map(|i| format!("{:<14} {:<8} {}  {}", i["ref"].as_str().unwrap_or(""), i["kind"].as_str().unwrap_or(""), i["createdAt"].as_str().unwrap_or("").get(..16).unwrap_or("").replace('T', " "), i["prompt"].as_str().unwrap_or("").chars().take(60).collect::<String>()))
            .collect();
        lines.push(format!("{total} picture set(s){}. Use image:<id> anywhere a picture is expected.", if value["hasMore"] == true { format!(" · next page: --page {}", shown + 1) } else { String::new() }));
        lines.join("\n")
    });
    Ok(exit::OK)
}

/// One library entry (there's no detail route: the pages are searched for it).
fn find(client: &Client, id: u64) -> ZResult<Value> {
    for page in 1..=50u64 {
        let result = client.get_with("/2d", Req::query(&[("page", Some(page.to_string())), ("pageSize", Some("100".into()))]))?;
        if let Some(found) = result["items"].as_array().and_then(|a| a.iter().find(|i| i["id"].as_u64() == Some(id))) {
            return Ok(found.clone());
        }
        let size = result["pageSize"].as_u64().unwrap_or(100).max(1);
        if page * size >= result["total"].as_u64().unwrap_or(0) {
            break;
        }
    }
    Err(ZettaError { code: "NOT_FOUND".into(), message: format!("There's no image #{id}."), status: 404, details: json!({}), hint: Some("`z3d zetta image list` shows the image library.".into()) })
}

fn download(client: &Client, id: u64, folder: Option<&Path>, out: Out) -> ZResult<u8> {
    let post = find(client, id)?;
    let dir = require_dir(folder)?;
    let images = post["images"].as_array().cloned().unwrap_or_default();
    let mut files = Vec::new();
    for (index, image) in images.iter().enumerate() {
        let suffix = if images.len() > 1 { format!("-{}", index + 1) } else { String::new() };
        let path = target_path(&dir, &format!("image-{id}{suffix}.{}", extension_for(image["contentType"].as_str().unwrap_or("image/png"))), false);
        let url = image["url"].as_str().ok_or_else(|| ZettaError::new("INVALID_RESPONSE", format!("Image #{id} has a picture without an address.")))?;
        let bytes = client.download(url, &path)?;
        files.push(json!({ "path": path.display().to_string(), "bytes": bytes }));
    }
    let value = json!({ "id": id, "files": files });
    out.result(&value, || files.iter().map(|f| format!("Saved {}", f["path"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n"));
    Ok(exit::OK)
}

/// Asks in a terminal; without one, refuses unless `yes`.
pub fn confirm(yes: bool, question: &str, cancelled: &str) -> ZResult<()> {
    use std::io::{BufRead, IsTerminal, Write};
    if yes {
        return Ok(());
    }
    if std::io::stdin().is_terminal() && std::io::stderr().is_terminal() {
        eprint!("{question} [y/N] ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        if matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Ok(());
        }
        return Err(ZettaError::usage(cancelled.to_string()));
    }
    Err(ZettaError::usage("Pass --yes to do this without a terminal (after the person agrees)."))
}

fn delete(client: &Client, ids: &[u64], yes: bool, out: Out) -> ZResult<u8> {
    let mut unique: Vec<u64> = Vec::new();
    for id in ids {
        if !unique.contains(id) {
            unique.push(*id);
        }
    }
    let refs: Vec<String> = unique.iter().map(|i| format!("image:{i}")).collect();
    confirm(yes, &format!("Delete {} picture set(s) ({})?", unique.len(), refs.join(", ")), "Cancelled; nothing was deleted.")?;
    let mut deleted = Vec::new();
    let mut failed = Vec::new();
    for id in &unique {
        match client.delete(&format!("/2d/{id}")) {
            Ok(_) => deleted.push(*id),
            Err(e) => failed.push(json!({ "id": id, "error": e.message })),
        }
    }
    let value = json!({ "deleted": deleted, "failed": failed });
    out.result(&value, || {
        let mut lines = Vec::new();
        if !deleted.is_empty() {
            lines.push(format!("Deleted {}.", deleted.iter().map(|i| format!("image:{i}")).collect::<Vec<_>>().join(", ")));
        }
        for f in &failed {
            lines.push(format!("Couldn't delete image:{}: {}", f["id"], f["error"].as_str().unwrap_or("")));
        }
        lines.join("\n")
    });
    Ok(if failed.is_empty() { exit::OK } else { exit::ERROR })
}

#[cfg(test)]
mod tests {
    use super::super::testserver::{Route, TestServer};
    use super::*;

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41,
        0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("z3d-images-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn out() -> Out {
        Out { json: true }
    }

    #[test]
    fn base64_round_trips() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", PNG_1X1] {
            assert_eq!(base64_decode(&base64_encode(data)).unwrap(), data);
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_decode("data:image/png;base64,Zm9v").unwrap(), b"foo");
    }

    #[test]
    fn a_generated_picture_is_saved_and_named_by_its_library_id() {
        let server = TestServer::start(vec![
            Route::json("GET", "/api/2d/models", json!({ "models": [{ "id": "gem-flash-x", "label": "Flash", "resolutions": ["1K", "2K"] }, { "id": "gem-pro-y", "label": "Pro", "resolutions": ["1K", "2K", "4K"], "locked": false }, { "id": "other-z", "label": "Something" }], "default": "gem-flash-x" })),
            Route::json("POST", "/api/2d/generate", json!({ "postId": 812, "images": [{ "base64": base64_encode(PNG_1X1), "contentType": "image/png", "bytes": PNG_1X1.len() }], "text": null, "model": "gem-pro-y" })),
        ]);
        let dir = scratch("generate");
        let style = dir.join("style.png");
        std::fs::write(&style, PNG_1X1).unwrap();
        let options = ImageOptions { aspect_ratio: Some(AspectRatio::R16x9), resolution: Some(Resolution::K4), engine: Some("pr".into()), out: Some(dir.clone()), ..ImageOptions::default() };
        let code = run(&server.client(), ImageCommand::Generate { prompt: "a brass desk lamp".into(), options, style: vec![style] }, out()).unwrap();
        assert_eq!(code, exit::OK);
        let sent = server.last("POST", "/api/2d/generate").unwrap();
        let body = sent.json();
        assert_eq!(body["prompt"], "a brass desk lamp");
        assert_eq!(body["model"], "gem-pro-y");
        assert_eq!(body["aspectRatio"], "16:9");
        assert_eq!(body["resolution"], "4K");
        assert_eq!(body["styleReferences"][0]["contentType"], "image/png");
        assert!(sent.header("idempotency-key").is_some());
        assert_eq!(std::fs::read(dir.join("image-812.png")).unwrap(), PNG_1X1);
        // flash can't make 4K: refused before anything is sent.
        let bad = ImageOptions { resolution: Some(Resolution::K4), engine: Some("flash".into()), out: Some(dir.clone()), ..ImageOptions::default() };
        assert_eq!(run(&server.client(), ImageCommand::Generate { prompt: "x".into(), options: bad, style: vec![] }, out()).unwrap_err().code, "USAGE");
        assert_eq!(server.requests().iter().filter(|r| r.path() == "/api/2d/generate").count(), 1);
    }

    #[test]
    fn for_3d_and_subject_follow_the_clis_rules() {
        let server = TestServer::start(vec![Route::json("POST", "/api/2d/img-edit", json!({ "postId": 9, "images": [] }))]);
        let client = server.client();
        let only_subject = ImageOptions { subject: Some(Subject::Environment), ..ImageOptions::default() };
        assert_eq!(request_options(&client, &only_subject, None).unwrap_err().code, "USAGE");
        let with_engine = ImageOptions { for_3d: true, engine: Some("pro".into()), ..ImageOptions::default() };
        assert_eq!(request_options(&client, &with_engine, None).unwrap_err().code, "USAGE");
        let dir = scratch("edit");
        let options = ImageOptions { for_3d: true, subject: Some(Subject::Object), no_download: true, ..ImageOptions::default() };
        run(&client, ImageCommand::Edit { image: "image:812".into(), prompt: "remove the cushion".into(), options }, out()).unwrap();
        let body = server.last("POST", "/api/2d/img-edit").unwrap().json();
        assert_eq!((body["sourcePostId"].as_u64(), body["for3D"].as_bool(), body["subject"].as_str()), (Some(812), Some(true), Some("object")));
        assert!(body.get("image").is_none());
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    }

    fn free_routes(left: i64) -> Vec<Route> {
        vec![
            Route::json("GET", "/api/2d/entitlements", json!({ "plan": "free", "entitlements": { "allowsImageEditing": true, "allows4kImages": false, "allowsProImageModel": false, "maxImageResolution": "1K", "freeImageLimit": 10, "freeImagesLeft": left } })),
            Route::json("POST", "/api/2d/generate", json!({ "postId": 30, "images": [] })),
            Route::json("POST", "/api/2d/tools", json!({ "postId": 31, "images": [], "tool": "layers", "prompt": "", "aspectRatio": null, "resolution": "1K", "layers": ["background", "cat", "lamp"], "pictures": 3 })),
        ]
    }

    #[test]
    fn a_free_account_makes_1k_pictures_from_its_ten() {
        let server = TestServer::start(free_routes(4));
        let client = server.client();
        let keep = ImageOptions { no_download: true, ..ImageOptions::default() };
        run(&client, ImageCommand::Generate { prompt: "a lamp".into(), options: keep.clone(), style: vec![] }, out()).unwrap();
        assert_eq!(server.last("POST", "/api/2d/generate").unwrap().json()["resolution"], "1K", "with no size, 1K is sent");
        // 2K is refused before anything is sent.
        let big = ImageOptions { resolution: Some(Resolution::K2), ..keep.clone() };
        let refused = run(&client, ImageCommand::Generate { prompt: "a lamp".into(), options: big, style: vec![] }, out()).unwrap_err();
        assert_eq!((refused.code.as_str(), refused.exit_code()), ("IMAGE_RESOLUTION_REQUIRES_PLAN", exit::ACCESS));
        assert_eq!(server.requests().iter().filter(|r| r.path() == "/api/2d/generate").count(), 1);
        // None left: refused too.
        let used = TestServer::start(free_routes(0));
        let e = run(&used.client(), ImageCommand::Generate { prompt: "a lamp".into(), options: keep, style: vec![] }, out()).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit_code()), ("FREE_IMAGES_USED", exit::ACCESS));
        assert!(used.last("POST", "/api/2d/generate").is_none());
        // A paid plan has no allowance (unlimited).
        assert_eq!(free_pictures_of(&json!({ "entitlements": { "allowsImageEditing": true, "freeImagesLeft": null } })), None);
    }

    fn tool_args(extra: &[&str]) -> ToolArgs {
        use clap::Parser;
        #[derive(clap::Parser)]
        struct T {
            #[command(flatten)]
            a: ToolArgs,
        }
        let mut argv = vec!["t"];
        argv.extend_from_slice(extra);
        T::parse_from(argv).a
    }

    #[test]
    fn picture_tools_send_what_each_tool_needs() {
        let server = TestServer::start(vec![Route::json("POST", "/api/2d/tools", json!({ "postId": 40, "images": [], "tool": "select", "prompt": "", "aspectRatio": null, "resolution": "2K", "layers": null, "pictures": 1 }))]);
        let client = server.client();
        let dir = scratch("tools");
        let mask = dir.join("mask.png");
        std::fs::write(&mask, PNG_1X1).unwrap();
        run(&client, ImageCommand::Tool(tool_args(&["select", "image:812", "--action", "replace", "--target", " the sky ", "--instruction", "a stormy sunset", "--mask", mask.to_str().unwrap(), "--no-download"])), out()).unwrap();
        let sent = server.last("POST", "/api/2d/tools").unwrap();
        let body = sent.json();
        assert_eq!((body["tool"].clone(), body["sourcePostId"].clone(), body["action"].clone(), body["target"].clone(), body["instruction"].clone()), (json!("select"), json!(812), json!("replace"), json!("the sky"), json!("a stormy sunset")));
        assert_eq!(body["mask"]["contentType"], "image/png");
        assert!(sent.header("idempotency-key").is_some());
        // One layer of a split; upscale's size; a library graphic for effect.
        run(&client, ImageCommand::Tool(tool_args(&["upscale", "image:812/2", "--size", "8k", "--no-download"])), out()).unwrap();
        let body = server.last("POST", "/api/2d/tools").unwrap().json();
        assert_eq!((body["sourcePostId"].clone(), body["sourceIndex"].clone(), body["size"].clone()), (json!(812), json!(2), json!("8K")));
        run(&client, ImageCommand::Tool(tool_args(&["effect", "image:1", "--instruction", "print it on the mug", "--graphic", "image:7", "--no-download"])), out()).unwrap();
        assert_eq!(server.last("POST", "/api/2d/tools").unwrap().json()["graphicPostId"], 7);
        run(&client, ImageCommand::Tool(tool_args(&["sticker", "--description", "a cartoon fox", "--placement", "centered", "--no-download"])), out()).unwrap();
        let body = server.last("POST", "/api/2d/tools").unwrap().json();
        assert!(body.get("sourcePostId").is_none() && body.get("image").is_none());
        // What a tool can't take is refused locally.
        assert_eq!(run(&client, ImageCommand::Tool(tool_args(&["sticker", "image:1"])), out()).unwrap_err().code, "USAGE");
        assert_eq!(run(&client, ImageCommand::Tool(tool_args(&["cutout"])), out()).unwrap_err().code, "USAGE");
        // The Studio's counts.
        assert_eq!((pictures_for(PictureTool::Vector, None, 0, None), pictures_for(PictureTool::Upscale, Some(UpscaleSize::K4), 0, None), pictures_for(PictureTool::Layers, None, 2, None), pictures_for(PictureTool::Scene, None, 0, Some(Resolution::K4))), (5, 3, 3, 2));
    }

    #[test]
    fn a_free_account_spends_free_pictures_on_tools() {
        let server = TestServer::start(free_routes(3));
        let client = server.client();
        // 8K upscale counts as 10: refused with 3 left.
        let e = run(&client, ImageCommand::Tool(tool_args(&["upscale", "image:1", "--size", "8K"])), out()).unwrap_err();
        assert_eq!(e.code, "FREE_IMAGES_USED");
        assert!(server.last("POST", "/api/2d/tools").is_none());
        let dir = scratch("layers");
        run(&client, ImageCommand::Tool(tool_args(&["layers", "image:812", "--names", "cat", "--names", "lamp", "--out", dir.to_str().unwrap()])), out()).unwrap();
        let body = server.last("POST", "/api/2d/tools").unwrap().json();
        assert_eq!((body["names"].clone(), body["resolution"].clone()), (json!(["cat", "lamp"]), json!("1K")));
    }

    #[test]
    fn compose_mixes_files_and_library_pictures() {
        let server = TestServer::start(vec![Route::json("POST", "/api/2d/img-compose", json!({ "postId": 77, "images": [] }))]);
        let dir = scratch("compose");
        let a = dir.join("a.png");
        std::fs::write(&a, PNG_1X1).unwrap();
        let options = ImageOptions { no_download: true, ..ImageOptions::default() };
        run(&server.client(), ImageCommand::Compose { images: vec![a.display().to_string(), "image:5".into()], prompt: "together".into(), options }, out()).unwrap();
        let body = server.last("POST", "/api/2d/img-compose").unwrap().json();
        assert_eq!(body["images"].as_array().unwrap().len(), 1);
        assert_eq!(body["sourcePostIds"], json!([5]));
    }

    #[test]
    fn remove_bg_sends_base64_and_saves_the_png_beside_the_input() {
        let server = TestServer::start(vec![Route::json("POST", "/api/tools/rembg", json!({ "image": base64_encode(PNG_1X1), "contentType": "image/png", "bytes": 1 }))]);
        let dir = scratch("rembg");
        let photo = dir.join("photo.png");
        std::fs::write(&photo, PNG_1X1).unwrap();
        run(&server.client(), ImageCommand::RemoveBg { file: photo, out: None }, out()).unwrap();
        assert_eq!(server.last("POST", "/api/tools/rembg").unwrap().json()["image"], base64_encode(PNG_1X1));
        assert_eq!(std::fs::read(dir.join("photo-nobg.png")).unwrap(), PNG_1X1);
    }

    #[test]
    fn the_library_is_listed_found_downloaded_and_deleted() {
        let server = TestServer::start(vec![
            Route::json("GET", "/api/2d", json!({ "items": [{ "id": 31, "feature": "genImg", "prompt": "lamp", "images": [{ "url": "https://example.invalid/x.png", "contentType": "image/png", "bytes": 70 }], "createdAt": "2026-11-28T10:00:00Z" }], "total": 1, "page": 1, "pageSize": 100 })),
            Route::json("DELETE", "/api/2d/31", json!({})),
        ]);
        let client = server.client();
        run(&client, ImageCommand::List { page: None, limit: Some(5), kind: Some(ListKind::Generate), search: Some(" lamp ".into()) }, out()).unwrap();
        let listed = server.last("GET", "/api/2d").unwrap();
        assert!(listed.target.contains("feature=genImg") && listed.target.contains("search=lamp") && listed.target.contains("pageSize=5"), "{}", listed.target);
        assert_eq!(find(&client, 31).unwrap()["prompt"], "lamp");
        assert_eq!(find(&client, 99).unwrap_err().code, "NOT_FOUND");
        // Delete needs --yes without a terminal.
        assert_eq!(run(&client, ImageCommand::Delete { ids: vec![31], yes: false }, out()).unwrap_err().code, "USAGE");
        assert_eq!(run(&client, ImageCommand::Delete { ids: vec![31, 31], yes: true }, out()).unwrap(), exit::OK);
        assert_eq!(server.requests().iter().filter(|r| r.method == "DELETE").count(), 1);
    }

    #[test]
    fn library_pictures_download_by_their_links() {
        let files = TestServer::start(vec![Route::bytes("GET", "/files/lamp.png", "PNGDATA")]);
        let server = TestServer::start(vec![Route::json("GET", "/api/2d", json!({ "items": [{ "id": 31, "feature": "genImg", "images": [{ "url": format!("{}/files/lamp.png", files.base), "contentType": "image/png" }] }], "total": 1, "page": 1, "pageSize": 100 }))]);
        let dir = scratch("download");
        run(&server.client(), ImageCommand::Download { id: 31, out: Some(dir.clone()) }, out()).unwrap();
        assert_eq!(std::fs::read(dir.join("image-31.png")).unwrap(), b"PNGDATA");
        // Pre-signed links get no sign-in.
        assert!(files.last("GET", "/files/lamp.png").unwrap().header("authorization").is_none());
    }
}
