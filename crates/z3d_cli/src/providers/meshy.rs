//! `z3d meshy …`: Meshy (meshy.ai) with the person's own API key, for people who'd rather use
//! Meshy than Zetta 3D (z3d's own service, which stays the first choice). It bills the person's
//! Meshy credits, so it follows the Zetta commands' money rule: every paid command prices itself
//! first from Meshy's published cost table (below), `--dry-run` shows the price and sends nothing,
//! and nothing is created without `--yes` or `--max-credits N` at or above the price.
//!
//! What it covers, in Meshy's own terms (https://docs.meshy.ai/en/api): Text to 3D (preview, then
//! refine), Image to 3D, Multi-Image to 3D, Remesh, Retexture, Rigging Check, Rigging, Animation
//! (and its library), Text to Motion, Text to Image and Image to Image, the tasks they make
//! (get, wait, list, download) and the credit balance. `z3d meshy import` brings a finished
//! model into the game the same way `z3d zetta import` does.
//!
//! The key goes only to Meshy's API base (`Authorization: Bearer <key>`); result files are signed
//! links on Meshy's asset host and are downloaded without it. Local pictures and models are sent
//! inline as data URIs, as the API allows (no separate upload step).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use ureq::Agent;

use super::Provider;
use crate::zetta::bring::{self, Game, ImportArgs, Origin};
use crate::zetta::client::Client;
use crate::zetta::credentials::Profile;
use crate::zetta::generate::{WaitArgs, base64_encode};
use crate::zetta::jobs::{parse_duration, slug};
use crate::zetta::spend::{self, SpendArgs};
use crate::zetta::{Out, ZResult, ZettaError, exit, pretty};

// ------------------------------------------------------------------------------------ prices

/// Meshy's credit costs per request, from its pricing table:
/// https://docs.meshy.ai/en/api/pricing (read 2026-11-28; the page carries no date of its own).
/// Meshy bills these on the person's own Meshy account; z3d only prices before asking.
pub mod price {
    /// Text to 3D preview, Image to 3D and Multi-Image to 3D, mesh only, on meshy-7.1 (`latest`),
    /// meshy-7 (priced as meshy-7.1) and meshy-6.
    pub const MESH: u64 = 20;
    /// The same on meshy-6-lite and the Smart Topology models meshy-t2 and meshy-t2.5.
    pub const MESH_LITE: u64 = 5;
    /// Ultra geometry (`geometry_resolution` 2k or 4k), on top of the mesh.
    pub const ULTRA_GEOMETRY: u64 = 5;
    /// Texturing at 2K or 4K: Text to 3D refine, Retexture, and what a textured Image to 3D or
    /// Multi-Image to 3D adds to its mesh price (the table's textured prices are mesh + this).
    pub const TEXTURE: u64 = 10;
    /// Texturing at 8K.
    pub const TEXTURE_8K: u64 = 15;
    pub const REMESH: u64 = 5;
    pub const RIG: u64 = 5;
    pub const RIG_CHECK: u64 = 1;
    /// Animation: per action (1 to 10 in one request).
    pub const ANIMATION_PER_ACTION: u64 = 3;
    /// Text to Motion: prime (FBX) and swift (BVH).
    pub const MOTION_PRIME: u64 = 10;
    pub const MOTION_SWIFT: u64 = 3;

    /// Text to Image and Image to Image, per image model: (model, text to image, image to image).
    /// The table has one "GPT Image" column; every gpt-image-* model is priced from it.
    pub const IMAGE: [(&str, u64, u64); 6] = [("nano-banana", 3, 3), ("nano-banana-2", 6, 6), ("nano-banana-2-lite", 3, 3), ("nano-banana-2-1", 4, 4), ("nano-banana-pro", 9, 9), ("gpt-image", 9, 12)];

    /// The mesh price for a 3D model (None: the API's default, `latest`).
    pub fn mesh(model: &str) -> u64 {
        if matches!(model, "meshy-6-lite" | "meshy-t2" | "meshy-t2.5") { MESH_LITE } else { MESH }
    }

    pub fn texture(resolution: Option<&str>) -> u64 {
        if resolution == Some("8k") { TEXTURE_8K } else { TEXTURE }
    }

    pub fn image(model: &str, edit: bool) -> u64 {
        let key = if model.starts_with("gpt-image") { "gpt-image" } else { model };
        IMAGE.iter().find(|(m, _, _)| *m == key).map_or(IMAGE[5].1, |(_, t, e)| if edit { *e } else { *t })
    }
}

const MESH_MODELS: [&str; 7] = ["latest", "meshy-7.1", "meshy-6", "meshy-6-lite", "meshy-7", "meshy-t2", "meshy-t2.5"];
const TEXTURE_MODELS: [&str; 5] = ["latest", "meshy-7", "meshy-6", "meshy-6-lite", "meshy-n1"];
const IMAGE_MODELS: [&str; 10] = ["nano-banana", "nano-banana-2", "nano-banana-2-lite", "nano-banana-2-1", "nano-banana-pro", "gpt-image-2", "gpt-image-2-5-flare", "gpt-image-2-5-sunburst", "gpt-image-2-6-flare", "gpt-image-2-6-sunburst"];
const MAX_PROMPT: usize = 800;
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
const MAX_MODEL_BYTES: usize = 100 * 1024 * 1024;

// ---------------------------------------------------------------------------------- the API

/// Meshy's API, with a key.
pub struct Api {
    pub key: String,
    pub base: String,
}

impl Api {
    pub fn new(key: &str) -> Api {
        Api { key: key.to_string(), base: Provider::Meshy.api_base() }
    }

    /// The API at another address (a test server).
    #[cfg(test)]
    pub fn with_base(key: &str, base: &str) -> Api {
        Api { key: key.to_string(), base: base.trim_end_matches('/').to_string() }
    }

    fn agent() -> Agent {
        // No redirects: the key must never follow a redirect to another host.
        Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_connect(Some(Duration::from_secs(20)))
            .user_agent(format!("Z3D/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    }

    fn url(&self, path: &str, query: &[(String, String)]) -> String {
        let mut url = format!("{}{path}", self.base);
        if !query.is_empty() {
            let q: Vec<String> = query.iter().map(|(k, v)| format!("{}={}", crate::zetta::client::encode(k), crate::zetta::client::encode(v))).collect();
            url.push('?');
            url.push_str(&q.join("&"));
        }
        url
    }

    /// One request to a path under the API base (never an outside URL: the key goes only here).
    fn send(&self, method: &str, path: &str, query: &[(String, String)], body: Option<&Value>) -> ZResult<(u16, String, Option<Duration>)> {
        debug_assert!(path.starts_with('/'));
        let url = self.url(path, query);
        let host = self.base.split('/').nth(2).unwrap_or(&self.base).to_string();
        let agent = Api::agent();
        let auth = format!("Bearer {}", self.key);
        let response = if method == "POST" {
            let text = body.map(Value::to_string).unwrap_or_else(|| "{}".into());
            agent.post(&url).config().timeout_global(Some(Duration::from_secs(300))).build().header("Authorization", &auth).header("Accept", "application/json").header("Content-Type", "application/json").send(text.as_str())
        } else {
            agent.get(&url).config().timeout_global(Some(Duration::from_secs(60))).build().header("Authorization", &auth).header("Accept", "application/json").call()
        };
        let mut response = response.map_err(|e| {
            let timed_out = matches!(e, ureq::Error::Timeout(_));
            ZettaError::new(if timed_out { "REQUEST_TIMEOUT" } else { "NETWORK_ERROR" }, if timed_out { format!("The request to Meshy ({host}) timed out.") } else { format!("Couldn't reach Meshy ({host}): {e}. Check the connection.") })
        })?;
        let status = response.status().as_u16();
        let retry_after = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<f64>().ok()).map(|s| Duration::from_secs_f64(s.max(0.0)));
        let text = response.body_mut().with_config().limit(64 * 1024 * 1024).read_to_string().unwrap_or_default();
        Ok((status, text, retry_after))
    }

    /// A GET, retried on network trouble, server errors and short rate limits; with the
    /// Retry-After Meshy sends (it does while a task runs).
    pub fn get_full(&self, path: &str, query: &[(String, String)]) -> ZResult<(Value, Option<Duration>)> {
        let mut last = ZettaError::new("NETWORK_ERROR", "Request failed.");
        for attempt in 0..3u64 {
            match self.send("GET", path, query, None) {
                Ok((status, text, retry_after)) if (200..300).contains(&status) => return Ok((parse(&text)?, retry_after)),
                Ok((status, text, retry_after)) => {
                    last = meshy_error(status, &text, retry_after);
                    let short = retry_after.is_none_or(|d| d <= Duration::from_secs(10));
                    if !((status == 429 && short) || status >= 500) || attempt == 2 {
                        return Err(last);
                    }
                    std::thread::sleep(retry_after.unwrap_or(Duration::from_millis(800 * (attempt + 1))));
                }
                Err(e) => {
                    last = e;
                    if attempt == 2 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(800 * (attempt + 1)));
                }
            }
        }
        Err(last)
    }

    pub fn get(&self, path: &str, query: &[(String, String)]) -> ZResult<Value> {
        self.get_full(path, query).map(|(v, _)| v)
    }

    /// A POST, sent once: Meshy has no idempotency keys, so a create is never repeated by itself.
    pub fn post(&self, path: &str, body: &Value) -> ZResult<Value> {
        let (status, text, retry_after) = self.send("POST", path, &[], Some(body))?;
        if (200..300).contains(&status) { parse(&text) } else { Err(meshy_error(status, &text, retry_after)) }
    }
}

fn parse(text: &str) -> ZResult<Value> {
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(text).map_err(|_| ZettaError::new("INVALID_RESPONSE", "Meshy sent a response that couldn't be read."))
}

/// Meshy's error (`{"message": …}` and the HTTP status) as z3d's: the same codes and exit codes
/// as the Zetta commands, with what to do next.
pub fn meshy_error(status: u16, text: &str, retry_after: Option<Duration>) -> ZettaError {
    let said = serde_json::from_str::<Value>(text).ok().and_then(|v| v["message"].as_str().map(str::to_string)).or_else(|| (!text.trim().is_empty()).then(|| text.trim().chars().take(300).collect::<String>()));
    let message = said.clone().unwrap_or_else(|| format!("Meshy answered {status}."));
    let (code, hint): (&str, Option<String>) = match status {
        400 => ("BAD_REQUEST", Some("Meshy refused the request as sent; nothing was created or charged. Fix what the message names.".into())),
        401 => ("UNAUTHORIZED", Some(format!("Meshy refused the API key (missing, revoked or mistyped). Ask the person to run `z3d connect meshy` with a key from {}.", Provider::Meshy.key_page()))),
        402 => ("INSUFFICIENT_CREDITS", Some("Not enough Meshy credits, a credit limit, or a free Meshy plan (Meshy's API needs a paid plan). `z3d meshy balance` shows the balance; the person tops up on meshy.ai.".into())),
        403 => ("FORBIDDEN", Some("Meshy doesn't allow this: content moderation, a plan restriction, or an input it can't use.".into())),
        404 => ("NOT_FOUND", Some("Meshy keeps API tasks and their files for 3 days (Enterprise: longer); an older task is gone. `z3d meshy task list` shows what's there.".into())),
        409 => ("CONFLICT", None),
        422 => ("VALIDATION_FAILED", Some("Meshy can't work with this input (for rigging: the pose, skeleton or finger option).".into())),
        429 if said.as_deref().is_some_and(|m| m.starts_with("NoMore")) => ("RATE_LIMITED", Some("Too many Meshy tasks are queued or running for the plan. Wait for one to finish, then try again.".into())),
        429 => ("RATE_LIMITED", Some(match retry_after {
            Some(d) => format!("Too many requests; wait {} s and try again.", d.as_secs().max(1)),
            None => "Too many requests; wait a little and try again.".into(),
        })),
        s if s >= 500 => ("SERVER_ERROR", Some("A problem on Meshy's side; try again shortly.".into())),
        _ => ("ERROR", None),
    };
    let mut details = json!({ "service": "meshy" });
    if let Some(d) = retry_after {
        details["retryAfter"] = json!(d.as_secs_f64().ceil() as u64);
    }
    let mut e = ZettaError::new(code, format!("Meshy: {message}")).details(details);
    e.status = status;
    if let Some(h) = hint {
        e = e.hint(h);
    }
    e
}

/// The account's balance (`GET /openapi/v1/balance`; free, and used to check a key).
pub fn balance(api: &Api) -> ZResult<Value> {
    api.get("/openapi/v1/balance", &[])
}

// --------------------------------------------------------------------------------- tasks

/// The kinds of Meshy task, each with its own endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Kind {
    #[value(name = "text-to-3d")]
    TextTo3d,
    #[value(name = "image-to-3d")]
    ImageTo3d,
    #[value(name = "multi-image-to-3d")]
    MultiImageTo3d,
    #[value(name = "remesh")]
    Remesh,
    #[value(name = "retexture")]
    Retexture,
    #[value(name = "rig")]
    Rig,
    #[value(name = "rig-check")]
    RigCheck,
    #[value(name = "animate")]
    Animate,
    #[value(name = "motion")]
    Motion,
    #[value(name = "text-to-image")]
    TextToImage,
    #[value(name = "image-to-image")]
    ImageToImage,
}

impl Kind {
    /// Every kind, in the order an unknown task id is looked for.
    pub const ALL: [Kind; 11] = [Kind::TextTo3d, Kind::ImageTo3d, Kind::MultiImageTo3d, Kind::Retexture, Kind::Remesh, Kind::Rig, Kind::Animate, Kind::RigCheck, Kind::Motion, Kind::TextToImage, Kind::ImageToImage];

    pub fn id(self) -> &'static str {
        match self {
            Kind::TextTo3d => "text-to-3d",
            Kind::ImageTo3d => "image-to-3d",
            Kind::MultiImageTo3d => "multi-image-to-3d",
            Kind::Remesh => "remesh",
            Kind::Retexture => "retexture",
            Kind::Rig => "rig",
            Kind::RigCheck => "rig-check",
            Kind::Animate => "animate",
            Kind::Motion => "motion",
            Kind::TextToImage => "text-to-image",
            Kind::ImageToImage => "image-to-image",
        }
    }

    /// The endpoint (create, list; `/<id>` gets one).
    pub fn path(self) -> &'static str {
        match self {
            Kind::TextTo3d => "/openapi/v2/text-to-3d",
            Kind::ImageTo3d => "/openapi/v1/image-to-3d",
            Kind::MultiImageTo3d => "/openapi/v1/multi-image-to-3d",
            Kind::Remesh => "/openapi/v1/remesh",
            Kind::Retexture => "/openapi/v1/retexture",
            Kind::Rig => "/openapi/v1/rigging",
            Kind::RigCheck => "/openapi/v1/rigging/check",
            Kind::Animate => "/openapi/v1/animations",
            Kind::Motion => "/openapi/v1/text-to-motion",
            Kind::TextToImage => "/openapi/v1/text-to-image",
            Kind::ImageToImage => "/openapi/v1/image-to-image",
        }
    }

    /// The kind a task's `type` field names.
    pub fn from_type(t: &str) -> Option<Kind> {
        Some(match t {
            "text-to-3d-preview" | "text-to-3d-refine" => Kind::TextTo3d,
            "image-to-3d" => Kind::ImageTo3d,
            "multi-image-to-3d" => Kind::MultiImageTo3d,
            "remesh" => Kind::Remesh,
            "retexture" => Kind::Retexture,
            "rig" => Kind::Rig,
            "rig-check" => Kind::RigCheck,
            "animate" => Kind::Animate,
            "text-to-motion" => Kind::Motion,
            "text-to-image" => Kind::TextToImage,
            "image-to-image" => Kind::ImageToImage,
            _ => return None,
        })
    }

    /// Whether its result is a 3D model to import.
    pub fn makes_model(self) -> bool {
        matches!(self, Kind::TextTo3d | Kind::ImageTo3d | Kind::MultiImageTo3d | Kind::Remesh | Kind::Retexture | Kind::Rig | Kind::Animate)
    }
}

fn task_path(kind: Kind, id: &str) -> ZResult<String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(ZettaError::usage(format!("{id:?} isn't a Meshy task id.")));
    }
    Ok(format!("{}/{id}", kind.path()))
}

/// A task, finding its kind when it isn't given (each kind has its own endpoint).
pub fn find_task(api: &Api, id: &str, kind: Option<Kind>) -> ZResult<(Kind, Value, Option<Duration>)> {
    if let Some(k) = kind {
        let (task, wait) = api.get_full(&task_path(k, id)?, &[])?;
        return Ok((task["type"].as_str().and_then(Kind::from_type).unwrap_or(k), task, wait));
    }
    for k in Kind::ALL {
        match api.get_full(&task_path(k, id)?, &[]) {
            Ok((task, wait)) => return Ok((task["type"].as_str().and_then(Kind::from_type).unwrap_or(k), task, wait)),
            Err(e) if e.status == 404 || e.status == 400 => continue,
            Err(e) => return Err(e),
        }
    }
    let mut e = ZettaError::new("NOT_FOUND", format!("There's no Meshy task {id} on this account.")).hint("Meshy keeps API tasks for 3 days (Enterprise: longer). `z3d meshy task list` shows what's there.");
    e.status = 404;
    Err(e)
}

fn is_final(task: &Value) -> bool {
    matches!(task["status"].as_str(), Some("SUCCEEDED" | "FAILED" | "CANCELED"))
}

/// The error for a failed or cancelled task (Meshy refunds them).
pub fn failed(kind: Kind, task: &Value) -> ZettaError {
    let id = task["id"].as_str().unwrap_or("?");
    let status = task["status"].as_str().unwrap_or("FAILED");
    let why = task["task_error"]["message"].as_str().filter(|m| !m.is_empty());
    let message = match why {
        Some(m) => format!("Meshy {} task {id} {}: {m}. Meshy refunds failed tasks.", kind.id(), if status == "CANCELED" { "was cancelled" } else { "failed" }),
        None => format!("Meshy {} task {id} {}. Meshy refunds failed tasks.", kind.id(), if status == "CANCELED" { "was cancelled" } else { "failed" }),
    };
    ZettaError::new("JOB_FAILED", message).details(json!({ "service": "meshy", "id": id, "kind": kind.id(), "status": status, "taskError": task["task_error"] }))
}

/// Waits until a task finishes or `deadline` passes (WAIT_TIMEOUT, exit code 10: it keeps
/// running). Polls at Meshy's Retry-After, or every 5 seconds without one, as its docs say.
pub fn wait_task(api: &Api, kind: Kind, id: &str, deadline: Instant, out: Out) -> ZResult<Value> {
    let path = task_path(kind, id)?;
    let mut last = String::new();
    loop {
        let (task, retry_after) = api.get_full(&path, &[])?;
        let status = task["status"].as_str().unwrap_or("?").to_string();
        let line = match (status.as_str(), task["preceding_tasks"].as_u64(), task["progress"].as_u64()) {
            ("PENDING", Some(q), _) if q > 0 => format!("{id}: PENDING ({q} ahead in the queue)"),
            ("IN_PROGRESS", _, Some(p)) => format!("{id}: IN_PROGRESS ({p}%)"),
            (s, _, _) => format!("{id}: {s}"),
        };
        if line != last {
            out.note(&line);
            last = line;
        }
        if is_final(&task) {
            if status != "SUCCEEDED" {
                return Err(failed(kind, &task));
            }
            return Ok(task);
        }
        let interval = retry_after.unwrap_or(Duration::from_secs(5)).clamp(Duration::from_secs(1), Duration::from_secs(30));
        if Instant::now() + interval > deadline {
            return Err(ZettaError::new("WAIT_TIMEOUT", format!("Stopped waiting for Meshy task {id}; it's still running ({status}).")).details(json!({ "service": "meshy", "id": id, "kind": kind.id(), "status": status, "progress": task["progress"] })).hint(format!(
                "Wait again: `z3d meshy task wait {id} --kind {} --timeout 90s`.",
                kind.id()
            )));
        }
        std::thread::sleep(interval);
    }
}

fn deadline(timeout: Option<&str>) -> ZResult<Instant> {
    Ok(Instant::now() + timeout.map(parse_duration).transpose()?.unwrap_or(Duration::from_secs(24 * 3600)))
}

/// A result file of a task.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    /// What it is: `glb`, `fbx`, `texture-base-color`, `walking-glb`, `image-1`, `thumbnail` …
    pub label: String,
    pub url: String,
    pub ext: String,
}

const MODEL_EXTS: [&str; 10] = ["glb", "fbx", "obj", "mtl", "usdz", "stl", "3mf", "blend", "bvh", "png"];

fn ext_of(url: &str, fallback: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or("");
    match name.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()) => ext.to_ascii_lowercase(),
        _ => fallback.to_string(),
    }
}

fn result_files(prefix: &str, value: &Value, files: &mut Vec<File>) {
    for (key, v) in value.as_object().into_iter().flatten() {
        if v.is_object() {
            result_files(prefix, v, files);
            continue;
        }
        let Some(url) = v.as_str().filter(|u| !u.is_empty()) else { continue };
        let Some(stem) = key.strip_suffix("_url") else { continue };
        let label = match stem {
            "rigged_character_glb" | "animation_glb" => "glb".to_string(),
            "rigged_character_fbx" | "animation_fbx" => "fbx".to_string(),
            "processed_usdz" => "usdz".to_string(),
            "processed_armature_fbx" => "armature-fbx".to_string(),
            "processed_animation_fps_fbx" => "fps-fbx".to_string(),
            "motion" => value["motion_format"].as_str().unwrap_or("motion").to_string(),
            other => format!("{prefix}{}", other.replace('_', "-")),
        };
        let last = label.rsplit('-').next().unwrap_or("").to_string();
        let ext = if MODEL_EXTS.contains(&last.as_str()) { last } else { ext_of(url, "bin") };
        files.push(File { label, url: url.to_string(), ext });
    }
}

/// Every result file a task has, as its kind lays them out.
pub fn task_files(task: &Value) -> Vec<File> {
    let mut files = Vec::new();
    for (key, url) in task["model_urls"].as_object().into_iter().flatten() {
        if let Some(url) = url.as_str().filter(|u| !u.is_empty()) {
            let ext = if key == "pre_remeshed_glb" { "glb".to_string() } else { key.clone() };
            files.push(File { label: key.replace('_', "-"), url: url.to_string(), ext });
        }
    }
    let sets = task["texture_urls"].as_array().cloned().unwrap_or_default();
    for (i, set) in sets.iter().enumerate() {
        for (map, url) in set.as_object().into_iter().flatten() {
            if let Some(url) = url.as_str().filter(|u| !u.is_empty()) {
                let label = if sets.len() > 1 { format!("texture{}-{}", i + 1, map.replace('_', "-")) } else { format!("texture-{}", map.replace('_', "-")) };
                files.push(File { label, url: url.to_string(), ext: ext_of(url, "png") });
            }
        }
    }
    result_files("", &task["result"], &mut files);
    for (i, url) in task["image_urls"].as_array().into_iter().flatten().enumerate() {
        if let Some(url) = url.as_str().filter(|u| !u.is_empty()) {
            files.push(File { label: format!("image-{}", i + 1), url: url.to_string(), ext: ext_of(url, "png") });
        }
    }
    if let Some(url) = task["thumbnail_url"].as_str().filter(|u| !u.is_empty()) {
        files.push(File { label: "thumbnail".into(), url: url.to_string(), ext: ext_of(url, "png") });
    }
    files
}

/// The files to download: `formats` by label (`all`, `textures`, `images` are groups); none
/// given: the main result (the GLB; every picture of an image task; the clip of a motion).
pub fn select(task: &Value, formats: &[String]) -> Vec<File> {
    let files = task_files(task);
    let wanted: Vec<String> = formats.iter().flat_map(|f| f.split(',')).map(|f| f.trim().trim_start_matches('.').to_ascii_lowercase()).filter(|f| !f.is_empty()).collect();
    if wanted.is_empty() {
        if let Some(glb) = files.iter().find(|f| f.label == "glb") {
            return vec![glb.clone()];
        }
        let images: Vec<File> = files.iter().filter(|f| f.label.starts_with("image-")).cloned().collect();
        if !images.is_empty() {
            return images;
        }
        return files.into_iter().filter(|f| f.label != "thumbnail").take(1).collect();
    }
    files
        .into_iter()
        .filter(|f| wanted.iter().any(|w| w == "all" || *w == f.label || (w == "textures" && f.label.starts_with("texture")) || (w == "images" && f.label.starts_with("image-"))))
        .collect()
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

/// `<kind>-<id start>[-<label>].<ext>`.
pub fn local_name(kind: Kind, id: &str, file: &File) -> String {
    let base = format!("{}-{}", kind.id(), slug(&short(id)));
    let label = if file.label == file.ext { String::new() } else { slug(file.label.strip_suffix(&format!("-{}", file.ext)).unwrap_or(&file.label)) };
    if label.is_empty() { format!("{base}.{}", file.ext) } else { format!("{base}-{label}.{}", file.ext) }
}

fn downloader(api: &Api) -> Client {
    // Signed links on Meshy's asset host: fetched without any key.
    Client::anonymous(Profile { name: "meshy".into(), api_url: api.base.clone(), site_url: api.base.clone() })
}

/// Downloads a task's chosen files into `folder`; returns `[{format, path, bytes}]`.
pub fn download_task(api: &Api, kind: Kind, task: &Value, folder: &Path, formats: &[String]) -> ZResult<Vec<Value>> {
    let id = task["id"].as_str().unwrap_or("task");
    if task["status"] != "SUCCEEDED" {
        return Err(ZettaError::new("GEN3D_NOT_READY", format!("Meshy task {id} isn't finished ({}).", task["status"].as_str().unwrap_or("?"))).hint(format!("Wait for it: `z3d meshy task wait {id} --kind {} --timeout 90s`.", kind.id())));
    }
    let files = select(task, formats);
    if files.is_empty() {
        let have: Vec<String> = task_files(task).into_iter().map(|f| f.label).collect();
        let mut e = ZettaError::new("NOT_FOUND", format!("Meshy task {id} has no {} files (it has: {}).", if formats.is_empty() { "result".into() } else { formats.join(", ") }, if have.is_empty() { "none".into() } else { have.join(", ") }));
        e.status = 404;
        return Err(e);
    }
    std::fs::create_dir_all(folder)?;
    let client = downloader(api);
    let mut done = Vec::new();
    for file in &files {
        let path = folder.join(local_name(kind, id, file));
        let bytes = client.download(&file.url, &path)?;
        done.push(json!({ "format": file.label, "path": path.display().to_string(), "bytes": bytes }));
    }
    Ok(done)
}

/// The shape commands print for a task: the main facts, its files, and Meshy's own record.
pub fn summary(kind: Kind, task: &Value) -> Value {
    let files: Vec<Value> = task_files(task).into_iter().map(|f| json!({ "format": f.label, "url": f.url })).collect();
    json!({
        "service": "meshy",
        "id": task["id"],
        "kind": kind.id(),
        "type": task["type"],
        "status": task["status"],
        "progress": task["progress"],
        "credits": task["consumed_credits"],
        "queue": task["preceding_tasks"],
        "error": task["task_error"],
        "files": files,
        "expiresAt": task["expires_at"],
        "task": task,
    })
}

fn next_steps(kind: Kind, id: &str) -> Vec<String> {
    let mut next = Vec::new();
    if kind == Kind::TextTo3d {
        next.push(format!("z3d meshy refine {id} --dry-run"));
    }
    if kind.makes_model() {
        next.push(format!("z3d meshy import {id} --kind {} --name <name> --size <metres>", kind.id()));
    }
    if matches!(kind, Kind::TextTo3d | Kind::ImageTo3d | Kind::MultiImageTo3d | Kind::Remesh | Kind::Retexture) {
        next.push(format!("z3d meshy rig-check {id} --dry-run"));
    }
    if kind == Kind::Rig {
        next.push(format!("z3d meshy animate {id} --action <id> --dry-run"));
    }
    if matches!(kind, Kind::TextToImage | Kind::ImageToImage) {
        next.push(format!("z3d meshy image-to-3d --image-task {id} --dry-run"));
    }
    if kind == Kind::Motion {
        next.push(format!("z3d meshy animate <rig task id> --motion {id} --dry-run"));
    }
    next
}

// -------------------------------------------------------------------------------- inputs

/// Something a command reads: a Meshy task id, an address, or a local file.
enum Source {
    Task(String),
    Url(String),
    File(PathBuf),
}

fn source_of(text: &str) -> ZResult<Source> {
    let t = text.trim();
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("data:") {
        return Ok(Source::Url(t.to_string()));
    }
    let path = Path::new(t);
    if path.is_file() {
        return Ok(Source::File(path.to_path_buf()));
    }
    if t.contains(['/', '\\', '.']) || t.is_empty() {
        return Err(ZettaError::new("FILE_NOT_FOUND", format!("There's no file {t}.")));
    }
    Ok(Source::Task(t.to_string()))
}

fn picture_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// A picture as Meshy reads it: an address as it is, or a local file inline (a data URI).
fn picture(text: &str, what: &str) -> ZResult<String> {
    match source_of(text)? {
        Source::Url(u) => Ok(u),
        Source::File(path) => {
            let bytes = std::fs::read(&path)?;
            let mime = picture_mime(&bytes).ok_or_else(|| ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{} ({what}) isn't a PNG, JPEG or WebP picture.", path.display())))?;
            if bytes.len() > MAX_IMAGE_BYTES {
                return Err(ZettaError::new("FILE_TOO_LARGE", format!("{} ({what}) is over Meshy's 20 MB limit for pictures.", path.display())));
            }
            Ok(format!("data:{mime};base64,{}", base64_encode(&bytes)))
        }
        Source::Task(t) => Err(ZettaError::new("FILE_NOT_FOUND", format!("{what}: there's no file {t} (give a PNG, JPEG or WebP file, or an https address)."))),
    }
}

/// A model input: `input_task_id` for a task, `model_url` for an address or a local file (inline,
/// application/octet-stream, as Meshy takes it, up to 100 MB).
fn model_input(text: &str, exts: &[&str], body: &mut Map<String, Value>) -> ZResult<()> {
    match source_of(text)? {
        Source::Task(id) => {
            body.insert("input_task_id".into(), json!(id));
        }
        Source::Url(u) => {
            body.insert("model_url".into(), json!(u));
        }
        Source::File(path) => {
            let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if !exts.contains(&ext.as_str()) {
                return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{} isn't a model Meshy takes here ({}).", path.display(), exts.join(", "))));
            }
            let bytes = std::fs::read(&path)?;
            if bytes.len() > MAX_MODEL_BYTES {
                return Err(ZettaError::new("FILE_TOO_LARGE", format!("{} is over 100 MB, Meshy's limit for a model sent inline. Give an https address to it instead (up to 400 MB).", path.display())));
            }
            body.insert("model_url".into(), json!(format!("data:application/octet-stream;base64,{}", base64_encode(&bytes))));
        }
    }
    Ok(())
}

/// The request with inline files shortened (for dry runs).
fn abbreviate(v: &Value) -> Value {
    match v {
        Value::String(s) if s.starts_with("data:") && s.len() > 100 => {
            let head = s.split(',').next().unwrap_or("data:");
            json!(format!("{head},… ({} KB inline)", s.len() * 3 / 4 / 1024))
        }
        Value::Array(a) => Value::Array(a.iter().map(abbreviate).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), abbreviate(v))).collect()),
        other => other.clone(),
    }
}

// ------------------------------------------------------------------------------- building

/// What a request needs fixed, all at once.
#[derive(Default)]
struct Check {
    problems: Vec<String>,
    notes: Vec<String>,
}

impl Check {
    fn fail(&mut self, problem: impl Into<String>) {
        self.problems.push(problem.into());
    }
    fn note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
    }
    fn done(self) -> ZResult<Vec<String>> {
        if self.problems.is_empty() {
            Ok(self.notes)
        } else {
            Err(ZettaError::new("INVALID_INPUT", format!("These options don't work with Meshy: {}", self.problems.join(" "))).details(json!({ "service": "meshy", "problems": self.problems })))
        }
    }
}

fn line(code: &str, label: impl Into<String>, credits: u64) -> Value {
    json!({ "code": code, "label": label.into(), "credits": credits })
}

fn prompt_ok(c: &mut Check, flag: &str, text: &str, max: usize) {
    if text.trim().is_empty() {
        c.fail(format!("{flag} is empty."));
    } else if text.chars().count() > max {
        c.fail(format!("{flag} is longer than Meshy's {max} characters."));
    }
}

/// Mesh options of Text to 3D, Image to 3D and Multi-Image to 3D.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct MeshOpts {
    /// Geometry detail: standard (default), 2k or 4k (Ultra, +5 credits; 2k needs meshy-7.1/latest
    /// or meshy-7, 4k needs meshy-7.1/latest).
    #[arg(long, value_parser = ["standard", "2k", "4k"])]
    pub geometry: Option<String>,
    /// Remesh after generating (the default only on meshy-6-lite). Needed for --quads and --polycount
    /// on the standard models, so those turn it on.
    #[arg(long)]
    pub remesh: bool,
    /// Don't remesh (the highest-quality raw mesh).
    #[arg(long, conflicts_with = "remesh")]
    pub no_remesh: bool,
    /// Quad topology instead of triangles (remeshed standard models only).
    #[arg(long)]
    pub quads: bool,
    /// Target face count: 100–300,000 remeshed (default 30,000); meshy-t2 100–15,000 (default
    /// 4,000); meshy-t2.5 100–30,000 (default 15,000).
    #[arg(long, value_name = "N")]
    pub polycount: Option<u64>,
    /// A preset density instead of --polycount: ultra, high, medium or low.
    #[arg(long, value_parser = ["ultra", "high", "medium", "low"])]
    pub decimation: Option<String>,
    /// A-pose or T-pose for characters you'll rig.
    #[arg(long, value_parser = ["a-pose", "t-pose"])]
    pub pose: Option<String>,
}

/// Output options the generation tasks share.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct OutputOpts {
    /// Only make these formats (repeat; faster): glb, obj, fbx, stl, usdz, 3mf. Default: all but 3mf.
    #[arg(long, value_name = "FORMAT", value_parser = ["glb", "obj", "fbx", "stl", "usdz", "3mf"])]
    pub target_format: Vec<String>,
    /// Let Meshy estimate the real-world height and resize the model.
    #[arg(long)]
    pub auto_size: bool,
    /// With --auto-size: put the origin at the bottom (default) or the center.
    #[arg(long, value_parser = ["bottom", "center"])]
    pub origin: Option<String>,
    /// Also render a thumbnail with a transparent background.
    #[arg(long)]
    pub alpha_thumbnail: bool,
    /// Have Meshy screen the prompt and pictures for harmful content first.
    #[arg(long)]
    pub moderation: bool,
}

/// Texturing options: Text to 3D refine, and Image(s) to 3D.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct TextureOpts {
    /// Describe the texture (up to 800 characters).
    #[arg(long, value_name = "TEXT")]
    pub texture_prompt: Option<String>,
    /// A picture to texture from (file or address). Multi-image to 3D takes 1–4 (repeat).
    #[arg(long, value_name = "PICTURE")]
    pub texture_image: Vec<String>,
    /// PBR maps too (metallic, roughness, normal).
    #[arg(long)]
    pub pbr: bool,
    /// Texture resolution: 2k (default), 4k or 8k (8k costs 5 more; 4k/8k need the meshy-7 or
    /// meshy-6 texture model).
    #[arg(long, value_parser = ["2k", "4k", "8k"])]
    pub texture_resolution: Option<String>,
    /// The texture model: meshy-7 (PBR, up to 8K), meshy-6, meshy-6-lite (2K), meshy-n1 (2K base
    /// colour from reference pictures only), or latest (refine only).
    #[arg(long, value_parser = TEXTURE_MODELS)]
    pub texture_model: Option<String>,
    /// Keep the highlights and shadows in the base colour (Meshy removes them by default; only
    /// the meshy-6 texture model uses this).
    #[arg(long)]
    pub keep_lighting: bool,
}

impl TextureOpts {
    fn any(&self) -> bool {
        self.texture_prompt.is_some() || !self.texture_image.is_empty() || self.pbr || self.texture_resolution.is_some() || self.texture_model.is_some() || self.keep_lighting
    }
}

/// The mesh model and whether it's Smart Topology.
fn mesh_model(model: Option<&str>, smart_flag: bool, c: &mut Check) -> (Option<String>, bool, String) {
    let smart_model = model.is_some_and(|m| m.starts_with("meshy-t2"));
    let smart = smart_flag || smart_model;
    if smart_flag && model.is_some_and(|m| !m.starts_with("meshy-t2")) {
        c.fail("--smart-topology runs on meshy-t2 or meshy-t2.5, not the standard models.");
    }
    let effective = model.map(str::to_string).unwrap_or_else(|| if smart { "meshy-t2.5".into() } else { "latest".into() });
    (model.map(str::to_string), smart, effective)
}

fn apply_mesh(body: &mut Map<String, Value>, m: &MeshOpts, model: &str, smart: bool, multi: bool, c: &mut Check) {
    match m.geometry.as_deref() {
        Some("2k") if !matches!(model, "meshy-7.1" | "latest" | "meshy-7") => c.fail("--geometry 2k needs meshy-7.1 (latest) or meshy-7."),
        Some("4k") if multi => c.fail("Multi-image to 3D takes --geometry standard or 2k, not 4k."),
        Some("4k") if !matches!(model, "meshy-7.1" | "latest") => c.fail("--geometry 4k needs meshy-7.1 (latest)."),
        _ => {}
    }
    if let Some(g) = &m.geometry {
        body.insert("geometry_resolution".into(), json!(g));
    }
    let lite = model == "meshy-6-lite";
    let remesh = if smart {
        if m.remesh || m.no_remesh {
            c.note("Smart Topology ignores --remesh/--no-remesh.");
        }
        None
    } else if m.no_remesh {
        Some(false)
    } else if m.remesh {
        Some(true)
    } else if (m.quads || m.polycount.is_some()) && !lite {
        c.note("Remeshing turned on: --quads and --polycount apply only to a remeshed model.");
        Some(true)
    } else {
        None
    };
    if let Some(r) = remesh {
        body.insert("should_remesh".into(), json!(r));
    }
    let remeshed = remesh.unwrap_or(lite);
    if m.quads {
        if smart {
            c.fail("--quads isn't available with Smart Topology (triangles only).");
        } else if !remeshed {
            c.fail("--quads needs remeshing (drop --no-remesh).");
        }
        body.insert("topology".into(), json!("quad"));
    }
    if let Some(n) = m.polycount {
        let (lo, hi) = match model {
            "meshy-t2" if smart => (100, 15_000),
            "meshy-t2.5" if smart => (100, 30_000),
            _ => (100, 300_000),
        };
        if !(lo..=hi).contains(&n) {
            c.fail(format!("--polycount {n} is outside {lo}–{hi} for {model}."));
        }
        if !smart && !remeshed {
            c.fail("--polycount needs remeshing (drop --no-remesh).");
        }
        body.insert("target_polycount".into(), json!(n));
    }
    if let Some(d) = &m.decimation {
        if smart {
            c.note("Smart Topology ignores --decimation.");
        } else {
            if m.polycount.is_some() {
                c.note("--decimation wins over --polycount (Meshy ignores the count).");
            }
            body.insert("decimation_mode".into(), json!(match d.as_str() { "ultra" => 1, "high" => 2, "medium" => 3, _ => 4 }));
        }
    }
    if let Some(p) = &m.pose {
        body.insert("pose_mode".into(), json!(p));
    }
}

fn apply_output(body: &mut Map<String, Value>, o: &OutputOpts, sizing: bool, c: &mut Check) {
    if !o.target_format.is_empty() {
        body.insert("target_formats".into(), json!(o.target_format));
    }
    if sizing {
        if o.auto_size {
            body.insert("auto_size".into(), json!(true));
        }
        if let Some(origin) = &o.origin {
            if !o.auto_size {
                c.fail("--origin goes with --auto-size.");
            }
            body.insert("origin_at".into(), json!(origin));
        }
    }
    if o.alpha_thumbnail {
        body.insert("alpha_thumbnail".into(), json!(true));
    }
    if o.moderation {
        body.insert("moderation".into(), json!(true));
    }
}

/// Text to 3D, preview (the mesh).
pub fn build_preview(prompt: &str, model: Option<&str>, smart_flag: bool, mesh: &MeshOpts, output: &OutputOpts) -> ZResult<(Value, Vec<Value>, Vec<String>)> {
    let mut c = Check::default();
    prompt_ok(&mut c, "--prompt", prompt, MAX_PROMPT);
    let (model, smart, effective) = mesh_model(model, smart_flag, &mut c);
    let mut body = Map::new();
    body.insert("mode".into(), json!("preview"));
    body.insert("prompt".into(), json!(prompt.trim()));
    if smart {
        body.insert("model_type".into(), json!("smart-topology"));
    }
    if let Some(m) = &model {
        body.insert("ai_model".into(), json!(m));
    }
    apply_mesh(&mut body, mesh, &effective, smart, false, &mut c);
    apply_output(&mut body, output, true, &mut c);
    let mut lines = vec![line("preview", format!("Text to 3D preview ({effective})"), price::mesh(&effective))];
    if matches!(mesh.geometry.as_deref(), Some("2k" | "4k")) {
        lines.push(line("ultra_geometry", "Ultra geometry", price::ULTRA_GEOMETRY));
    }
    let notes = c.done()?;
    Ok((Value::Object(body), lines, notes))
}

/// Text to 3D, refine (the texture on a finished preview).
pub fn build_refine(preview_id: &str, t: &TextureOpts, output: &OutputOpts, sizing: bool) -> ZResult<(Value, Vec<Value>, Vec<String>)> {
    let mut c = Check::default();
    let mut body = Map::new();
    body.insert("mode".into(), json!("refine"));
    body.insert("preview_task_id".into(), json!(preview_id));
    let model = t.texture_model.as_deref();
    let n1 = model == Some("meshy-n1");
    if t.pbr {
        if n1 {
            c.fail("meshy-n1 makes base colour only: no --pbr.");
        }
        body.insert("enable_pbr".into(), json!(true));
    }
    if let Some(r) = &t.texture_resolution {
        if r != "2k" && (n1 || model == Some("meshy-6-lite")) {
            c.fail(format!("--texture-resolution {r} needs the meshy-7, meshy-6 or latest texture model."));
        }
        body.insert("texture_resolution".into(), json!(r));
    }
    if t.texture_prompt.is_some() && !t.texture_image.is_empty() {
        c.fail("Give --texture-prompt or --texture-image, not both.");
    }
    if t.texture_image.len() > 1 {
        c.fail("Refine takes one --texture-image.");
    }
    if let Some(p) = &t.texture_prompt {
        prompt_ok(&mut c, "--texture-prompt", p, MAX_PROMPT);
        if n1 {
            c.fail("meshy-n1 textures from a picture, not a prompt: use --texture-image.");
        }
        body.insert("texture_prompt".into(), json!(p.trim()));
    }
    if let Some(i) = t.texture_image.first() {
        match picture(i, "--texture-image") {
            Ok(url) => {
                body.insert("texture_image_url".into(), json!(url));
            }
            Err(e) => c.fail(e.message),
        }
    }
    if let Some(m) = model {
        body.insert("ai_model".into(), json!(m));
    }
    if t.keep_lighting {
        if n1 || model == Some("meshy-6-lite") {
            c.fail("--keep-lighting works only with the meshy-6 texture model.");
        }
        body.insert("remove_lighting".into(), json!(false));
    }
    apply_output(&mut body, output, sizing, &mut c);
    let r = t.texture_resolution.as_deref();
    let lines = vec![line("refine", format!("Text to 3D refine ({})", r.unwrap_or("2k")), price::texture(r))];
    let notes = c.done()?;
    Ok((Value::Object(body), lines, notes))
}

/// Image to 3D (one picture) or Multi-Image to 3D (1–4 pictures).
pub fn build_image(a: &ImageTo3dArgs, multi: bool) -> ZResult<(Value, Vec<Value>, Vec<String>)> {
    let mut c = Check::default();
    let mut body = Map::new();
    match (&a.image_task, a.image.is_empty()) {
        (Some(_), false) => c.fail("Give --image or --image-task, not both."),
        (None, true) => c.fail("Give --image (a file or address) or --image-task (a Text to Image or Image to Image task)."),
        _ => {}
    }
    if let Some(t) = &a.image_task {
        body.insert("input_task_id".into(), json!(t));
    }
    if !multi && a.image.len() > 1 {
        c.fail("Image to 3D takes one --image; use multi-image-to-3d for several views.");
    }
    if multi && a.image.len() > 4 {
        c.fail("Multi-image to 3D takes 1–4 pictures.");
    }
    let mut urls = Vec::new();
    for i in &a.image {
        match picture(i, "--image") {
            Ok(u) => urls.push(u),
            Err(e) => c.fail(e.message),
        }
    }
    if !urls.is_empty() {
        if multi {
            body.insert("image_urls".into(), json!(urls));
        } else {
            body.insert("image_url".into(), json!(urls[0]));
        }
    }
    if multi && (a.smart_topology || a.model.as_deref().is_some_and(|m| m.starts_with("meshy-t2"))) {
        c.fail("Multi-image to 3D has no Smart Topology (meshy-t2, meshy-t2.5).");
    }
    let (model, smart, effective) = mesh_model(a.model.as_deref(), a.smart_topology && !multi, &mut c);
    if smart {
        body.insert("model_type".into(), json!("smart-topology"));
    }
    if let Some(m) = &model {
        body.insert("ai_model".into(), json!(m));
    }
    apply_mesh(&mut body, &a.mesh, &effective, smart, multi, &mut c);
    let t = &a.texture;
    let textured = !a.no_texture;
    if !textured {
        body.insert("should_texture".into(), json!(false));
        if t.any() {
            c.fail("--no-texture can't go with texture options.");
        }
    }
    let tm = t.texture_model.as_deref();
    let n1 = tm == Some("meshy-n1");
    if let Some(m) = tm {
        if m == "latest" {
            c.fail("Image to 3D names its texture model: meshy-7, meshy-6, meshy-6-lite or meshy-n1.");
        }
        if multi && textured && !matches!(m, "meshy-7" | "meshy-n1") {
            c.fail("Multi-image to 3D textures with meshy-7 or meshy-n1.");
        }
        body.insert("texture_model".into(), json!(m));
    }
    if t.pbr {
        if n1 {
            c.fail("meshy-n1 makes base colour only: no --pbr.");
        }
        body.insert("enable_pbr".into(), json!(true));
    }
    if let Some(r) = &t.texture_resolution {
        let lite_default = effective == "meshy-6-lite" && tm.is_none();
        if r != "2k" && (n1 || tm == Some("meshy-6-lite") || lite_default) {
            c.fail(format!("--texture-resolution {r} needs the meshy-7 or meshy-6 texture model (add --texture-model meshy-7)."));
        }
        body.insert("texture_resolution".into(), json!(r));
    }
    if let Some(p) = &t.texture_prompt {
        prompt_ok(&mut c, "--texture-prompt", p, MAX_PROMPT);
        if n1 {
            c.fail("meshy-n1 textures from pictures, not a prompt.");
        }
        if !t.texture_image.is_empty() {
            c.fail("Give --texture-prompt or --texture-image, not both.");
        }
        body.insert("texture_prompt".into(), json!(p.trim()));
    }
    let max_texture_images = if multi { 4 } else { 1 };
    if t.texture_image.len() > max_texture_images {
        c.fail(format!("Up to {max_texture_images} --texture-image here."));
    }
    let mut texture_urls = Vec::new();
    for i in &t.texture_image {
        match picture(i, "--texture-image") {
            Ok(u) => texture_urls.push(u),
            Err(e) => c.fail(e.message),
        }
    }
    match texture_urls.len() {
        0 => {}
        1 => {
            body.insert("texture_image_url".into(), json!(texture_urls[0]));
        }
        _ => {
            body.insert("texture_image_urls".into(), json!(texture_urls));
        }
    }
    if a.keep_pre_remesh {
        body.insert("save_pre_remeshed_model".into(), json!(true));
    }
    if a.no_enhance {
        if smart || !matches!(effective.as_str(), "meshy-6" | "meshy-7.1" | "latest") {
            c.fail("--no-enhance works on meshy-6 and meshy-7.1 (latest) only.");
        }
        body.insert("image_enhancement".into(), json!(false));
    }
    if t.keep_lighting {
        body.insert("remove_lighting".into(), json!(false));
    }
    apply_output(&mut body, &a.output, true, &mut c);
    if a.multi_view_thumbnails {
        body.insert("multi_view_thumbnails".into(), json!(true));
    }
    let what = if multi { "Multi-image to 3D" } else { "Image to 3D" };
    let mut lines = vec![line("mesh", format!("{what} mesh ({effective})"), price::mesh(&effective))];
    if matches!(a.mesh.geometry.as_deref(), Some("2k" | "4k")) {
        lines.push(line("ultra_geometry", "Ultra geometry", price::ULTRA_GEOMETRY));
    }
    if textured {
        let r = t.texture_resolution.as_deref();
        lines.push(line("texture", format!("Texture ({})", r.unwrap_or("2k")), price::texture(r)));
    }
    let notes = c.done()?;
    Ok((Value::Object(body), lines, notes))
}

// ------------------------------------------------------------------------------- commands

#[derive(clap::Args, Clone, Debug)]
pub struct MeshyArgs {
    /// Print JSON (always, when stdout isn't a terminal).
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: MeshyCommand,
}

#[derive(clap::Subcommand, Clone, Debug)]
pub enum MeshyCommand {
    /// The Meshy account's credit balance (free).
    Balance,
    /// Text to 3D: a mesh from a prompt (Meshy's preview stage; 20 credits, 5 on meshy-6-lite and
    /// Smart Topology). Add --refine to texture it straight after (+10, 8K +15).
    #[command(name = "text-to-3d")]
    TextTo3d(Box<TextTo3dArgs>),
    /// Text to 3D refine: textures a finished preview (10 credits; 8K 15).
    Refine(Box<RefineArgs>),
    /// Image to 3D: a model from one picture (mesh 20, or 5 on meshy-6-lite/Smart Topology; texture +10, 8K +15).
    #[command(name = "image-to-3d")]
    ImageTo3d(Box<ImageTo3dArgs>),
    /// Multi-image to 3D: a model from 1–4 views of one object, the front first (prices as image-to-3d).
    #[command(name = "multi-image-to-3d")]
    MultiImageTo3d(Box<ImageTo3dArgs>),
    /// Remesh: new topology for a model, to a face count or as quads (5 credits).
    Remesh(Box<RemeshArgs>),
    /// Retexture: a new texture on a model from a prompt or a picture (10 credits; 8K 15).
    Retexture(Box<RetextureArgs>),
    /// Rigging check: can Meshy rig and animate this model, and as biped or quadruped (1 credit).
    #[command(name = "rig-check")]
    RigCheck(Box<RigCheckArgs>),
    /// Rigging: a skeleton for a humanoid or four-legged character, with walking and running clips (5 credits).
    Rig(Box<RigArgs>),
    /// The animation library: preset actions to apply with `animate` (free).
    Animations(AnimationsArgs),
    /// Animation: preset actions (1–10, 3 credits each) or a Text to Motion clip on a rigged character.
    Animate(Box<AnimateArgs>),
    /// Text to Motion: an animation clip from a prompt, for `animate --motion` (prime 10 credits, swift 3).
    Motion(Box<MotionArgs>),
    /// Text to Image: a picture from a prompt, e.g. a concept to make a model from (3–9 credits by model).
    #[command(name = "text-to-image")]
    TextToImage(Box<TextToImageArgs>),
    /// Image to Image: a picture from 1–5 reference pictures and a prompt (3–12 credits by model).
    #[command(name = "image-to-image")]
    ImageToImage(Box<ImageToImageArgs>),
    /// Meshy tasks: get one, wait for one, list them (free).
    #[command(subcommand)]
    Task(TaskCommand),
    /// Download a finished task's files (free).
    Download(DownloadArgs),
    /// Bring a finished model into the game in this folder: downloaded, sized, standing on the floor (free).
    Import(MeshyImportArgs),
}

/// The flags every paid Meshy command takes.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct Paid {
    /// When downloading (--out): these files (repeat): glb, fbx, obj, usdz, textures, images, all …
    #[arg(long, value_name = "FORMAT")]
    pub format: Vec<String>,
    #[command(flatten)]
    pub spend: SpendArgs,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct TextTo3dArgs {
    /// What to make (up to 800 characters).
    #[arg(short = 'p', long)]
    pub prompt: String,
    /// The model: latest (meshy-7.1, default), meshy-7.1, meshy-6, meshy-6-lite, meshy-7 (retiring
    /// 2026-12-31), or Smart Topology's meshy-t2 / meshy-t2.5 (clean low-poly topology).
    #[arg(long, value_parser = MESH_MODELS)]
    pub model: Option<String>,
    /// Smart Topology: clean game-ready topology (meshy-t2.5 unless --model meshy-t2).
    #[arg(long)]
    pub smart_topology: bool,
    #[command(flatten)]
    pub mesh: MeshOpts,
    #[command(flatten)]
    pub output: OutputOpts,
    /// Texture it too: waits for the preview, then starts the refine (priced and confirmed together).
    #[arg(long)]
    pub refine: bool,
    #[command(flatten)]
    pub texture: TextureOpts,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct RefineArgs {
    /// The finished preview task (from text-to-3d).
    pub preview: String,
    #[command(flatten)]
    pub texture: TextureOpts,
    #[command(flatten)]
    pub output: OutputOpts,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct ImageTo3dArgs {
    /// The picture (a PNG, JPEG or WebP file, sent inline, or an address). Multi-image: 1–4, the front first.
    #[arg(short = 'i', long, value_name = "PICTURE")]
    pub image: Vec<String>,
    /// Instead of --image: a finished Text to Image or Image to Image task.
    #[arg(long, value_name = "TASK")]
    pub image_task: Option<String>,
    /// The model: latest (meshy-7.1, default), meshy-7.1, meshy-6, meshy-6-lite, meshy-7, or
    /// (image-to-3d only) Smart Topology's meshy-t2 / meshy-t2.5.
    #[arg(long, value_parser = MESH_MODELS)]
    pub model: Option<String>,
    /// Smart Topology (image-to-3d only): clean game-ready topology, meshy-t2.5 by default.
    #[arg(long)]
    pub smart_topology: bool,
    #[command(flatten)]
    pub mesh: MeshOpts,
    /// An untextured mesh (cheaper).
    #[arg(long)]
    pub no_texture: bool,
    #[command(flatten)]
    pub texture: TextureOpts,
    /// With remeshing: also keep the GLB from before it.
    #[arg(long)]
    pub keep_pre_remesh: bool,
    /// Use the picture as it is (Meshy enhances it by default; meshy-6 and meshy-7.1 only).
    #[arg(long)]
    pub no_enhance: bool,
    /// Also render front, right, back and left thumbnails.
    #[arg(long)]
    pub multi_view_thumbnails: bool,
    #[command(flatten)]
    pub output: OutputOpts,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct RemeshArgs {
    /// The model: a Meshy task id, a model file (GLB, glTF, OBJ, FBX, STL; up to 100 MB) or an address.
    pub source: String,
    /// Quad-dominant topology (default: triangles).
    #[arg(long)]
    pub quads: bool,
    /// Target face count, 100–300,000 (Meshy's default 30,000).
    #[arg(long, value_name = "N")]
    pub polycount: Option<u64>,
    /// A preset density instead of --polycount: ultra, high, medium or low.
    #[arg(long, value_parser = ["ultra", "high", "medium", "low"])]
    pub decimation: Option<String>,
    /// Formats to make (repeat): glb (default), fbx, obj, usdz, blend, stl, 3mf.
    #[arg(long, value_name = "FORMAT", value_parser = ["glb", "fbx", "obj", "usdz", "blend", "stl", "3mf"])]
    pub target_format: Vec<String>,
    /// Also render a thumbnail with a transparent background.
    #[arg(long)]
    pub alpha_thumbnail: bool,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct RetextureArgs {
    /// The model: a Meshy task id, a model file (GLB, glTF, OBJ, FBX, STL; up to 100 MB) or an address.
    pub source: String,
    /// Describe the new look (up to 800 characters).
    #[arg(short = 'p', long)]
    pub prompt: Option<String>,
    /// A picture of the look to copy (file or address).
    #[arg(long, value_name = "PICTURE")]
    pub style_image: Option<String>,
    /// Instead: 1–4 views of the look, the front first (repeat; needs --model meshy-7 or meshy-n1).
    #[arg(long, value_name = "PICTURE")]
    pub view_image: Vec<String>,
    /// The texture model: latest (meshy-7, default), meshy-7, meshy-6, meshy-6-lite, meshy-n1.
    #[arg(long, value_parser = TEXTURE_MODELS)]
    pub model: Option<String>,
    /// Keep the model's own UV layout.
    #[arg(long)]
    pub keep_uv: bool,
    /// PBR maps too (metallic, roughness, normal).
    #[arg(long)]
    pub pbr: bool,
    /// 2k (default), 4k or 8k (8k costs 15; 4k/8k need meshy-6, meshy-7 or latest).
    #[arg(long, value_parser = ["2k", "4k", "8k"])]
    pub texture_resolution: Option<String>,
    /// Keep baked highlights and shadows (meshy-6 at 2k/4k only).
    #[arg(long)]
    pub keep_lighting: bool,
    /// Formats to make (repeat): glb, obj, fbx, stl, usdz, 3mf. Default: all but 3mf.
    #[arg(long, value_name = "FORMAT", value_parser = ["glb", "obj", "fbx", "stl", "usdz", "3mf"])]
    pub target_format: Vec<String>,
    /// Also render a thumbnail with a transparent background.
    #[arg(long)]
    pub alpha_thumbnail: bool,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct RigCheckArgs {
    /// A finished Meshy task with a model (text-to-3d, image-to-3d, remesh, retexture …).
    pub task: String,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct RigArgs {
    /// The character: a Meshy task id, a .glb file (facing +Z; up to 100 MB) or an address of one.
    /// At most 380,000 triangles (remesh first if more).
    pub source: String,
    /// A four-legged character (default: biped).
    #[arg(long)]
    pub quadruped: bool,
    /// Its height in metres (bipeds default to 1.7; quadrupeds keep their own size).
    #[arg(long, value_name = "METRES")]
    pub height: Option<f64>,
    /// Biped skeleton template: meshyrig (default), mixamo, ue5_mannequin, unity_humanoid, max_biped,
    /// maya_human_ik, blender_rigify_basic_human, cc5_hd_neutral_base, daz_genesis9.
    #[arg(long, value_name = "TEMPLATE")]
    pub skeleton: Option<String>,
    /// Finger bones too (bipeds; not with quad-topology models).
    #[arg(long)]
    pub fingers: bool,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct AnimationsArgs {
    /// Match a word in the name or key.
    #[arg(long)]
    pub search: Option<String>,
    /// A category: WalkAndRun, BodyMovements, DailyActions, Fighting, Dancing (bipeds), or an animal (dog, horse …).
    #[arg(long)]
    pub category: Option<String>,
    /// A sub-category.
    #[arg(long)]
    pub sub_category: Option<String>,
    /// Only actions for this rig.
    #[arg(long, value_parser = ["biped", "quadruped"])]
    pub rig: Option<String>,
}

#[derive(clap::Args, Clone, Debug)]
pub struct AnimateArgs {
    /// The finished rigging task.
    pub rig: String,
    /// A preset action id from `z3d meshy animations` (repeat, up to 10: one file, a clip each).
    #[arg(long, value_name = "ID")]
    pub action: Vec<u64>,
    /// Instead: a finished Text to Motion task (bipeds).
    #[arg(long, value_name = "TASK")]
    pub motion: Option<String>,
    /// Re-time the clips to 24, 25, 30 or 60 frames a second.
    #[arg(long, value_parser = ["24", "25", "30", "60"])]
    pub fps: Option<String>,
    /// Also a USDZ of it.
    #[arg(long)]
    pub usdz: bool,
    /// Also the armature alone (FBX).
    #[arg(long)]
    pub armature: bool,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct MotionArgs {
    /// The motion (up to 400 characters).
    #[arg(short = 'p', long)]
    pub prompt: String,
    /// Its length in seconds: 2 to 10, in steps of 0.5.
    #[arg(long, value_name = "SECONDS")]
    pub duration: f64,
    /// prime (default; better, FBX, 10 credits) or swift (faster, BVH, 3 credits).
    #[arg(long, value_parser = ["prime", "swift"])]
    pub mode: Option<String>,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct TextToImageArgs {
    /// What to draw.
    #[arg(short = 'p', long)]
    pub prompt: String,
    /// The image model (credits): nano-banana (3), nano-banana-2 (6), nano-banana-2-lite (3),
    /// nano-banana-2-1 (4), nano-banana-pro (9, Pro plan), gpt-image-2… (9).
    #[arg(long, value_parser = IMAGE_MODELS)]
    pub model: String,
    /// Several views of the subject (not with --aspect).
    #[arg(long)]
    pub multi_view: bool,
    /// A-pose or T-pose (characters).
    #[arg(long, value_parser = ["a-pose", "t-pose"])]
    pub pose: Option<String>,
    /// 1:1 (default), 16:9, 9:16, 4:3, 3:4; 3:2 and 2:3 on gpt-image models only.
    #[arg(long, value_parser = ["1:1", "16:9", "9:16", "4:3", "3:4", "3:2", "2:3"])]
    pub aspect: Option<String>,
    /// A transparent background (RGBA PNG).
    #[arg(long)]
    pub transparent: bool,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Args, Clone, Debug)]
pub struct ImageToImageArgs {
    /// What to make of the pictures.
    #[arg(short = 'p', long)]
    pub prompt: String,
    /// The image model (credits): nano-banana (3), nano-banana-2 (6), nano-banana-2-lite (3),
    /// nano-banana-2-1 (4), nano-banana-pro (9, Pro plan), gpt-image-2… (12).
    #[arg(long, value_parser = IMAGE_MODELS)]
    pub model: String,
    /// A reference picture (file or address; repeat, 1–5).
    #[arg(short = 'i', long, value_name = "PICTURE")]
    pub image: Vec<String>,
    /// Instead of --image: a finished Text to Image or Image to Image task (all its pictures).
    #[arg(long, value_name = "TASK")]
    pub image_task: Option<String>,
    /// Several views of the subject (not with --aspect).
    #[arg(long)]
    pub multi_view: bool,
    /// 1:1 (default), 16:9, 9:16, 4:3, 3:4; 3:2 and 2:3 on gpt-image models only.
    #[arg(long, value_parser = ["1:1", "16:9", "9:16", "4:3", "3:4", "3:2", "2:3"])]
    pub aspect: Option<String>,
    /// A transparent background (RGBA PNG).
    #[arg(long)]
    pub transparent: bool,
    #[command(flatten)]
    pub paid: Paid,
}

#[derive(clap::Subcommand, Clone, Debug)]
pub enum TaskCommand {
    /// A task's status and files.
    Get {
        id: String,
        /// Its kind (found by itself when left out).
        #[arg(long)]
        kind: Option<Kind>,
    },
    /// Wait for a task to finish (exit code 10 if --timeout passes first; it keeps running).
    Wait {
        id: String,
        #[arg(long)]
        kind: Option<Kind>,
        /// Stop waiting after this long (90s, 10m): agents, keep it under the shell's limit.
        #[arg(long, value_name = "DURATION")]
        timeout: Option<String>,
        /// Then download its files into this folder.
        #[arg(long, value_name = "FOLDER")]
        out: Option<PathBuf>,
        /// Which files with --out (repeat): glb, fbx, textures, images, all … (default: the main one).
        #[arg(long, value_name = "FORMAT")]
        format: Vec<String>,
    },
    /// Recent tasks, newest first (Meshy keeps API tasks 3 days).
    List {
        /// Only this kind (default: every kind).
        #[arg(long)]
        kind: Option<Kind>,
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// Up to 100.
        #[arg(long, default_value_t = 10)]
        page_size: u32,
        /// Oldest first.
        #[arg(long)]
        oldest: bool,
    },
}

#[derive(clap::Args, Clone, Debug)]
pub struct DownloadArgs {
    pub id: String,
    #[arg(long)]
    pub kind: Option<Kind>,
    /// The folder to save into.
    #[arg(long, value_name = "FOLDER")]
    pub out: PathBuf,
    /// Which files (repeat): glb, fbx, obj, usdz, stl, textures, images, thumbnail, all … (default: the main one).
    #[arg(long, value_name = "FORMAT")]
    pub format: Vec<String>,
}

#[derive(clap::Args, Clone, Debug)]
pub struct MeshyImportArgs {
    /// A finished Meshy task with a model (text-to-3d, image-to-3d, remesh, retexture, rig, animate …).
    pub id: String,
    #[arg(long)]
    pub kind: Option<Kind>,
    /// Its name in the game (letters, digits and dashes; default: meshy-<id start>).
    #[arg(long)]
    pub name: Option<String>,
    /// Its size in metres: the longest side, or the height with --height (default: as it is).
    #[arg(long, value_name = "METRES")]
    pub size: Option<f64>,
    /// --size is its height (characters and props that stand), not its longest side.
    #[arg(long)]
    pub height: bool,
    /// Turn it to face the right way: forward (as it is), back, left, right, or degrees.
    #[arg(long)]
    pub facing: Option<String>,
    /// Replace a model of the same name.
    #[arg(long)]
    pub force: bool,
}

// ---------------------------------------------------------------------------- the paid path

/// One paid request: priced from the cost table, then confirmed, then created.
struct Job<'a> {
    kind: Kind,
    what: String,
    body: Value,
    lines: Vec<Value>,
    notes: Vec<String>,
    paid: &'a Paid,
}

fn total(lines: &[Value]) -> u64 {
    lines.iter().filter_map(|l| l["credits"].as_u64()).sum()
}

fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Prices and confirms a spend: the balance first (free; it also catches a bad key), then the
/// same rule as Zetta's (`--yes`, or `--max-credits` at or above the price).
fn approve(api: &Api, credits: u64, lines: &[Value], spend: &SpendArgs, what: &str) -> ZResult<Option<u64>> {
    if spend.idempotency_key.is_some() {
        return Err(ZettaError::usage("Meshy's API has no idempotency keys, so --idempotency-key can't make a retry safe. Check `z3d meshy task list` before trying again."));
    }
    let balance = balance(api)?;
    let have = balance["balance"].as_u64();
    if let Some(have) = have
        && have < credits
    {
        let mut e = ZettaError::new("INSUFFICIENT_CREDITS", format!("{what} costs {credits} Meshy credits and the account has {have}.")).details(json!({ "service": "meshy", "credits": credits, "balance": have })).hint("The person tops up on meshy.ai (their own Meshy account); nothing was spent.");
        e.status = 402;
        return Err(e);
    }
    let quote = json!({ "credits": credits, "lines": lines });
    match spend::authorize(credits, &quote, spend, &format!("{what} (Meshy)")) {
        Ok(_) => Ok(have),
        Err(mut e) => {
            if let Some(d) = e.details.as_object_mut() {
                d.insert("service".into(), json!("meshy"));
                d.insert("balance".into(), json!(have));
            }
            Err(e)
        }
    }
}

fn dry_run(job: &Job, extra: Value, out: Out) -> u8 {
    let credits = total(&job.lines);
    let quote = json!({ "lines": job.lines });
    let mut more = json!({ "service": "meshy", "kind": job.kind.id(), "request": abbreviate(&job.body), "notes": job.notes, "balance": "z3d meshy balance", "next": format!("Ask the person; then repeat with --max-credits {credits}.") });
    crate::zetta::generate::merge(&mut more, extra);
    let value = spend::dry_run_value(credits, &quote, more);
    out.result(&value, || format!("{} would cost {credits} Meshy credit{}. Nothing was sent.", job.what, plural(credits)));
    exit::OK
}

fn create(api: &Api, kind: Kind, body: &Value) -> ZResult<String> {
    let created = api.post(kind.path(), body)?;
    created["result"].as_str().map(str::to_string).ok_or_else(|| ZettaError::new("INVALID_RESPONSE", "Meshy didn't say which task it started.").details(json!({ "service": "meshy", "response": created })))
}

/// A task just created, and what it was priced at.
struct Started<'a> {
    kind: Kind,
    id: &'a str,
    credits: u64,
    balance: Option<u64>,
}

/// After a task is created: its id at once, or (--wait / --out) its result.
fn finish(api: &Api, started: Started, paid: &Paid, until: Instant, extra: Value, out: Out) -> ZResult<u8> {
    let Started { kind, id, credits, balance } = started;
    let waiting = paid.wait.wait || paid.wait.out.is_some();
    if !waiting {
        let mut value = json!({ "service": "meshy", "id": id, "kind": kind.id(), "status": "PENDING", "credits": credits, "balanceBefore": balance, "next": format!("z3d meshy task wait {id} --kind {} --timeout 90s", kind.id()) });
        crate::zetta::generate::merge(&mut value, extra);
        out.result(&value, || format!("Started Meshy {} task {id} ({credits} credit{}). Wait for it: `z3d meshy task wait {id} --kind {} --timeout 90s`.", kind.id(), plural(credits), kind.id()));
        return Ok(exit::OK);
    }
    let task = wait_task(api, kind, id, until, out)?;
    let mut value = summary(kind, &task);
    value["balanceBefore"] = json!(balance);
    value["next"] = json!(next_steps(kind, id));
    crate::zetta::generate::merge(&mut value, extra);
    if let Some(folder) = &paid.wait.out {
        value["saved"] = json!(download_task(api, kind, &task, folder, &paid.format)?);
    }
    out.result(&value, || done_text(&value));
    Ok(exit::OK)
}

fn done_text(value: &Value) -> String {
    let mut text = format!("Meshy {} task {} is done ({} credits).", value["kind"].as_str().unwrap_or(""), value["id"].as_str().unwrap_or(""), value["credits"].as_u64().unwrap_or(0));
    for f in value["saved"].as_array().into_iter().flatten() {
        text.push_str(&format!("\n  saved: {}", f["path"].as_str().unwrap_or("")));
    }
    for n in value["next"].as_array().into_iter().flatten() {
        text.push_str(&format!("\n  next:  {}", n.as_str().unwrap_or("")));
    }
    text
}

fn run_job(api: &Api, job: Job, out: Out) -> ZResult<u8> {
    for n in &job.notes {
        out.note(&format!("Note: {n}"));
    }
    if job.paid.spend.dry_run {
        return Ok(dry_run(&job, json!({}), out));
    }
    let credits = total(&job.lines);
    let until = deadline(job.paid.wait.timeout.as_deref())?;
    let balance = approve(api, credits, &job.lines, &job.paid.spend, &job.what)?;
    out.note(&format!("Starting {} on Meshy...", job.what));
    let id = create(api, job.kind, &job.body)?;
    finish(api, Started { kind: job.kind, id: &id, credits, balance }, job.paid, until, json!({}), out)
}

// ------------------------------------------------------------------------------ each command

fn text_to_3d(api: &Api, a: &TextTo3dArgs, out: Out) -> ZResult<u8> {
    let (preview, mut lines, mut notes) = build_preview(&a.prompt, a.model.as_deref(), a.smart_topology, &a.mesh, &a.output)?;
    if !a.refine {
        if a.texture.any() {
            return Err(ZettaError::usage("Texture options go with --refine (or `z3d meshy refine <preview id>` later)."));
        }
        return run_job(api, Job { kind: Kind::TextTo3d, what: "Text to 3D preview".into(), body: preview, lines, notes, paid: &a.paid }, out);
    }
    // The refine's own options: target formats, thumbnail and screening; sizing stays on the preview.
    let refine_output = OutputOpts { auto_size: false, origin: None, ..a.output.clone() };
    let (refine_body, refine_lines, refine_notes) = build_refine("<preview task id>", &a.texture, &refine_output, false)?;
    let refine_credits = total(&refine_lines);
    lines.extend(refine_lines);
    notes.extend(refine_notes);
    let job = Job { kind: Kind::TextTo3d, what: "Text to 3D preview and refine".into(), body: preview.clone(), lines, notes, paid: &a.paid };
    for n in &job.notes {
        out.note(&format!("Note: {n}"));
    }
    if a.paid.spend.dry_run {
        return Ok(dry_run(&job, json!({ "refineRequest": abbreviate(&refine_body) }), out));
    }
    let credits = total(&job.lines);
    let until = deadline(a.paid.wait.timeout.as_deref())?;
    let balance = approve(api, credits, &job.lines, &a.paid.spend, &job.what)?;
    out.note("Starting the Text to 3D preview on Meshy...");
    let preview_id = create(api, Kind::TextTo3d, &preview)?;
    out.note(&format!("Waiting for the preview {preview_id} before texturing it..."));
    wait_task(api, Kind::TextTo3d, &preview_id, until, out).map_err(|e| {
        if e.code == "WAIT_TIMEOUT" {
            e.hint(format!(
                "The preview is still running and the refine wasn't started (its {refine_credits} credits aren't spent). Wait: `z3d meshy task wait {preview_id} --kind text-to-3d --timeout 90s`, then `z3d meshy refine {preview_id} --max-credits {refine_credits}` with the same texture options."
            ))
        } else {
            e
        }
    })?;
    let mut body = refine_body;
    body["preview_task_id"] = json!(preview_id);
    out.note("Starting the refine...");
    let id = create(api, Kind::TextTo3d, &body)?;
    finish(api, Started { kind: Kind::TextTo3d, id: &id, credits, balance }, &a.paid, until, json!({ "preview": preview_id }), out)
}

fn remesh_job(a: &RemeshArgs) -> ZResult<Job<'_>> {
    let mut c = Check::default();
    let mut body = Map::new();
    model_input(&a.source, &["glb", "gltf", "obj", "fbx", "stl"], &mut body)?;
    if !a.target_format.is_empty() {
        body.insert("target_formats".into(), json!(a.target_format));
    }
    if a.quads {
        body.insert("topology".into(), json!("quad"));
    }
    if let Some(n) = a.polycount {
        if !(100..=300_000).contains(&n) {
            c.fail(format!("--polycount {n} is outside 100–300,000."));
        }
        body.insert("target_polycount".into(), json!(n));
    }
    if let Some(d) = &a.decimation {
        if a.polycount.is_some() {
            c.note("--decimation wins over --polycount (Meshy ignores the count).");
        }
        body.insert("decimation_mode".into(), json!(match d.as_str() { "ultra" => 1, "high" => 2, "medium" => 3, _ => 4 }));
    }
    if a.alpha_thumbnail {
        body.insert("alpha_thumbnail".into(), json!(true));
    }
    let notes = c.done()?;
    Ok(Job { kind: Kind::Remesh, what: "Remesh".into(), body: Value::Object(body), lines: vec![line("remesh", "Remesh", price::REMESH)], notes, paid: &a.paid })
}

fn retexture_job(a: &RetextureArgs) -> ZResult<Job<'_>> {
    let mut c = Check::default();
    let mut body = Map::new();
    model_input(&a.source, &["glb", "gltf", "obj", "fbx", "stl"], &mut body)?;
    let model = a.model.as_deref();
    let n1 = model == Some("meshy-n1");
    let styles = usize::from(a.prompt.is_some()) + usize::from(a.style_image.is_some()) + usize::from(!a.view_image.is_empty());
    if styles == 0 {
        c.fail("Give --prompt, --style-image or --view-image.");
    }
    if !a.view_image.is_empty() {
        if styles > 1 {
            c.fail("--view-image can't go with --prompt or --style-image.");
        }
        if !matches!(model, Some("meshy-7" | "meshy-n1")) {
            c.fail("--view-image needs --model meshy-7 or meshy-n1.");
        }
        if a.view_image.len() > 4 {
            c.fail("Up to 4 --view-image.");
        }
    }
    if n1 && a.prompt.is_some() && a.style_image.is_none() {
        c.fail("meshy-n1 needs a --style-image with a prompt.");
    }
    if let Some(p) = &a.prompt {
        prompt_ok(&mut c, "--prompt", p, MAX_PROMPT);
        body.insert("text_style_prompt".into(), json!(p.trim()));
    }
    if let Some(i) = &a.style_image {
        match picture(i, "--style-image") {
            Ok(u) => {
                body.insert("image_style_url".into(), json!(u));
            }
            Err(e) => c.fail(e.message),
        }
    }
    if !a.view_image.is_empty() {
        let mut urls = Vec::new();
        for i in &a.view_image {
            match picture(i, "--view-image") {
                Ok(u) => urls.push(u),
                Err(e) => c.fail(e.message),
            }
        }
        body.insert("multiview_image_urls".into(), json!(urls));
    }
    if let Some(m) = model {
        body.insert("ai_model".into(), json!(m));
    }
    if a.keep_uv {
        body.insert("enable_original_uv".into(), json!(true));
    }
    if a.pbr {
        if n1 {
            c.fail("meshy-n1 makes base colour only: no --pbr.");
        }
        body.insert("enable_pbr".into(), json!(true));
    }
    if let Some(r) = &a.texture_resolution {
        if r != "2k" && matches!(model, Some("meshy-n1" | "meshy-6-lite")) {
            c.fail(format!("--texture-resolution {r} needs meshy-6, meshy-7 or latest."));
        }
        body.insert("texture_resolution".into(), json!(r));
    }
    if a.keep_lighting {
        if matches!(model, Some("meshy-n1" | "meshy-6-lite")) {
            c.fail("--keep-lighting works with meshy-6 only.");
        }
        body.insert("remove_lighting".into(), json!(false));
    }
    if !a.target_format.is_empty() {
        body.insert("target_formats".into(), json!(a.target_format));
    }
    if a.alpha_thumbnail {
        body.insert("alpha_thumbnail".into(), json!(true));
    }
    let r = a.texture_resolution.as_deref();
    let notes = c.done()?;
    Ok(Job { kind: Kind::Retexture, what: "Retexture".into(), body: Value::Object(body), lines: vec![line("retexture", format!("Retexture ({})", r.unwrap_or("2k")), price::texture(r))], notes, paid: &a.paid })
}

fn rig_job(a: &RigArgs) -> ZResult<Job<'_>> {
    let mut c = Check::default();
    let mut body = Map::new();
    model_input(&a.source, &["glb"], &mut body)?;
    if a.quadruped {
        body.insert("animation_type".into(), json!("quadruped"));
        if a.skeleton.is_some() || a.fingers {
            c.fail("--skeleton and --fingers are for bipeds.");
        }
    }
    if let Some(h) = a.height {
        if !h.is_finite() || h <= 0.0 {
            c.fail("--height is a height in metres, above 0.");
        }
        body.insert("height_meters".into(), json!(h));
    }
    if let Some(s) = &a.skeleton {
        body.insert("skeleton_template".into(), json!(s));
    }
    if a.fingers {
        body.insert("include_fingers".into(), json!(true));
    }
    let notes = c.done()?;
    Ok(Job { kind: Kind::Rig, what: "Rigging".into(), body: Value::Object(body), lines: vec![line("rig", "Rigging", price::RIG)], notes, paid: &a.paid })
}

fn animate_job(a: &AnimateArgs) -> ZResult<Job<'_>> {
    let mut c = Check::default();
    let mut body = Map::new();
    body.insert("rig_task_id".into(), json!(a.rig));
    let count = match (a.action.len(), &a.motion) {
        (0, None) => {
            c.fail("Give --action (from `z3d meshy animations`) or --motion (a Text to Motion task).");
            0
        }
        (0, Some(m)) => {
            body.insert("motion_task_id".into(), json!(m));
            1
        }
        (_, Some(_)) => {
            c.fail("Give --action or --motion, not both.");
            0
        }
        (1, None) => {
            body.insert("action_id".into(), json!(a.action[0]));
            1
        }
        (n, None) => {
            let mut seen = a.action.clone();
            seen.sort_unstable();
            seen.dedup();
            if seen.len() != n {
                c.fail("Each --action once.");
            }
            if n > 10 {
                c.fail("Up to 10 --action in one request.");
            }
            body.insert("action_ids".into(), json!(a.action));
            n as u64
        }
    };
    let ops = usize::from(a.fps.is_some()) + usize::from(a.usdz) + usize::from(a.armature);
    if ops > 1 {
        c.fail("One of --fps, --usdz or --armature.");
    }
    if let Some(fps) = &a.fps {
        body.insert("post_process".into(), json!({ "operation_type": "change_fps", "fps": fps.parse::<u64>().unwrap_or(30) }));
    } else if a.usdz {
        body.insert("post_process".into(), json!({ "operation_type": "fbx2usdz" }));
    } else if a.armature {
        body.insert("post_process".into(), json!({ "operation_type": "extract_armature" }));
    }
    let label = if a.motion.is_some() { "Animation (a Text to Motion clip, priced as one action)".to_string() } else { format!("Animation ({count} action{})", plural(count)) };
    let notes = c.done()?;
    Ok(Job { kind: Kind::Animate, what: "Animation".into(), body: Value::Object(body), lines: vec![line("animation", label, price::ANIMATION_PER_ACTION * count.max(1))], notes, paid: &a.paid })
}

fn motion_job(a: &MotionArgs) -> ZResult<Job<'_>> {
    let mut c = Check::default();
    prompt_ok(&mut c, "--prompt", &a.prompt, 400);
    let d = a.duration;
    if !(2.0..=10.0).contains(&d) || (d * 2.0).fract() != 0.0 {
        c.fail("--duration is 2 to 10 seconds in steps of 0.5.");
    }
    let mode = a.mode.clone().unwrap_or_else(|| "prime".into());
    let mut body = json!({ "prompt": a.prompt.trim(), "duration": d });
    if a.mode.is_some() {
        body["mode"] = json!(mode);
    }
    let credits = if mode == "swift" { price::MOTION_SWIFT } else { price::MOTION_PRIME };
    let notes = c.done()?;
    Ok(Job { kind: Kind::Motion, what: "Text to Motion".into(), body, lines: vec![line("motion", format!("Text to Motion ({mode})"), credits)], notes, paid: &a.paid })
}

fn image_common(c: &mut Check, body: &mut Map<String, Value>, model: &str, multi_view: bool, aspect: Option<&str>, transparent: bool) {
    body.insert("ai_model".into(), json!(model));
    if multi_view {
        if aspect.is_some() {
            c.fail("--multi-view can't go with --aspect.");
        }
        body.insert("generate_multi_view".into(), json!(true));
    }
    if let Some(r) = aspect {
        if matches!(r, "3:2" | "2:3") && !model.starts_with("gpt-image") {
            c.fail(format!("--aspect {r} is for the gpt-image models only."));
        }
        body.insert("aspect_ratio".into(), json!(r));
    }
    if transparent {
        body.insert("remove_background".into(), json!(true));
    }
}

fn text_to_image_job(a: &TextToImageArgs) -> ZResult<Job<'_>> {
    let mut c = Check::default();
    if a.prompt.trim().is_empty() {
        c.fail("--prompt is empty.");
    }
    let mut body = Map::new();
    body.insert("prompt".into(), json!(a.prompt.trim()));
    image_common(&mut c, &mut body, &a.model, a.multi_view, a.aspect.as_deref(), a.transparent);
    let mut charged = a.model.clone();
    if let Some(p) = &a.pose {
        body.insert("pose_mode".into(), json!(p));
        if a.model == "nano-banana" {
            c.note("With --pose, Meshy makes nano-banana pictures on nano-banana-pro (a Pro plan), so it's priced as that.");
            charged = "nano-banana-pro".into();
        }
        if !a.model.starts_with("gpt-image") && a.aspect.is_some() {
            c.note("With --pose, this model draws 3:4 whatever --aspect says.");
        }
    }
    let notes = c.done()?;
    Ok(Job { kind: Kind::TextToImage, what: "Text to Image".into(), body: Value::Object(body), lines: vec![line("text_to_image", format!("Text to Image ({charged})"), price::image(&charged, false))], notes, paid: &a.paid })
}

fn image_to_image_job(a: &ImageToImageArgs) -> ZResult<Job<'_>> {
    let mut c = Check::default();
    if a.prompt.trim().is_empty() {
        c.fail("--prompt is empty.");
    }
    let mut body = Map::new();
    body.insert("prompt".into(), json!(a.prompt.trim()));
    image_common(&mut c, &mut body, &a.model, a.multi_view, a.aspect.as_deref(), a.transparent);
    match (&a.image_task, a.image.len()) {
        (Some(_), n) if n > 0 => c.fail("Give --image or --image-task, not both."),
        (Some(t), _) => {
            body.insert("input_task_id".into(), json!(t));
        }
        (None, 0) => c.fail("Give --image (1–5 pictures) or --image-task."),
        (None, n) if n > 5 => c.fail("Up to 5 --image."),
        (None, _) => {
            let mut urls = Vec::new();
            for i in &a.image {
                match picture(i, "--image") {
                    Ok(u) => urls.push(u),
                    Err(e) => c.fail(e.message),
                }
            }
            body.insert("reference_image_urls".into(), json!(urls));
        }
    }
    let notes = c.done()?;
    Ok(Job { kind: Kind::ImageToImage, what: "Image to Image".into(), body: Value::Object(body), lines: vec![line("image_to_image", format!("Image to Image ({})", a.model), price::image(&a.model, true))], notes, paid: &a.paid })
}

fn animations(api: &Api, a: &AnimationsArgs, out: Out) -> ZResult<u8> {
    let mut query = Vec::new();
    for (k, v) in [("search", &a.search), ("category", &a.category), ("sub_category", &a.sub_category)] {
        if let Some(v) = v {
            query.push((k.to_string(), v.clone()));
        }
    }
    let library = api.get("/openapi/v1/animations/library", &query)?;
    let items: Vec<Value> = library.as_array().or_else(|| library["result"].as_array()).or_else(|| library["data"].as_array()).cloned().unwrap_or_default();
    let items: Vec<Value> = items.into_iter().filter(|i| a.rig.as_deref().is_none_or(|r| i["rig_type"] == r)).collect();
    let value = json!({ "service": "meshy", "count": items.len(), "actions": items });
    out.result(&value, || {
        let mut lines: Vec<String> = items.iter().map(|i| format!("{:>5}  {:<32} {} / {} ({})", i["action_id"], i["name"].as_str().unwrap_or(""), i["category"].as_str().unwrap_or(""), i["sub_category"].as_str().unwrap_or(""), i["rig_type"].as_str().unwrap_or(""))).collect();
        lines.push(format!("{} action(s). Apply: z3d meshy animate <rig task id> --action <id>", items.len()));
        lines.join("\n")
    });
    Ok(exit::OK)
}

fn task_get(api: &Api, id: &str, kind: Option<Kind>, out: Out) -> ZResult<u8> {
    let (kind, task, _) = find_task(api, id, kind)?;
    let mut value = summary(kind, &task);
    if task["status"] == "SUCCEEDED" {
        value["next"] = json!(next_steps(kind, id));
    } else if !is_final(&task) {
        value["next"] = json!(format!("z3d meshy task wait {id} --kind {} --timeout 90s", kind.id()));
    }
    out.result(&value, || {
        let mut text = format!("Meshy {} task {id}: {}", kind.id(), task["status"].as_str().unwrap_or("?"));
        if let Some(p) = task["progress"].as_u64() {
            text.push_str(&format!(" ({p}%)"));
        }
        for f in task_files(&task) {
            text.push_str(&format!("\n  {:<22} {}", f.label, f.url));
        }
        text
    });
    Ok(exit::OK)
}

fn task_wait(api: &Api, id: &str, kind: Option<Kind>, timeout: Option<&str>, folder: Option<&Path>, formats: &[String], out: Out) -> ZResult<u8> {
    let until = deadline(timeout)?;
    let (kind, task, _) = find_task(api, id, kind)?;
    let task = if is_final(&task) {
        if task["status"] != "SUCCEEDED" {
            return Err(failed(kind, &task));
        }
        task
    } else {
        wait_task(api, kind, id, until, out)?
    };
    let mut value = summary(kind, &task);
    value["next"] = json!(next_steps(kind, id));
    if let Some(folder) = folder {
        value["saved"] = json!(download_task(api, kind, &task, folder, formats)?);
    }
    out.result(&value, || done_text(&value));
    Ok(exit::OK)
}

fn task_list(api: &Api, kind: Option<Kind>, page: u32, page_size: u32, oldest: bool, out: Out) -> ZResult<u8> {
    if page == 0 || page > 255 || page_size == 0 || page_size > 100 {
        return Err(ZettaError::usage("--page is 1–255 and --page-size 1–100."));
    }
    let mut query = vec![("page_num".to_string(), page.to_string()), ("page_size".to_string(), page_size.to_string())];
    query.push(("sort_by".to_string(), if oldest { "+created_at" } else { "-created_at" }.to_string()));
    let kinds: Vec<Kind> = match kind {
        Some(k) => vec![k],
        // Text to Image's list holds Image to Image tasks too.
        None => Kind::ALL.into_iter().filter(|k| *k != Kind::ImageToImage).collect(),
    };
    let mut tasks: Vec<Value> = Vec::new();
    for k in kinds {
        let list = api.get(k.path(), &query)?;
        for task in list.as_array().cloned().unwrap_or_default() {
            let k = task["type"].as_str().and_then(Kind::from_type).unwrap_or(k);
            tasks.push(json!({ "id": task["id"], "kind": k.id(), "type": task["type"], "status": task["status"], "progress": task["progress"], "credits": task["consumed_credits"], "createdAt": task["created_at"], "prompt": task["prompt"], "thumbnailUrl": task["thumbnail_url"] }));
        }
    }
    tasks.sort_by_key(|t| t["createdAt"].as_i64().unwrap_or(0));
    if !oldest {
        tasks.reverse();
    }
    if kind.is_none() {
        tasks.truncate(page_size as usize);
    }
    let value = json!({ "service": "meshy", "count": tasks.len(), "tasks": tasks });
    out.result(&value, || {
        let mut lines: Vec<String> = tasks.iter().map(|t| format!("{}  {:<18} {:<12} {}", t["id"].as_str().unwrap_or(""), t["kind"].as_str().unwrap_or(""), t["status"].as_str().unwrap_or(""), t["prompt"].as_str().unwrap_or(""))).collect();
        if lines.is_empty() {
            lines.push("No Meshy tasks (Meshy keeps API tasks for 3 days).".into());
        }
        lines.join("\n")
    });
    Ok(exit::OK)
}

fn download(api: &Api, a: &DownloadArgs, out: Out) -> ZResult<u8> {
    let (kind, task, _) = find_task(api, &a.id, a.kind)?;
    let saved = download_task(api, kind, &task, &a.out, &a.format)?;
    let value = json!({ "service": "meshy", "id": a.id, "kind": kind.id(), "saved": saved });
    out.result(&value, || {
        let files: Vec<String> = saved.iter().filter_map(|f| f["path"].as_str().map(str::to_string)).collect();
        format!("Downloaded:\n  {}", files.join("\n  "))
    });
    Ok(exit::OK)
}

/// Brings a finished task's model into `game` (the GLB, as `z3d zetta import` places it).
pub fn import_into(api: &Api, game: &Game, a: &MeshyImportArgs, out: Out) -> ZResult<Value> {
    // The placing options are checked before anything is downloaded.
    if let Some(size) = a.size
        && (!size.is_finite() || size <= 0.0)
    {
        return Err(ZettaError::usage("--size is a length in metres, above 0."));
    }
    if a.height && a.size.is_none() {
        return Err(ZettaError::usage("--height says what --size measures; give --size too."));
    }
    if let Some(f) = &a.facing {
        bring::facing_degrees(f)?;
    }
    let (kind, task, _) = find_task(api, &a.id, a.kind)?;
    if !kind.makes_model() {
        return Err(ZettaError::usage(format!("A {} task has no 3D model to import.", kind.id())));
    }
    if task["status"] != "SUCCEEDED" {
        if is_final(&task) {
            return Err(failed(kind, &task));
        }
        return Err(ZettaError::new("GEN3D_NOT_READY", format!("Meshy task {} isn't finished yet ({}).", a.id, task["status"].as_str().unwrap_or("?"))).hint(format!("Wait for it: `z3d meshy task wait {} --kind {} --timeout 90s`, then import it.", a.id, kind.id())));
    }
    let glb = task_files(&task).into_iter().find(|f| f.label == "glb").ok_or_else(|| {
        let mut e = ZettaError::new("NOT_FOUND", format!("Meshy task {} has no GLB.", a.id)).hint(format!("`z3d meshy download {} --kind {} --format all --out <folder>` saves what it has.", a.id, kind.id()));
        e.status = 404;
        e
    })?;
    out.note(&format!("Downloading the GLB of Meshy task {}...", a.id));
    let scratch = game.dir.join(".z3d").join("meshy-import");
    std::fs::create_dir_all(&scratch)?;
    let path = scratch.join("model.glb");
    let fetched = downloader(api).download(&glb.url, &path).and_then(|_| std::fs::read(&path).map_err(ZettaError::from));
    let _ = std::fs::remove_dir_all(&scratch);
    let bytes = fetched?;
    let mut fields = json!({ "task_id": a.id, "kind": kind.id(), "type": task["type"], "credits": task["consumed_credits"], "made_at": task["created_at"] });
    for key in ["prompt", "texture_prompt", "text_style_prompt"] {
        if let Some(p) = task[key].as_str() {
            fields[key] = json!(p);
        }
    }
    let origin = Origin { kind: "meshy", service: Some(("meshy", fields)), ..Origin::default() };
    let args = ImportArgs { source: a.id.clone(), name: a.name.clone(), size: a.size, height: a.height, facing: a.facing.clone(), force: a.force, outfit: None };
    let mut value = bring::place(game, &bytes, &origin, format!("meshy-{}", slug(&short(&a.id))), &args)?;
    value["source"] = json!({ "kind": "meshy", "taskId": a.id, "taskKind": kind.id() });
    Ok(value)
}

fn import(api: &Api, a: &MeshyImportArgs, out: Out) -> ZResult<u8> {
    let game = bring::find_game()?;
    let v = import_into(api, &game, a, out)?;
    out.result(&v, || {
        let size = v["sizeAfter"].as_array().map(|s| s.iter().map(|x| format!("{:.2}", x.as_f64().unwrap_or(0.0))).collect::<Vec<_>>().join(" x ")).unwrap_or_default();
        format!("Brought {} into {} ({size} m, standing on the floor).\nUse it: {}", v["name"].as_str().unwrap_or(""), v["path"].as_str().unwrap_or(""), v["use"].as_str().unwrap_or(""))
    });
    Ok(exit::OK)
}

fn show_balance(api: &Api, out: Out) -> ZResult<u8> {
    let b = balance(api)?;
    let mut value = json!({ "service": "meshy" });
    crate::zetta::generate::merge(&mut value, b.clone());
    out.result(&value, || match b["balance"].as_u64() {
        Some(n) => format!("Meshy balance: {n} credits ({} monthly, {} permanent).", b["monthly_credits"].as_u64().unwrap_or(0), b["permanent_credits"].as_u64().unwrap_or(0)),
        None => pretty(&b),
    });
    Ok(exit::OK)
}

/// Whether a command sends nothing (a dry run), so it works without a key.
fn dry(command: &MeshyCommand) -> bool {
    match command {
        MeshyCommand::TextTo3d(a) => a.paid.spend.dry_run,
        MeshyCommand::Refine(a) => a.paid.spend.dry_run,
        MeshyCommand::ImageTo3d(a) | MeshyCommand::MultiImageTo3d(a) => a.paid.spend.dry_run,
        MeshyCommand::Remesh(a) => a.paid.spend.dry_run,
        MeshyCommand::Retexture(a) => a.paid.spend.dry_run,
        MeshyCommand::RigCheck(a) => a.paid.spend.dry_run,
        MeshyCommand::Rig(a) => a.paid.spend.dry_run,
        MeshyCommand::Animate(a) => a.paid.spend.dry_run,
        MeshyCommand::Motion(a) => a.paid.spend.dry_run,
        MeshyCommand::TextToImage(a) => a.paid.spend.dry_run,
        MeshyCommand::ImageToImage(a) => a.paid.spend.dry_run,
        _ => false,
    }
}

/// Runs a command against `api`.
pub fn execute(api: &Api, command: &MeshyCommand, out: Out) -> ZResult<u8> {
    match command {
        MeshyCommand::Balance => show_balance(api, out),
        MeshyCommand::TextTo3d(a) => text_to_3d(api, a, out),
        MeshyCommand::Refine(a) => {
            let (body, lines, notes) = build_refine(&a.preview, &a.texture, &a.output, true)?;
            run_job(api, Job { kind: Kind::TextTo3d, what: "Text to 3D refine".into(), body, lines, notes, paid: &a.paid }, out)
        }
        MeshyCommand::ImageTo3d(a) => {
            let (body, lines, notes) = build_image(a, false)?;
            run_job(api, Job { kind: Kind::ImageTo3d, what: "Image to 3D".into(), body, lines, notes, paid: &a.paid }, out)
        }
        MeshyCommand::MultiImageTo3d(a) => {
            let (body, lines, notes) = build_image(a, true)?;
            run_job(api, Job { kind: Kind::MultiImageTo3d, what: "Multi-image to 3D".into(), body, lines, notes, paid: &a.paid }, out)
        }
        MeshyCommand::Remesh(a) => run_job(api, remesh_job(a)?, out),
        MeshyCommand::Retexture(a) => run_job(api, retexture_job(a)?, out),
        MeshyCommand::RigCheck(a) => {
            let body = json!({ "input_task_id": a.task });
            run_job(api, Job { kind: Kind::RigCheck, what: "Rigging check".into(), body, lines: vec![line("rig_check", "Rigging check", price::RIG_CHECK)], notes: vec![], paid: &a.paid }, out)
        }
        MeshyCommand::Rig(a) => run_job(api, rig_job(a)?, out),
        MeshyCommand::Animations(a) => animations(api, a, out),
        MeshyCommand::Animate(a) => run_job(api, animate_job(a)?, out),
        MeshyCommand::Motion(a) => run_job(api, motion_job(a)?, out),
        MeshyCommand::TextToImage(a) => run_job(api, text_to_image_job(a)?, out),
        MeshyCommand::ImageToImage(a) => run_job(api, image_to_image_job(a)?, out),
        MeshyCommand::Task(TaskCommand::Get { id, kind }) => task_get(api, id, *kind, out),
        MeshyCommand::Task(TaskCommand::Wait { id, kind, timeout, out: folder, format }) => task_wait(api, id, *kind, timeout.as_deref(), folder.as_deref(), format, out),
        MeshyCommand::Task(TaskCommand::List { kind, page, page_size, oldest }) => task_list(api, *kind, *page, *page_size, *oldest, out),
        MeshyCommand::Download(a) => download(api, a, out),
        MeshyCommand::Import(a) => import(api, a, out),
    }
}

/// `z3d meshy …`.
pub fn run(args: MeshyArgs) -> u8 {
    let out = Out::new(args.json);
    let api = if dry(&args.command) {
        // A dry run prices from the table and sends nothing, so it needs no key.
        Api::new(&super::get_key(Provider::Meshy).map(|(k, _)| k).unwrap_or_default())
    } else {
        match super::require_key(Provider::Meshy) {
            Ok(key) => Api::new(&key),
            Err(e) => return out.fail(&e),
        }
    };
    crate::zetta::finish(out, execute(&api, &args.command, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zetta::testserver::{Route, TestServer};
    use clap::Parser;

    const KEY: &str = "msy_test_key_0123456789abcdef";

    #[derive(clap::Parser)]
    struct T {
        #[command(subcommand)]
        command: MeshyCommand,
    }

    fn cmd(args: &[&str]) -> MeshyCommand {
        let mut argv = vec!["meshy"];
        argv.extend_from_slice(args);
        T::try_parse_from(argv).unwrap_or_else(|e| panic!("{e}")).command
    }

    fn out() -> Out {
        Out { json: true }
    }

    fn api(server: &TestServer) -> Api {
        Api::with_base(KEY, &server.base)
    }

    fn rich() -> Route {
        Route::json("GET", "/openapi/v1/balance", json!({ "balance": 1000, "monthly_credits": 600, "permanent_credits": 400, "monthly_resets_at": null }))
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("z3d-meshy-{name}-{}", crate::zetta::client::new_key()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png() -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0u8; 32]);
        png
    }

    /// Creates a task with `args` against a server that accepts it; returns the body sent.
    fn sent(path: &str, args: &[&str]) -> Value {
        let server = TestServer::start(vec![rich(), Route::json("POST", path, json!({ "result": "task-1" }))]);
        let code = execute(&api(&server), &cmd(args), out()).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        assert_eq!(code, exit::OK);
        let request = server.last("POST", path).unwrap_or_else(|| panic!("{args:?} sent nothing to {path}"));
        assert_eq!(request.header("authorization"), Some(format!("Bearer {KEY}").as_str()));
        request.json()
    }

    #[test]
    fn prices_follow_the_table() {
        assert_eq!(price::mesh("latest"), 20);
        assert_eq!(price::mesh("meshy-6-lite"), 5);
        assert_eq!(price::mesh("meshy-t2.5"), 5);
        assert_eq!(price::texture(Some("8k")), 15);
        assert_eq!(price::image("gpt-image-2-5-flare", true), 12);
        assert_eq!(price::image("nano-banana-2-1", false), 4);
        // Image to 3D on meshy-6-lite, textured at 8K: 5 + 15 = 20, as the table says.
        let a = match cmd(&["image-to-3d", "-i", "https://x.example/a.png", "--model", "meshy-6-lite", "--texture-model", "meshy-7", "--texture-resolution", "8k"]) {
            MeshyCommand::ImageTo3d(a) => a,
            _ => unreachable!(),
        };
        assert_eq!(total(&build_image(&a, false).unwrap().1), 20);
        let (_, lines, _) = build_preview("a chest", Some("meshy-7.1"), false, &MeshOpts { geometry: Some("4k".into()), ..MeshOpts::default() }, &OutputOpts::default()).unwrap();
        assert_eq!(total(&lines), 25);
    }

    #[test]
    fn text_to_3d_and_refine_send_what_the_docs_describe() {
        let body = sent("/openapi/v2/text-to-3d", &["text-to-3d", "-p", "a low-poly wooden barrel", "--model", "meshy-6", "--quads", "--polycount", "3000", "--pose", "t-pose", "--target-format", "glb", "--target-format", "fbx", "--yes"]);
        assert_eq!(body, json!({ "mode": "preview", "prompt": "a low-poly wooden barrel", "ai_model": "meshy-6", "should_remesh": true, "topology": "quad", "target_polycount": 3000, "pose_mode": "t-pose", "target_formats": ["glb", "fbx"] }));
        let smart = sent("/openapi/v2/text-to-3d", &["text-to-3d", "-p", "a crate", "--smart-topology", "--polycount", "8000", "--yes"]);
        assert_eq!(smart, json!({ "mode": "preview", "prompt": "a crate", "model_type": "smart-topology", "target_polycount": 8000 }));
        let refine = sent("/openapi/v2/text-to-3d", &["refine", "prev-1", "--texture-prompt", "weathered oak, iron bands", "--pbr", "--texture-resolution", "4k", "--texture-model", "meshy-6", "--keep-lighting", "--max-credits", "10"]);
        assert_eq!(refine, json!({ "mode": "refine", "preview_task_id": "prev-1", "enable_pbr": true, "texture_resolution": "4k", "texture_prompt": "weathered oak, iron bands", "ai_model": "meshy-6", "remove_lighting": false }));
        // Combinations the docs refuse are caught before anything is sent.
        let e = execute(&Api::with_base(KEY, "http://127.0.0.1:9"), &cmd(&["text-to-3d", "-p", "x", "--smart-topology", "--quads", "--yes"]), out()).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit_code()), ("INVALID_INPUT", exit::USAGE));
        assert!(execute(&Api::with_base(KEY, "http://127.0.0.1:9"), &cmd(&["text-to-3d", "-p", "x", "--model", "meshy-6", "--geometry", "4k", "--yes"]), out()).is_err());
    }

    #[test]
    fn pictures_and_models_go_inline_and_every_operation_matches_its_docs() {
        let dir = temp("inputs");
        let picture = dir.join("chest.png");
        std::fs::write(&picture, png()).unwrap();
        let p = picture.to_str().unwrap();
        let data_uri = format!("data:image/png;base64,{}", base64_encode(&png()));

        let image = sent("/openapi/v1/image-to-3d", &["image-to-3d", "-i", p, "--model", "meshy-t2", "--polycount", "4000", "--texture-model", "meshy-6-lite", "--alpha-thumbnail", "--yes"]);
        assert_eq!(image, json!({ "image_url": data_uri, "model_type": "smart-topology", "ai_model": "meshy-t2", "target_polycount": 4000, "texture_model": "meshy-6-lite", "alpha_thumbnail": true }));
        let bare = sent("/openapi/v1/image-to-3d", &["image-to-3d", "--image-task", "img-1", "--no-texture", "--yes"]);
        assert_eq!(bare, json!({ "input_task_id": "img-1", "should_texture": false }));

        let multi = sent("/openapi/v1/multi-image-to-3d", &["multi-image-to-3d", "-i", p, "-i", "https://x.example/back.png", "--texture-model", "meshy-7", "--pbr", "--no-enhance", "--yes"]);
        assert_eq!(multi, json!({ "image_urls": [data_uri, "https://x.example/back.png"], "texture_model": "meshy-7", "enable_pbr": true, "image_enhancement": false }));

        let glb = dir.join("hero.glb");
        std::fs::write(&glb, b"glTF....").unwrap();
        let remesh = sent("/openapi/v1/remesh", &["remesh", "task-9", "--quads", "--polycount", "5000", "--target-format", "glb", "--yes"]);
        assert_eq!(remesh, json!({ "input_task_id": "task-9", "target_formats": ["glb"], "topology": "quad", "target_polycount": 5000 }));
        let retexture = sent("/openapi/v1/retexture", &["retexture", glb.to_str().unwrap(), "-p", "mossy stone", "--keep-uv", "--yes"]);
        assert_eq!(retexture, json!({ "model_url": format!("data:application/octet-stream;base64,{}", base64_encode(b"glTF....")), "text_style_prompt": "mossy stone", "enable_original_uv": true }));

        assert_eq!(sent("/openapi/v1/rigging/check", &["rig-check", "task-9", "--yes"]), json!({ "input_task_id": "task-9" }));
        assert_eq!(sent("/openapi/v1/rigging", &["rig", "task-9", "--height", "1.8", "--skeleton", "mixamo", "--yes"]), json!({ "input_task_id": "task-9", "height_meters": 1.8, "skeleton_template": "mixamo" }));
        assert_eq!(sent("/openapi/v1/rigging", &["rig", "https://x.example/wolf.glb", "--quadruped", "--yes"]), json!({ "model_url": "https://x.example/wolf.glb", "animation_type": "quadruped" }));
        assert_eq!(sent("/openapi/v1/animations", &["animate", "rig-1", "--action", "4", "--action", "92", "--fps", "60", "--yes"]), json!({ "rig_task_id": "rig-1", "action_ids": [4, 92], "post_process": { "operation_type": "change_fps", "fps": 60 } }));
        assert_eq!(sent("/openapi/v1/animations", &["animate", "rig-1", "--motion", "mo-1", "--yes"]), json!({ "rig_task_id": "rig-1", "motion_task_id": "mo-1" }));
        assert_eq!(sent("/openapi/v1/text-to-motion", &["motion", "-p", "a heavy sword swing", "--duration", "3.5", "--mode", "swift", "--yes"]), json!({ "prompt": "a heavy sword swing", "duration": 3.5, "mode": "swift" }));
        assert_eq!(sent("/openapi/v1/text-to-image", &["text-to-image", "-p", "a treasure chest, plain background", "--model", "nano-banana-2", "--transparent", "--yes"]), json!({ "prompt": "a treasure chest, plain background", "ai_model": "nano-banana-2", "remove_background": true }));
        assert_eq!(sent("/openapi/v1/image-to-image", &["image-to-image", "-p", "same chest, gold trim", "--model", "gpt-image-2", "-i", p, "--aspect", "3:2", "--yes"]), json!({ "prompt": "same chest, gold trim", "ai_model": "gpt-image-2", "aspect_ratio": "3:2", "reference_image_urls": [data_uri] }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dry_run_sends_nothing_and_spending_needs_confirmation() {
        let server = TestServer::start(vec![rich(), Route::json("POST", "/openapi/v2/text-to-3d", json!({ "result": "t" }))]);
        let api = api(&server);
        assert_eq!(execute(&api, &cmd(&["text-to-3d", "-p", "a barrel", "--refine", "--texture-resolution", "8k", "--dry-run"]), out()).unwrap(), exit::OK);
        assert_eq!(execute(&api, &cmd(&["animate", "rig-1", "--action", "1", "--action", "2", "--dry-run"]), out()).unwrap(), exit::OK);
        assert!(server.requests().is_empty(), "a dry run sends nothing at all");
        // No --yes and no --max-credits: refused, nothing created.
        let refused = execute(&api, &cmd(&["text-to-3d", "-p", "a barrel"]), out()).unwrap_err();
        assert_eq!((refused.code.as_str(), refused.exit_code()), ("SPEND_NOT_CONFIRMED", exit::CREDITS));
        assert_eq!(refused.details["balance"], 1000);
        let limit = execute(&api, &cmd(&["text-to-3d", "-p", "a barrel", "--max-credits", "19"]), out()).unwrap_err();
        assert_eq!(limit.code, "SPEND_LIMIT");
        assert!(server.last("POST", "/openapi/v2/text-to-3d").is_none());
        // Too little on the account: refused before creating.
        let poor = TestServer::start(vec![Route::json("GET", "/openapi/v1/balance", json!({ "balance": 3 }))]);
        assert_eq!(execute(&Api::with_base(KEY, &poor.base), &cmd(&["text-to-3d", "-p", "a barrel", "--yes"]), out()).unwrap_err().exit_code(), exit::CREDITS);
        let keyed = execute(&api, &cmd(&["text-to-3d", "-p", "a barrel", "--yes", "--idempotency-key", "k"]), out()).unwrap_err();
        assert_eq!(keyed.exit_code(), exit::USAGE);
    }

    #[test]
    fn errors_map_to_z3ds_exit_codes() {
        let server = TestServer::start(vec![Route::json("GET", "/openapi/v1/balance", json!({ "message": "Invalid API key" })).status(401)]);
        let e = execute(&api(&server), &MeshyCommand::Balance, out()).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit_code()), ("UNAUTHORIZED", exit::AUTH));
        assert!(e.hint.unwrap().contains("z3d connect meshy"));
        assert!(e.message.contains("Invalid API key"));
        let server = TestServer::start(vec![rich(), Route::json("POST", "/openapi/v1/remesh", json!({ "message": "Insufficient credits" })).status(402), Route::json("POST", "/openapi/v1/rigging", json!({ "message": "NoMorePendingTasks" })).status(429)]);
        assert_eq!(execute(&api(&server), &cmd(&["remesh", "t-1", "--yes"]), out()).unwrap_err().exit_code(), exit::CREDITS);
        let limited = execute(&api(&server), &cmd(&["rig", "t-1", "--yes"]), out()).unwrap_err();
        assert_eq!(limited.exit_code(), exit::RATE_LIMITED);
        assert_eq!(meshy_error(400, r#"{"message":"bad"}"#, None).exit_code(), exit::USAGE);
    }

    #[test]
    fn waiting_times_out_with_10_and_a_failed_task_gives_9() {
        let running = json!({ "id": "t-1", "type": "text-to-3d-preview", "status": "IN_PROGRESS", "progress": 40 });
        let failed_task = json!({ "id": "t-2", "type": "image-to-3d", "status": "FAILED", "task_error": { "type": "invalid_input", "message": "The uploaded image is too complex" }, "consumed_credits": 0 });
        let server = TestServer::start(vec![Route::json("GET", "/openapi/v2/text-to-3d/t-1", running), Route::json("GET", "/openapi/v1/image-to-3d/t-2", failed_task)]);
        let e = execute(&api(&server), &cmd(&["task", "wait", "t-1", "--kind", "text-to-3d", "--timeout", "1s"]), out()).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit_code()), ("WAIT_TIMEOUT", exit::WAIT_TIMEOUT));
        assert!(e.hint.unwrap().contains("z3d meshy task wait t-1"));
        // Without --kind it's found at its own endpoint.
        let f = execute(&api(&server), &cmd(&["task", "wait", "t-2", "--timeout", "5s"]), out()).unwrap_err();
        assert_eq!((f.code.as_str(), f.exit_code()), ("JOB_FAILED", exit::JOB_FAILED));
        assert!(f.message.contains("too complex") && f.message.contains("refunds"));
        assert_eq!(f.details["kind"], "image-to-3d");
    }

    /// A small GLB that is also valid UTF-8 (the test server's bodies are text): its length
    /// bytes are padded until none is above 0x7F.
    fn sample_glb() -> String {
        for pad in 0..256 {
            let json = json!({
                "asset": { "version": "2.0" }, "scene": 0, "scenes": [{ "nodes": [0] }], "nodes": [{ "mesh": 0 }],
                "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
                "accessors": [{ "componentType": 5126, "count": 3, "type": "VEC3", "min": [-1.0, 0.0, -1.0], "max": [1.0, 2.0, 1.0] }],
                "extras": { "pad": "x".repeat(pad) },
            });
            if let Ok(text) = String::from_utf8(bring::write_glb(&bring::Glb { json, rest: Vec::new() })) {
                return text;
            }
        }
        unreachable!("some padding makes a UTF-8 GLB")
    }

    fn done_server() -> TestServer {
        // The file host (it keeps answering after this handle is dropped).
        let files = TestServer::start(vec![Route::bytes("GET", "/files/model.glb", &sample_glb()), Route::bytes("GET", "/files/model.fbx", "fbx-bytes"), Route::bytes("GET", "/files/base.png", "png-bytes")]);
        let f = files.base.clone();
        let task = json!({ "id": "0192abcd-1111-2222", "type": "text-to-3d-refine", "status": "SUCCEEDED", "progress": 100, "consumed_credits": 10, "prompt": "a barrel",
            "model_urls": { "glb": format!("{f}/files/model.glb?Expires=1&Signature=x"), "fbx": format!("{f}/files/model.fbx") },
            "texture_urls": [{ "base_color": format!("{f}/files/base.png") }], "thumbnail_url": format!("{f}/files/thumb.png") });
        TestServer::start(vec![Route::json("GET", "/openapi/v2/text-to-3d/0192abcd-1111-2222", task)])
    }

    #[test]
    fn download_writes_the_files() {
        let server = done_server();
        let dir = temp("download");
        execute(&api(&server), &cmd(&["download", "0192abcd-1111-2222", "--out", dir.to_str().unwrap(), "--format", "fbx", "--format", "textures"]), out()).unwrap();
        assert_eq!(std::fs::read(dir.join("text-to-3d-0192abcd.fbx")).unwrap(), b"fbx-bytes");
        assert_eq!(std::fs::read(dir.join("text-to-3d-0192abcd-texture-base-color.png")).unwrap(), b"png-bytes");
        execute(&api(&server), &cmd(&["download", "0192abcd-1111-2222", "--kind", "text-to-3d", "--out", dir.to_str().unwrap()]), out()).unwrap();
        assert!(dir.join("text-to-3d-0192abcd.glb").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_lands_in_the_games_folder_with_its_note() {
        let server = done_server();
        let dir = temp("import");
        let game = Game { dir: dir.clone(), threejs: false };
        let a = match cmd(&["import", "0192abcd-1111-2222", "--name", "Barrel", "--size", "1", "--height"]) {
            MeshyCommand::Import(a) => a,
            _ => unreachable!(),
        };
        let v = import_into(&api(&server), &game, &a, out()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(v["path"], "assets/models/generated/barrel.glb");
        assert_eq!(v["source"]["taskKind"], "text-to-3d");
        assert!(dir.join("assets/models/generated/barrel.glb").is_file());
        let note: toml::Table = std::fs::read_to_string(dir.join("assets/models/generated/barrel.gen.toml")).unwrap().parse().unwrap();
        assert_eq!(note["source"]["kind"].as_str(), Some("meshy"));
        assert_eq!(note["meshy"]["task_id"].as_str(), Some("0192abcd-1111-2222"));
        assert_eq!(note["meshy"]["prompt"].as_str(), Some("a barrel"));
        assert_eq!(note["import"]["scale"].as_float(), Some(0.5));
        assert!(!dir.join(".z3d/meshy-import").exists(), "the scratch folder is cleaned up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_are_found_for_every_kind() {
        let rig = json!({ "type": "rig", "result": { "rigged_character_glb_url": "https://a/r.glb", "rigged_character_fbx_url": "https://a/r.fbx", "basic_animations": { "walking_glb_url": "https://a/w.glb", "running_fbx_url": "" } } });
        let mut labels: Vec<String> = task_files(&rig).into_iter().map(|f| f.label).collect();
        labels.sort();
        assert_eq!(labels, ["fbx", "glb", "walking-glb"]);
        assert_eq!(select(&rig, &[])[0].url, "https://a/r.glb");
        let motion = json!({ "type": "text-to-motion", "result": { "motion_url": "https://a/m?sig=1", "motion_format": "bvh" } });
        assert_eq!(select(&motion, &[])[0].ext, "bvh");
        let images = json!({ "type": "text-to-image", "image_urls": ["https://a/1.png", "https://a/2.png"] });
        assert_eq!(select(&images, &[]).len(), 2);
        let f = File { label: "walking-glb".into(), url: String::new(), ext: "glb".into() };
        assert_eq!(local_name(Kind::Rig, "abcdef123456", &f), "rig-abcdef12-walking.glb");
    }
}
