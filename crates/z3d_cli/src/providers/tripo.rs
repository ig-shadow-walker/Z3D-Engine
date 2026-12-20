//! `z3d tripo …`: Tripo (tripo3d.ai) with the person's own API key, for people who'd rather use
//! it than Zetta 3D (z3d's own service, and the first choice). Every call goes to Tripo's API v3
//! (`https://openapi.tripo3d.ai/v3`, or Z3D_TRIPO_API_URL) with `Authorization: Bearer <key>`; the
//! key is never sent anywhere else (uploads to a pre-signed address and result downloads carry no
//! sign-in).
//!
//! The commands follow Tripo's own endpoints and names: text, a picture or several views to a 3D
//! model (H series v3.x and P series models), texturing, format conversion, retopology, smart
//! UVs, segmentation and part completion, smart segmentation, rig checks, rigging and animation
//! retargeting; then waiting for a task, downloading it, and bringing it into the game.
//!
//! Money: Tripo bills its own credits on the person's account (1 credit = $0.01), freezing them
//! when a task starts and releasing them if it fails. Each paid command prices itself first from
//! Tripo's published price list (the constants below), then spends only with `--yes`, or with
//! `--max-credits N` at or above the price (`zetta::spend::authorize`); `--dry-run` prints the
//! estimate and the request and sends nothing. Tripo's own figure for a finished task is its
//! `credits_consumed`.
//!
//! Waiting follows Tripo's task lifecycle: queued → running → success | failed | cancelled.
//! A paid command returns the task id at once; `--wait` (or `--out`) waits and downloads.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use ureq::Agent;

use super::Provider;
use crate::zetta::bring::{self, Game};
use crate::zetta::client::{Client, encode, new_key};
use crate::zetta::credentials::Profile;
use crate::zetta::generate::WaitArgs;
use crate::zetta::spend::{self, Decision, SpendArgs};
use crate::zetta::{Out, ZResult, ZettaError, exit, jobs};

// ----------------------------------------------------------------------------------- prices
//
// Tripo's credit prices (1 credit = $0.01), read on 2026-11-28 from
// https://developers.tripo3d.ai/en/pricing (its H series, P series and add-on tables) and the
// endpoint pages under https://developers.tripo3d.ai/en/docs (mesh-decimate: a v3.0 quad mesh is
// 40 instead of 35; changelog: `texture_quality=fast` costs the same as standard). Tripo bills the
// task's `credits_consumed`; these are the estimates the spend guard checks against.

/// The price list these estimates come from.
pub const PRICES_URL: &str = "https://developers.tripo3d.ai/en/pricing";

/// H series (v3.x) generation, (no texture, standard texture).
const H_TEXT: (u64, u64) = (10, 20);
const H_IMAGE: (u64, u64) = (20, 30);
const H_MULTIVIEW: (u64, u64) = (20, 30);
/// P series generation, (no texture, standard texture).
const P1_TEXT: (u64, u64) = (30, 40);
const P1_IMAGE: (u64, u64) = (40, 50);
const P1_MULTIVIEW: (u64, u64) = (40, 50);
const P2_ANY: (u64, u64) = (100, 110);
/// Generation add-ons, stacked on the base price (the page lists them for the H series).
const ADD_HD_TEXTURE: u64 = 10;
const ADD_8K_TEXTURE: u64 = 20;
const ADD_HD_GEOMETRY: u64 = 20;
const ADD_QUAD: u64 = 5;
const ADD_SMART_LOW_POLY: u64 = 10;
const ADD_PARTS: u64 = 20;
/// Model processing.
const TEXTURE_FAST: u64 = 10;
const TEXTURE_STANDARD: u64 = 10;
const TEXTURE_HD: u64 = 20;
const TEXTURE_8K: u64 = 30;
const CONVERT_BASIC: u64 = 5;
/// Any non-default quad, face_limit, flatten_bottom, flatten_bottom_threshold, texture_size,
/// texture_format, pivot_to_center_bottom or scale_factor.
const CONVERT_ADVANCED: u64 = 10;
const RETOPO_V3_TRIANGLE: u64 = 35;
const RETOPO_V3_QUAD: u64 = 40;
const RETOPO_V2: u64 = 30;
const RETOPO_V1: u64 = 10;
const SMART_UV: u64 = 20;
const SEGMENT: u64 = 40;
const COMPLETE_AI: u64 = 50;
const COMPLETE_QUICK_CAP: u64 = 30;
const SMART_SEGMENT_IMAGE: u64 = 85;
const SMART_SEGMENT_MODEL: u64 = 55;
/// Animation.
const RIG_CHECK: u64 = 0;
const RIG: u64 = 25;
const RETARGET_PER_ANIMATION: u64 = 10;

// ------------------------------------------------------------------------------- the docs' values

/// The 3D generation models z3d offers (H series v3.x and the P series; v2.5 isn't on the
/// price list's H table, which covers v3.x).
const MODELS: [&str; 5] = ["v3.5-20261108", "v3.1-20260211", "v3.0-20250812", "P1-20260311", "P2-20260801"];
/// Tripo H3.5: the flagship, triangles only. (v3.5-20260815 is the texture model, a different thing.)
const DEFAULT_MODEL: &str = "v3.5-20261108";
const ORIENTATIONS: [&str; 4] = ["+x", "-x", "+y", "-y"];
const VIEWS: [&str; 4] = ["front", "left", "back", "right"];
const MAX_PROMPT: usize = 1024;
const MAX_NEGATIVE_PROMPT: usize = 255;
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_MODEL_BYTES: u64 = 150 * 1024 * 1024;
/// Above this, uploads use the pre-signed route, as the docs recommend.
const MULTIPART_LIMIT: u64 = 60 * 1024 * 1024;
/// What `POST /files` takes (anything else goes through `POST /files/presign`).
const MULTIPART_FORMATS: [&str; 8] = ["jpg", "jpeg", "png", "glb", "gltf", "fbx", "obj", "stl"];
const IMAGE_FORMATS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const MODEL_FORMATS: [&str; 5] = ["glb", "gltf", "fbx", "obj", "stl"];
const RIG_FORMATS: [&str; 4] = ["glb", "fbx", "obj", "stl"];
const POLL: Duration = Duration::from_secs(2);

// ------------------------------------------------------------------------------------ the API

/// Tripo's API, with a key.
pub struct Api {
    pub key: String,
    pub base: String,
}

impl Api {
    pub fn new(key: &str) -> Api {
        Api { key: key.to_string(), base: Provider::Tripo.api_base() }
    }

    /// The API at another address (tests; elsewhere Z3D_TRIPO_API_URL does this).
    #[cfg(test)]
    pub fn with_base(key: &str, base: &str) -> Api {
        Api { key: key.to_string(), base: base.trim_end_matches('/').to_string() }
    }

    fn agent() -> Agent {
        Agent::config_builder().http_status_as_error(false).timeout_connect(Some(Duration::from_secs(20))).user_agent(format!("Z3D/{}", env!("CARGO_PKG_VERSION"))).build().into()
    }

    /// GET a path under the API base and return its `data` (retried on 429, 5xx and network errors).
    pub fn get(&self, path: &str) -> ZResult<Value> {
        self.call("GET", path, None, true)
    }

    /// POST JSON to a path under the API base and return its `data`. Never retried: a task may
    /// have been created even when its answer was lost.
    pub fn post(&self, path: &str, body: &Value) -> ZResult<Value> {
        self.call("POST", path, Some(body.to_string()), false)
    }

    fn call(&self, method: &str, path: &str, body: Option<String>, retry: bool) -> ZResult<Value> {
        let url = format!("{}{path}", self.base);
        let attempts = if retry { 3 } else { 1 };
        let backoff = [1000u64, 2000, 4000];
        let mut last = ZettaError::new("NETWORK_ERROR", "Request failed.");
        for attempt in 1..=attempts {
            match self.send(method, &url, body.as_deref()) {
                Ok((status, text, retry_after)) => {
                    if (200..300).contains(&status) {
                        return read_data(status, &text);
                    }
                    last = error_from(status, &text, retry_after.as_deref());
                    let asked = retry_after.as_deref().and_then(|h| h.trim().parse::<u64>().ok());
                    if (status == 429 || status >= 500) && attempt < attempts && asked.is_none_or(|s| s <= 30) {
                        std::thread::sleep(Duration::from_millis(asked.map(|s| s * 1000).unwrap_or(backoff[attempt - 1])));
                        continue;
                    }
                    return Err(last);
                }
                Err(e) => {
                    last = e;
                    if attempt < attempts {
                        std::thread::sleep(Duration::from_millis(backoff[attempt - 1]));
                        continue;
                    }
                    return Err(last);
                }
            }
        }
        Err(last)
    }

    fn send(&self, method: &str, url: &str, body: Option<&str>) -> ZResult<(u16, String, Option<String>)> {
        let host = url.split('/').nth(2).unwrap_or(url).to_string();
        let agent = Api::agent();
        let timeout = Some(Duration::from_secs(120));
        let auth = format!("Bearer {}", self.key);
        let response = if method == "GET" {
            agent.get(url).config().timeout_global(timeout).build().header("Accept", "application/json").header("Authorization", &auth).call()
        } else {
            let r = agent.post(url).config().timeout_global(timeout).build().header("Accept", "application/json").header("Authorization", &auth);
            match body {
                Some(text) => r.header("Content-Type", "application/json").send(text),
                None => r.send_empty(),
            }
        };
        let mut response = response.map_err(|e| network_error(&host, &e))?;
        let status = response.status().as_u16();
        let retry_after = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
        let text = response.body_mut().with_config().limit(16 * 1024 * 1024).read_to_string().unwrap_or_default();
        Ok((status, text, retry_after))
    }

    /// Uploads a local file and returns its `file_token`: `POST /files` (multipart) for the
    /// formats it takes up to 60 MB, otherwise `POST /files/presign` and a PUT of the bytes to the
    /// pre-signed address (no sign-in sent there).
    pub fn upload(&self, file: &Path) -> ZResult<String> {
        let bytes = std::fs::read(file).map_err(|e| ZettaError::new("FILE_NOT_FOUND", format!("Couldn't read {}: {e}", file.display())))?;
        let ext = extension(file);
        let plain = plain_client();
        if MULTIPART_FORMATS.contains(&ext.as_str()) && bytes.len() as u64 <= MULTIPART_LIMIT {
            let boundary = format!("----z3d{}", new_key().replace('-', ""));
            let name: String = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| format!("upload.{ext}")).chars().filter(|c| *c != '"' && *c != '\r' && *c != '\n').collect();
            let content_type = match ext.as_str() {
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                _ => "application/octet-stream",
            };
            let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {content_type}\r\n\r\n").into_bytes();
            body.extend_from_slice(&bytes);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            let headers = vec![("Authorization".to_string(), format!("Bearer {}", self.key)), ("Accept".to_string(), "application/json".to_string()), ("Content-Type".to_string(), format!("multipart/form-data; boundary={boundary}"))];
            let (status, text) = plain.send_bytes("POST", &format!("{}/files", self.base), &headers, &body)?;
            if !(200..300).contains(&status) {
                return Err(error_from(status, &text, None));
            }
            let data = read_data(status, &text)?;
            return data["file_token"].as_str().map(str::to_string).ok_or_else(|| ZettaError::new("INVALID_RESPONSE", "Tripo's upload answer had no file_token."));
        }
        let ticket = self.post("/files/presign", &json!({ "format": ext }))?;
        let (Some(url), Some(token)) = (ticket["presigned_url"].as_str(), ticket["file_token"].as_str()) else {
            return Err(ZettaError::new("INVALID_RESPONSE", "Tripo's presign answer had no presigned_url or file_token."));
        };
        let (status, text) = plain.send_bytes("PUT", url, &[("Content-Type".to_string(), "application/octet-stream".to_string())], &bytes)?;
        if !(200..300).contains(&status) {
            return Err(ZettaError::new("UPLOAD_FAILED", format!("Uploading {} failed ({status}).", file.display())).details(json!({ "status": status, "body": text.chars().take(300).collect::<String>() })).hint("Try again: the pre-signed address may have expired."));
        }
        Ok(token.to_string())
    }
}

/// A client that sends no sign-in: pre-signed uploads and result downloads.
fn plain_client() -> Client {
    Client::anonymous(Profile { name: "tripo".into(), api_url: String::new(), site_url: String::new() })
}

fn network_error(host: &str, e: &ureq::Error) -> ZettaError {
    let timed_out = matches!(e, ureq::Error::Timeout(_));
    ZettaError::new(if timed_out { "REQUEST_TIMEOUT" } else { "NETWORK_ERROR" }, if timed_out { format!("The request to {host} timed out.") } else { format!("Couldn't reach {host}: {e}. Check the connection.") })
}

/// A successful answer's `data` (`{"code":0,"data":{…}}`).
fn read_data(status: u16, text: &str) -> ZResult<Value> {
    let value: Value = serde_json::from_str(text).map_err(|_| ZettaError { code: "INVALID_RESPONSE".into(), message: "Tripo sent an answer that couldn't be read.".into(), status, details: json!({}), hint: None })?;
    match value["code"].as_i64() {
        Some(0) | None => Ok(value.get("data").cloned().unwrap_or(Value::Null)),
        Some(_) => Err(error_from(status, text, None)),
    }
}

/// Tripo's error answer (`{code, message, suggestion, request_id}`) as a `ZettaError` with z3d's
/// codes and exit codes: a refused key is 3 (connect again), too few credits 5, rate and
/// concurrency limits 8.
pub fn error_from(status: u16, text: &str, retry_after: Option<&str>) -> ZettaError {
    let body: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let tripo_code = body["code"].as_i64();
    let suggestion = body["suggestion"].as_str().map(str::to_string);
    let wait = retry_after.and_then(|h| h.trim().parse::<u64>().ok());
    let mut message = body["message"].as_str().map(str::to_string).unwrap_or_else(|| if text.trim().is_empty() { format!("Tripo answered {status}.") } else { text.trim().chars().take(300).collect() });
    let key_page = Provider::Tripo.key_page();
    let (code, hint): (&str, Option<String>) = match (tripo_code, status) {
        (Some(2 | 1002), _) | (_, 401) => ("INVALID_API_KEY", Some(format!("Tripo refused the API key (missing, revoked or mistyped). Ask the person to run `z3d connect tripo` with a key from {key_page}."))),
        (Some(2010), _) => ("INSUFFICIENT_CREDITS", Some(format!("The Tripo account doesn't have enough credits for this. `z3d tripo balance` shows them; the person adds credits on Tripo's site ({PRICES_URL})."))),
        (Some(2000), _) => {
            message = format!("Tripo's limit of tasks running at once for this kind of task is reached ({message}).");
            ("RATE_LIMITED", Some("Wait for a running Tripo task of the same kind to finish, then try again.".into()))
        }
        (Some(1007), _) | (_, 429) => ("RATE_LIMITED", Some(format!("Too many requests to Tripo; try again in {} seconds.", wait.unwrap_or(5)))),
        (Some(2001), _) => ("NOT_FOUND", Some("Check the task id: Tripo only shows tasks made with this API key.".into())),
        (Some(4001), _) => ("NOT_FOUND", None),
        (Some(2008), _) => ("CONTENT_REJECTED", Some("Change the prompt or picture: Tripo's content policy refused it.".into())),
        (Some(2015), _) => ("VERSION_DEPRECATED", Some("Pick a newer model version (see `z3d tripo text-to-model --help`).".into())),
        (Some(2018), _) => ("MODEL_TOO_COMPLEX", Some("Lower the model's polycount first (`z3d tripo retopo <id> --faces <n>`).".into())),
        (Some(1003 | 1004 | 2002 | 2003 | 2004), _) => ("INVALID_INPUT", suggestion.clone()),
        (_, 403) => ("FORBIDDEN", suggestion.clone()),
        (_, 404) => ("NOT_FOUND", None),
        (_, 400) => ("BAD_REQUEST", suggestion.clone()),
        (_, s) if s >= 500 => ("SERVER_ERROR", Some("Tripo had a problem; try again shortly.".into())),
        _ => ("TRIPO_ERROR", suggestion.clone()),
    };
    let mut details = Map::new();
    details.insert("service".into(), json!("tripo"));
    if let Some(c) = tripo_code {
        details.insert("tripoCode".into(), json!(c));
    }
    if let Some(s) = &suggestion {
        details.insert("suggestion".into(), json!(s));
    }
    if let Some(r) = body["request_id"].as_str() {
        details.insert("requestId".into(), json!(r));
    }
    if let Some(w) = wait {
        details.insert("retryAfter".into(), json!(w));
    }
    ZettaError { code: code.into(), message, status, details: Value::Object(details), hint }
}

/// The account's balance (a free request, used to check a key): available and frozen credits.
pub fn balance(api: &Api) -> ZResult<Value> {
    let data = api.get("/account/balance")?;
    let usd = data["balance"].as_f64().map(|b| (b * 100.0).round() / 10_000.0);
    Ok(json!({ "balance": data["balance"], "frozen": data["frozen"], "unit": "credits", "usd": usd }))
}

// ------------------------------------------------------------------------------------- tasks

/// A task's record (`GET /tasks/{id}`).
pub fn get_task(api: &Api, id: &str) -> ZResult<Value> {
    api.get(&format!("/tasks/{}", encode(id)))
}

fn status_of(task: &Value) -> &str {
    task["status"].as_str().unwrap_or("unknown")
}

/// Failed for good: failed, cancelled, or the older banned and expired.
fn ended_badly(task: &Value) -> bool {
    matches!(status_of(task), "failed" | "cancelled" | "banned" | "expired")
}

/// The compact shape of a task that commands print.
pub fn summary(task: &Value) -> Value {
    let mut v = json!({ "service": "tripo", "taskId": task["task_id"], "type": task["type"], "status": task["status"], "progress": task["progress"] });
    for (from, to) in [("credits_consumed", "creditsConsumed"), ("output", "output"), ("error_code", "errorCode"), ("error_message", "errorMessage"), ("created_at", "createdAt"), ("completed_at", "completedAt")] {
        if !task[from].is_null() {
            v[to] = task[from].clone();
        }
    }
    v
}

/// The error for a task that failed or was cancelled.
pub fn failed(task: &Value) -> ZettaError {
    let id = task["task_id"].as_str().unwrap_or("?");
    let status = status_of(task);
    let why = task["error_message"].as_str().filter(|m| !m.is_empty()).map(|m| format!(": {m}")).unwrap_or_default();
    ZettaError::new("JOB_FAILED", format!("Tripo task {id} {}{why}. Tripo doesn't charge for it (its frozen credits are released).", if status == "cancelled" { "was cancelled" } else { "failed" })).details(summary(task))
}

/// Waits until a task finishes or `timeout` runs out (WAIT_TIMEOUT: it keeps running).
pub fn wait_task(api: &Api, id: &str, timeout: Duration, mut on_status: impl FnMut(&Value)) -> ZResult<Value> {
    let deadline = Instant::now() + timeout;
    loop {
        let task = get_task(api, id)?;
        on_status(&task);
        if status_of(&task) == "success" {
            return Ok(task);
        }
        if ended_badly(&task) {
            return Err(failed(&task));
        }
        if Instant::now() + POLL > deadline {
            return Err(ZettaError::new("WAIT_TIMEOUT", format!("Stopped waiting for Tripo task {id}; it's still {} ({}%).", status_of(&task), task["progress"].as_i64().unwrap_or(0)))
                .details(json!({ "service": "tripo", "taskId": id, "status": task["status"], "progress": task["progress"] }))
                .hint(format!("Wait again: `z3d tripo task wait {id} --timeout 90s`.")));
        }
        std::thread::sleep(POLL);
    }
}

fn is_task_id(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5 && parts.iter().zip([8, 4, 4, 4, 12]).all(|(p, n)| p.len() == n && p.chars().all(|c| c.is_ascii_hexdigit()))
}

fn check_task_id(text: &str) -> ZResult<String> {
    let t = text.trim();
    if is_task_id(t) { Ok(t.to_string()) } else { Err(ZettaError::usage(format!("{text} isn't a Tripo task id (like 123e4567-e89b-42d3-a456-426614174000)."))) }
}

// --------------------------------------------------------------------------------- downloads

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// A result file's extension from its address, when it has one.
fn url_extension(url: &str) -> Option<String> {
    let name = url.split(['?', '#']).next().unwrap_or(url).rsplit('/').next().unwrap_or("");
    let (_, ext) = name.rsplit_once('.')?;
    (!ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric())).then(|| ext.to_ascii_lowercase())
}

/// A file's kind from its first bytes.
fn sniff(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"glTF") {
        "glb"
    } else if bytes.starts_with(b"PK\x03\x04") {
        "zip"
    } else if bytes.starts_with(b"Kaydara FBX Binary") {
        "fbx"
    } else if bytes.starts_with(b"\x89PNG") {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "jpg"
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "webp"
    } else {
        "bin"
    }
}

/// The result addresses in a task's output: `(field, url)`, the models only unless `all`.
pub fn output_files(task: &Value, all: bool) -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = task["output"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| {
            let url = v.as_str()?;
            (k.ends_with("_url") && (url.starts_with("https://") || url.starts_with("http://"))).then(|| (k.clone(), url.to_string()))
        })
        .filter(|(k, _)| all || k.contains("model"))
        .collect();
    // The main model first.
    files.sort_by_key(|(k, _)| (k != "model_url", k.clone()));
    files
}

/// Downloads a finished task's result files into `folder`; returns `[{field, format, path, bytes}]`.
/// With `format`, the model must be in that format.
pub fn download_files(task: &Value, folder: &Path, all: bool, format: Option<&str>) -> ZResult<Vec<Value>> {
    let id = task["task_id"].as_str().unwrap_or("task");
    let files = output_files(task, all);
    if files.is_empty() {
        return Err(ZettaError::new("NOT_FOUND", format!("Tripo task {id} has no {} to download.", if all { "result files" } else { "model" })).details(summary(task)));
    }
    std::fs::create_dir_all(folder)?;
    let short: String = id.chars().take(8).collect();
    let plain = plain_client();
    let mut done = Vec::new();
    for (field, url) in files {
        let stem = field.trim_end_matches("_url").replace('_', "-");
        let mut ext = url_extension(&url);
        let path = folder.join(format!("tripo-{short}-{stem}.{}", ext.as_deref().unwrap_or("part")));
        let bytes = plain.download(&url, &path)?;
        let mut path = path;
        if ext.is_none() {
            let head = std::fs::read(&path).map(|b| b.into_iter().take(32).collect::<Vec<u8>>()).unwrap_or_default();
            let found = sniff(&head).to_string();
            let renamed = folder.join(format!("tripo-{short}-{stem}.{found}"));
            std::fs::rename(&path, &renamed)?;
            path = renamed;
            ext = Some(found);
        }
        let ext = ext.unwrap_or_default();
        if let Some(wanted) = format
            && field == "model_url"
            && !ext.eq_ignore_ascii_case(wanted.trim_start_matches('.'))
        {
            let _ = std::fs::remove_file(&path);
            return Err(ZettaError::new("NOT_FOUND", format!("Tripo task {id}'s model is {ext}, not {wanted}.")).hint(format!("Convert it first: `z3d tripo convert {id} --format {}` (paid), then download that task.", wanted.to_ascii_uppercase())));
        }
        done.push(json!({ "field": field, "format": ext, "path": path.display().to_string(), "bytes": bytes }));
    }
    Ok(done)
}

// ------------------------------------------------------------------------------------ inputs

/// What kind of file an input is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum FileKind {
    Image,
    Model(&'static [&'static str]),
}

/// Which input forms an endpoint takes.
#[derive(Clone, Copy)]
struct Accepts {
    task: bool,
    file: FileKind,
}

/// A local file to upload once spending is approved; the body holds `placeholder` until then.
#[derive(Clone, Debug)]
struct Upload {
    placeholder: String,
    path: PathBuf,
}

/// An input as Tripo takes it: an https URL, a file_token, a task id, or a local file (uploaded).
fn input(raw: &str, accepts: Accepts, what: &str, uploads: &mut Vec<Upload>) -> ZResult<String> {
    let t = raw.trim();
    if t.starts_with("https://") || t.starts_with("http://") {
        return Ok(t.to_string());
    }
    let path = Path::new(t);
    if path.is_file() {
        let ext = extension(path);
        let (formats, limit, kind): (&[&str], u64, &str) = match accepts.file {
            FileKind::Image => (&IMAGE_FORMATS[..], MAX_IMAGE_BYTES, "picture"),
            FileKind::Model(f) => (f, MAX_MODEL_BYTES, "model"),
        };
        if !formats.contains(&ext.as_str()) {
            return Err(ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{what}: {t} isn't a {kind} Tripo takes here ({}).", formats.iter().map(|f| f.to_ascii_uppercase()).collect::<Vec<_>>().join(", "))));
        }
        let size = std::fs::metadata(path)?.len();
        if size > limit {
            return Err(ZettaError::new("FILE_TOO_LARGE", format!("{what}: {t} is {} MB; Tripo takes up to {} MB.", size / (1024 * 1024), limit / (1024 * 1024))));
        }
        let full = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let placeholder = format!("<upload {}>", full.display());
        if !uploads.iter().any(|u| u.placeholder == placeholder) {
            uploads.push(Upload { placeholder: placeholder.clone(), path: full });
        }
        return Ok(placeholder);
    }
    if t.starts_with("file_") && !t.contains(['/', '\\']) {
        return Ok(t.to_string());
    }
    if is_task_id(t) {
        if !accepts.task {
            return Err(ZettaError::usage(format!("{what} can't be a task id here: give a file, an https URL or a file_token.")));
        }
        return Ok(t.to_string());
    }
    Err(ZettaError::new("FILE_NOT_FOUND", format!("{what}: {t} isn't a file here, an https URL, a file_token or a Tripo task id.")))
}

/// A picture inside an object (`{url}` or `{file_token}`), as `style_image` takes it.
fn picture_object(value: &str) -> Value {
    if value.starts_with("https://") || value.starts_with("http://") { json!({ "url": value }) } else { json!({ "file_token": value }) }
}

/// `front=<picture>` views (Tripo's view-key form): front required, at least two.
fn views(values: &[String], uploads: &mut Vec<Upload>) -> ZResult<Vec<Value>> {
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for v in values {
        let (slot, picture) = v.split_once('=').ok_or_else(|| ZettaError::usage(format!("--view {v}: write it as view=picture, e.g. front=front.png.")))?;
        let slot = slot.trim().to_ascii_lowercase();
        if !VIEWS.contains(&slot.as_str()) {
            return Err(ZettaError::usage(format!("--view {v}: the view is front, left, back or right.")));
        }
        if seen.contains(&slot) {
            return Err(ZettaError::usage(format!("--view {slot} is given twice.")));
        }
        let value = input(picture, Accepts { task: false, file: FileKind::Image }, &format!("--view {slot}"), uploads)?;
        out.push(json!({ slot.clone(): value }));
        seen.push(slot);
    }
    if !seen.iter().any(|s| s == "front") || seen.len() < 2 {
        return Err(ZettaError::usage("Views need front plus at least one of left, back and right."));
    }
    Ok(out)
}

/// Replaces every upload placeholder in a request with its file_token.
fn fill(value: &mut Value, placeholder: &str, token: &str) {
    match value {
        Value::String(s) if s == placeholder => *s = token.to_string(),
        Value::Array(items) => items.iter_mut().for_each(|i| fill(i, placeholder, token)),
        Value::Object(map) => map.values_mut().for_each(|v| fill(v, placeholder, token)),
        _ => {}
    }
}

// ------------------------------------------------------------------------------------- quotes

/// A price estimate, line by line.
#[derive(Clone, Debug, Default)]
pub struct Quote {
    pub lines: Vec<(String, String, u64, bool)>,
    pub notes: Vec<String>,
}

impl Quote {
    fn line(&mut self, code: &str, label: impl Into<String>, credits: u64) {
        self.lines.push((code.into(), label.into(), credits, false));
    }

    /// A line whose figure the price list doesn't give exactly: an assumption, said so.
    fn assumed(&mut self, code: &str, label: impl Into<String>, credits: u64, why: &str) {
        self.lines.push((code.into(), label.into(), credits, true));
        self.notes.push(why.into());
    }

    pub fn credits(&self) -> u64 {
        self.lines.iter().map(|l| l.2).sum()
    }

    pub fn exact(&self) -> bool {
        !self.lines.iter().any(|l| l.3)
    }

    pub fn to_json(&self) -> Value {
        let lines: Vec<Value> = self
            .lines
            .iter()
            .map(|(code, label, credits, assumed)| {
                let mut l = json!({ "code": code, "label": label, "credits": credits });
                if *assumed {
                    l["assumed"] = json!(true);
                }
                l
            })
            .collect();
        json!({ "credits": self.credits(), "lines": lines })
    }
}

// --------------------------------------------------------------------------------------- flags

/// The spend flags every paid Tripo command takes.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct Spend {
    /// Show the estimated price and the request, and stop: nothing is uploaded, sent or spent.
    #[arg(long)]
    pub dry_run: bool,
    /// Spend only if the estimated price is at most this many Tripo credits (1 credit = $0.01).
    #[arg(long, value_name = "N")]
    pub max_credits: Option<u64>,
    /// Spend without a limit (only when the person said so).
    #[arg(long)]
    pub yes: bool,
}

/// What a 3D generation makes, shared by the three generation commands.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct ModelOptions {
    /// The model: v3.5-20261108 (H3.5, the default: best quality, triangles only, no
    /// --quad or --smart-low-poly), v3.1-20260211 (H3.1, for H quads or smart low-poly),
    /// v3.0-20250812 (H3.0), P1-20260311 (P1: low-poly, 50–20,000 faces) or P2-20260801 (P2:
    /// clean topology, native quads; 48–50,000 triangles or 48–25,000 quads).
    #[arg(long, value_parser = MODELS)]
    pub model: Option<String>,
    /// Most faces in the result (face_limit). H3.5: 20,000–2,000,000, or 20,000–5,000,000 with
    /// --geometry-quality detailed. H3.1 / H3.0: up to 1,500,000 / 1,000,000, 2,000,000 with
    /// --geometry-quality detailed, 150,000 with --quad, 500–20,000 with --smart-low-poly
    /// (500–10,000 as quads). Adaptive when left out.
    #[arg(long, value_name = "N")]
    pub faces: Option<u64>,
    /// Geometry only, no texture or PBR maps (cheaper).
    #[arg(long)]
    pub no_texture: bool,
    /// A texture without PBR maps (metallic, roughness, normal).
    #[arg(long)]
    pub no_pbr: bool,
    /// Texture quality: fast, standard (default), detailed (HD, extra credits) or extreme (8K,
    /// extra credits).
    #[arg(long, value_parser = ["fast", "standard", "detailed", "extreme"])]
    pub texture_quality: Option<String>,
    /// Pin the texture model (v3.5-20260815 is the default).
    #[arg(long, value_parser = ["v3.5-20260815", "v3.0-20250812"])]
    pub texture_version: Option<String>,
    /// Remove baked-in lighting from the reference picture before texturing.
    #[arg(long, conflicts_with = "no_delight")]
    pub delight: bool,
    /// Keep the reference picture's shading.
    #[arg(long)]
    pub no_delight: bool,
    /// H only: standard (default) or detailed (Ultra geometry, extra credits).
    #[arg(long, value_parser = ["standard", "detailed"])]
    pub geometry_quality: Option<String>,
    /// Scale the model to real-world size in metres.
    #[arg(long)]
    pub auto_size: bool,
    /// Quad mesh instead of triangles (H3.1, H3.0 and P2; not H3.5; H quads come as FBX; extra credits).
    #[arg(long)]
    pub quad: bool,
    /// H3.1 and H3.0 only: hand-made-looking low-poly topology for simple objects (extra credits).
    #[arg(long)]
    pub smart_low_poly: bool,
    /// H only: separate editable parts (with --no-texture; extra credits).
    #[arg(long)]
    pub parts: bool,
    /// H only: smaller files with meshopt geometry compression.
    #[arg(long)]
    pub compress: bool,
    /// The forward axis of the exported model: +x (default), -x, +y or -y. Leave it out if the
    /// model will be textured, rigged or converted later; turn it at the end with `convert`.
    #[arg(long, value_parser = ORIENTATIONS, allow_hyphen_values = true)]
    pub export_orientation: Option<String>,
    /// Skip UV unwrapping (faster, smaller).
    #[arg(long)]
    pub no_uv: bool,
    /// Geometry seed: the same seed and input give the same mesh.
    #[arg(long)]
    pub seed: Option<i64>,
    /// Texture seed: keep --seed and change this for a new texture on the same shape.
    #[arg(long)]
    pub texture_seed: Option<i64>,
}

#[derive(clap::Args, Clone, Debug)]
pub struct TextToModelArgs {
    /// What to make, up to 1,024 characters: shape, material, style and scale.
    #[arg(short = 'p', long)]
    pub prompt: String,
    /// What not to make, up to 255 characters.
    #[arg(long)]
    pub negative_prompt: Option<String>,
    /// Seed of the picture Tripo makes from the prompt first.
    #[arg(long)]
    pub image_seed: Option<i64>,
    #[command(flatten)]
    pub options: ModelOptions,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct ImageToModelArgs {
    /// The picture: a file here (PNG, JPEG or WebP, up to 20 MB, uploaded), an https URL, a
    /// file_token, or the task id of a Tripo image task.
    #[arg(short = 'i', long)]
    pub image: String,
    /// Let Tripo improve a low-quality picture first.
    #[arg(long)]
    pub autofix: bool,
    /// Match the texture to the picture's colours (original_image, default) or to the geometry.
    #[arg(long, value_parser = ["original_image", "geometry"])]
    pub texture_alignment: Option<String>,
    /// default (automatic) or align_image (face the picture's viewpoint; textured models only).
    #[arg(long, value_parser = ["default", "align_image"])]
    pub orientation: Option<String>,
    #[command(flatten)]
    pub options: ModelOptions,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct MultiviewToModelArgs {
    /// A view as view=picture (repeat): front (required) plus at least one of left, back and
    /// right. Pictures: files here (uploaded), https URLs or file_tokens.
    #[arg(long, value_name = "VIEW=PICTURE")]
    pub view: Vec<String>,
    /// Instead of --view: the task id of a Tripo image-to-multiview or edit-multiview task.
    #[arg(long, value_name = "TASK_ID", conflicts_with = "view")]
    pub from_task: Option<String>,
    /// Match the texture to the pictures' colours (original_image, default) or to the geometry.
    #[arg(long, value_parser = ["original_image", "geometry"])]
    pub texture_alignment: Option<String>,
    /// default (automatic) or align_image (textured models only).
    #[arg(long, value_parser = ["default", "align_image"])]
    pub orientation: Option<String>,
    #[command(flatten)]
    pub options: ModelOptions,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct TextureArgs {
    /// The model: a Tripo generation task id, a model file here (GLB, glTF, FBX, OBJ or STL, up to
    /// 150 MB, uploaded), a file_token or an https URL.
    pub input: String,
    /// The texture model: v3.5-20260815 (default), v3.0-20250812, or v2.5-20250123 (for models
    /// made with v2.5).
    #[arg(long, value_parser = ["v3.5-20260815", "v3.0-20250812", "v2.5-20250123"])]
    pub model: Option<String>,
    /// Describe the texture ("worn leather with scratches"). Not with --view.
    #[arg(short = 'p', long)]
    pub prompt: Option<String>,
    /// With --prompt: a picture whose art style the texture follows.
    #[arg(long, value_name = "PICTURE", requires = "prompt")]
    pub style_image: Option<String>,
    /// Reference views as view=picture (repeat): front plus at least one of left, back, right.
    #[arg(long, value_name = "VIEW=PICTURE", conflicts_with = "prompt")]
    pub view: Vec<String>,
    /// No PBR maps.
    #[arg(long)]
    pub no_pbr: bool,
    /// fast, standard (default), detailed (HD) or extreme (8K).
    #[arg(long, value_parser = ["fast", "standard", "detailed", "extreme"])]
    pub texture_quality: Option<String>,
    /// Texture seed.
    #[arg(long)]
    pub texture_seed: Option<i64>,
    /// Match the texture to the reference colours (original_image, default) or to the geometry.
    #[arg(long, value_parser = ["original_image", "geometry"])]
    pub texture_alignment: Option<String>,
    /// Only these parts, from a segmentation (repeat; default: all).
    #[arg(long, value_name = "NAME")]
    pub part: Vec<String>,
    /// Smaller files with meshopt geometry compression.
    #[arg(long)]
    pub compress: bool,
    /// Don't bake advanced material effects into the base textures.
    #[arg(long)]
    pub no_bake: bool,
    /// Remove baked-in lighting from the reference picture.
    #[arg(long, conflicts_with = "no_delight")]
    pub delight: bool,
    /// Keep the reference's shading.
    #[arg(long)]
    pub no_delight: bool,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct ConvertArgs {
    /// The model: a Tripo task id, a model file here (GLB, glTF, FBX, OBJ or STL, uploaded), a
    /// file_token or an https URL.
    pub input: String,
    /// GLTF, FBX, USDZ, OBJ, STL or 3MF.
    #[arg(long)]
    pub format: String,
    /// Quad mesh (FBX only; 10,000 faces unless --faces).
    #[arg(long)]
    pub quad: bool,
    /// With --quad: force symmetry.
    #[arg(long, requires = "quad")]
    pub force_symmetry: bool,
    /// Most faces (default: as it is).
    #[arg(long, value_name = "N")]
    pub faces: Option<u64>,
    /// Flatten the model's bottom.
    #[arg(long)]
    pub flatten_bottom: bool,
    /// How deep to flatten (default 0.01).
    #[arg(long, value_name = "DEPTH", requires = "flatten_bottom")]
    pub flatten_bottom_threshold: Option<f64>,
    /// Diffuse texture size in pixels (default 4096).
    #[arg(long, value_name = "PX")]
    pub texture_size: Option<u64>,
    /// JPEG (default), PNG, WEBP, BMP, DPX, HDR, OPEN_EXR, TARGA or TIFF.
    #[arg(long)]
    pub texture_format: Option<String>,
    /// Don't bake advanced materials into the base textures.
    #[arg(long)]
    pub no_bake: bool,
    /// Pack all UVs into one layout.
    #[arg(long)]
    pub pack_uv: bool,
    /// Include vertex colours (OBJ and GLTF only).
    #[arg(long)]
    pub vertex_colors: bool,
    /// Put the pivot at the bottom centre.
    #[arg(long)]
    pub pivot_to_center_bottom: bool,
    /// Scale the exported model by this factor (default 1).
    #[arg(long, value_name = "FACTOR")]
    pub scale: Option<f64>,
    /// Leave out the skeleton and animations.
    #[arg(long)]
    pub no_animation: bool,
    /// Animations in place (no root motion).
    #[arg(long)]
    pub in_place: bool,
    /// Only these parts, from a segmentation (repeat).
    #[arg(long, value_name = "NAME")]
    pub part: Vec<String>,
    /// The forward axis: +x (default), -x, +y or -y.
    #[arg(long, value_parser = ORIENTATIONS, allow_hyphen_values = true)]
    pub export_orientation: Option<String>,
    /// FBX only: blender (default), 3dsmax, mixamo or bake_scale.
    #[arg(long, value_parser = ["blender", "3dsmax", "mixamo", "bake_scale"])]
    pub fbx_preset: Option<String>,
    /// FBX only: embedded (default, one file) or zip (the FBX and its textures in a .zip).
    #[arg(long, value_parser = ["embedded", "zip"])]
    pub texture_packaging: Option<String>,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct RetopoArgs {
    /// The model: a Tripo task id, a model file here (uploaded), a file_token or an https URL.
    pub input: String,
    /// v3.0 (newest; can unwrap UVs too), v2.0 (default: smart high-to-low poly) or v1.0 (basic).
    #[arg(long, value_parser = ["v3.0", "v2.0", "v1.0"])]
    pub model: Option<String>,
    /// Target face count (v3.0: 500–20,000 triangles or 500–10,000 quads; adaptive when left out).
    #[arg(long, value_name = "N")]
    pub faces: Option<u64>,
    /// Quad mesh.
    #[arg(long)]
    pub quad: bool,
    /// v3.0 only: unwrap UVs in the same task (no extra charge).
    #[arg(long)]
    pub smart_uv: bool,
    /// Don't bake the textures onto the new mesh (not v1.0).
    #[arg(long)]
    pub no_bake: bool,
    /// Only these parts, from a segmentation (repeat; not v1.0).
    #[arg(long, value_name = "NAME")]
    pub part: Vec<String>,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct UvArgs {
    /// The model (up to 80,000 triangles): a Tripo task id, a model file here (uploaded), a
    /// file_token or an https URL.
    pub input: String,
    /// UVs only: don't bake the existing textures onto the new layout.
    #[arg(long)]
    pub no_bake: bool,
    /// The forward axis: +x, -x, +y or -y.
    #[arg(long, value_parser = ORIENTATIONS, allow_hyphen_values = true)]
    pub export_orientation: Option<String>,
    /// Smaller files with meshopt geometry compression.
    #[arg(long)]
    pub compress: bool,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct SegmentArgs {
    /// The model: a Tripo task id, a model file here (uploaded), a file_token or an https URL.
    pub input: String,
    /// v1.0-20250506 (default: by geometry) or v2.0-20260430 (beta: semantic, labelled parts).
    #[arg(long, value_parser = ["v1.0-20250506", "v2.0-20260430"])]
    pub model: Option<String>,
    /// v2 only: simple, balanced (default) or detailed.
    #[arg(long, value_parser = ["simple", "balanced", "detailed"])]
    pub granularity: Option<String>,
    /// v2 only: don't split by connected pieces.
    #[arg(long)]
    pub no_split_by_connectivity: bool,
    /// v2 only: a segmentation mask picture to follow (a file, URL or file_token).
    #[arg(long, value_name = "PICTURE")]
    pub ref_image: Option<String>,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct CompleteArgs {
    /// The task id of a `segment` task.
    pub segment_task: String,
    /// Only these parts (node names like tripo_part_0; repeat; default: all).
    #[arg(long, value_name = "NAME")]
    pub part: Vec<String>,
    /// ai_completion (default: AI fills missing geometry) or quick_cap (fast hole sealing, cheaper).
    #[arg(long, value_parser = ["ai_completion", "quick_cap"])]
    pub mode: Option<String>,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct SmartSegmentArgs {
    /// A picture (seg-type image) or a GLB model (seg-type model): a file here (uploaded), an https
    /// URL, a file_token, or a successful task's id.
    pub input: String,
    /// image (makes the model, then splits it) or model (splits a GLB).
    #[arg(long, value_parser = ["image", "model"])]
    pub seg_type: String,
    /// coarse, medium (default) or fine.
    #[arg(long, value_parser = ["coarse", "medium", "fine"])]
    pub granularity: Option<String>,
    /// Which parts to look for ("game character with sword and armor").
    #[arg(long)]
    pub hint: Option<String>,
    /// seg-type model: the model's 4x4 transform, 16 numbers column by column, comma-separated
    /// (default: the identity).
    #[arg(long, value_name = "16 NUMBERS")]
    pub transform: Option<String>,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct RigCheckArgs {
    /// The model: a Tripo generation task id, a model file here (GLB, FBX, OBJ or STL, uploaded), a
    /// file_token or an https URL.
    pub input: String,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct RigArgs {
    /// The model: a Tripo generation task id, a model file here (GLB, FBX, OBJ or STL, uploaded), a
    /// file_token or an https URL.
    pub input: String,
    /// v1.0-20240301 (Tripo's default: humanoids, 90+ presets), v2.5-20260210 (creatures) or
    /// v3.0-20260909 (recommended for humanoids; needed for the preset:idle style animations).
    #[arg(long, value_parser = ["v1.0-20240301", "v2.5-20260210", "v3.0-20260909"])]
    pub model: Option<String>,
    /// biped (default), quadruped, hexapod, octopod, avian, serpentine, aquatic or others (v3.0).
    #[arg(long, value_parser = ["biped", "quadruped", "hexapod", "octopod", "avian", "serpentine", "aquatic", "others"])]
    pub rig_type: Option<String>,
    /// Bone naming for bipeds: tripo (default), mixamo, actorcore, unity, unreal or vrm.
    #[arg(long, value_parser = ["tripo", "mixamo", "actorcore", "unity", "unreal", "vrm"])]
    pub spec: Option<String>,
    /// glb (default) or fbx.
    #[arg(long, value_parser = ["glb", "fbx"])]
    pub out_format: Option<String>,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Args, Clone, Debug)]
pub struct RetargetArgs {
    /// The task id of a rigged model (the rig task, or a later task on it).
    pub rig_task: String,
    /// A preset animation (repeat, up to 5): preset:idle, preset:walk, preset:run … (rig v3.0
    /// bipeds), preset:quadruped:walk …, or preset:biped:<name> (rig v1.0).
    #[arg(long, value_name = "PRESET", required = true)]
    pub animation: Vec<String>,
    /// glb (default) or fbx.
    #[arg(long, value_parser = ["glb", "fbx"])]
    pub out_format: Option<String>,
    /// The animation only, without the mesh.
    #[arg(long)]
    pub no_geometry: bool,
    /// Animate in place (no root motion).
    #[arg(long)]
    pub in_place: bool,
    #[command(flatten)]
    pub spend: Spend,
    #[command(flatten)]
    pub wait: WaitArgs,
}

#[derive(clap::Subcommand, Clone, Debug)]
pub enum TaskCommand {
    /// A task's status, progress, cost and result addresses (free).
    Get {
        /// The task id.
        id: String,
    },
    /// Wait for a task (exit code 10 if it's still running at --timeout; 9 if it failed).
    Wait {
        /// The task id.
        id: String,
        /// Stop waiting after this long (90s, 10m): the task keeps running.
        #[arg(long, value_name = "DURATION")]
        timeout: Option<String>,
        /// Then download its model into this folder.
        #[arg(long, value_name = "FOLDER")]
        out: Option<PathBuf>,
    },
}

#[derive(clap::Args, Clone, Debug)]
pub struct DownloadArgs {
    /// The task id (finished).
    pub id: String,
    /// The folder to save into.
    #[arg(long, value_name = "FOLDER")]
    pub out: PathBuf,
    /// Also the preview pictures and other result files, not only the model.
    #[arg(long)]
    pub all: bool,
    /// The model must be in this format (glb, fbx, zip, usdz …); otherwise it says how to convert.
    #[arg(long)]
    pub format: Option<String>,
}

#[derive(clap::Args, Clone, Debug)]
pub struct ImportArgs {
    /// The id of a finished Tripo task whose model is a GLB.
    pub id: String,
    /// Its name in the game (letters, digits and dashes; default: tripo-<id start>).
    #[arg(long)]
    pub name: Option<String>,
    /// Its size in metres: the longest side, or the height with --height (default: as it is).
    #[arg(long, value_name = "METRES")]
    pub size: Option<f64>,
    /// --size is its height (for characters and props that stand), not its longest side.
    #[arg(long)]
    pub height: bool,
    /// Turn it so it faces the right way: forward, back, left, right, or degrees.
    #[arg(long)]
    pub facing: Option<String>,
    /// Replace a model of the same name.
    #[arg(long)]
    pub force: bool,
}

#[derive(clap::Args, Clone, Debug)]
pub struct TripoArgs {
    /// Print JSON (always, when stdout isn't a terminal).
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: TripoCommand,
}

#[derive(clap::Subcommand, Clone, Debug)]
pub enum TripoCommand {
    /// The Tripo account's credits: available and frozen (free).
    Balance,
    /// A 3D model from a text prompt (paid).
    TextToModel(TextToModelArgs),
    /// A 3D model from one picture (paid).
    ImageToModel(ImageToModelArgs),
    /// A 3D model from 2–4 views of the same object (paid).
    MultiviewToModel(MultiviewToModelArgs),
    /// New textures on an existing model, from a prompt or reference views (paid).
    Texture(TextureArgs),
    /// Convert a model to GLTF, FBX, USDZ, OBJ, STL or 3MF, with mesh and export options (paid).
    Convert(ConvertArgs),
    /// Retopology: fewer faces, clean topology, optional quads and UVs (paid).
    Retopo(RetopoArgs),
    /// Smart UV: unwrap again and remap the textures, rig and animation (paid).
    Uv(UvArgs),
    /// Split a model into parts (paid).
    Segment(SegmentArgs),
    /// Fill in the missing geometry of segmented parts (paid).
    Complete(CompleteArgs),
    /// From a picture or a GLB to a model split into parts, in one go (paid).
    SmartSegment(SmartSegmentArgs),
    /// Can this model be rigged, and as what (free)?
    RigCheck(RigCheckArgs),
    /// Add a skeleton (paid).
    Rig(RigArgs),
    /// Put preset animations on a rigged model (paid, per animation).
    Retarget(RetargetArgs),
    /// A task: get it, or wait for it.
    Task {
        #[command(subcommand)]
        what: TaskCommand,
    },
    /// Download a finished task's model (and with --all, its previews) (free).
    Download(DownloadArgs),
    /// Bring a finished task's model into the game in this folder: sized, grounded, facing
    /// forward, with a note of how it was made (free).
    Import(ImportArgs),
}

// ------------------------------------------------------------------------------------ jobs

/// What a command prints.
pub struct Reply {
    pub value: Value,
    pub text: String,
}

/// One paid task, before it's sent.
struct Job {
    what: String,
    endpoint: &'static str,
    body: Value,
    quote: Quote,
    uploads: Vec<Upload>,
}

fn put(body: &mut Map<String, Value>, key: &str, value: impl Into<Value>) {
    body.insert(key.into(), value.into());
}

fn put_some<T: Into<Value>>(body: &mut Map<String, Value>, key: &str, value: Option<T>) {
    if let Some(v) = value {
        body.insert(key.into(), v.into());
    }
}

fn delight(on: bool, off: bool) -> Option<bool> {
    if off { Some(false) } else if on { Some(true) } else { None }
}

/// price → spend guard → uploads → create → return at once, or wait (and download).
fn run_job(job: Job, spend_flags: &Spend, wait: &WaitArgs, out: Out, connect: &dyn Fn() -> ZResult<Api>) -> ZResult<Reply> {
    let timeout = match &wait.timeout {
        Some(t) => jobs::parse_duration(t)?,
        None => Duration::from_secs(24 * 3600),
    };
    let credits = job.quote.credits();
    let quote = job.quote.to_json();
    let flags = SpendArgs { dry_run: spend_flags.dry_run, max_credits: spend_flags.max_credits, yes: spend_flags.yes, idempotency_key: None };
    let what = format!("Tripo {}", job.what);
    if spend::authorize(credits, &quote, &flags, &what).map_err(|e| e.details(json!({ "service": "tripo", "credits": credits, "lines": quote["lines"], "exact": job.quote.exact(), "prices": PRICES_URL })))? == Decision::DryRun {
        let value = spend::dry_run_value(
            credits,
            &quote,
            json!({ "service": "tripo", "unit": "Tripo credits (1 credit = $0.01)", "exact": job.quote.exact(), "notes": job.quote.notes, "prices": PRICES_URL, "request": { "endpoint": format!("POST {}", job.endpoint), "body": job.body } }),
        );
        let text = format!("{what} would cost about {credits} Tripo credit{} (${:.2}). Nothing was uploaded, sent or spent.", if credits == 1 { "" } else { "s" }, credits as f64 / 100.0);
        return Ok(Reply { value, text });
    }
    let api = connect()?;
    let mut body = job.body;
    for upload in &job.uploads {
        out.note(&format!("Uploading {} to Tripo...", upload.path.display()));
        let token = api.upload(&upload.path)?;
        fill(&mut body, &upload.placeholder, &token);
    }
    out.note(&format!("Starting {what}..."));
    let created = api.post(job.endpoint, &body).map_err(|e| match e.code.as_str() {
        "NETWORK_ERROR" | "REQUEST_TIMEOUT" => e.hint("The task may have started anyway: check the person's Tripo task list before trying again, so it isn't paid twice."),
        "INSUFFICIENT_CREDITS" => match balance(&api) {
            Ok(b) => {
                let mut details = e.details.clone();
                details["balance"] = b;
                details["credits"] = json!(credits);
                e.details(details)
            }
            Err(_) => e,
        },
        _ => e,
    })?;
    let id = created["task_id"].as_str().ok_or_else(|| ZettaError::new("INVALID_RESPONSE", "Tripo didn't say which task it started."))?.to_string();
    if !(wait.wait || wait.out.is_some()) {
        let value = json!({ "service": "tripo", "taskId": id, "estimatedCredits": credits, "next": format!("z3d tripo task wait {id} --timeout 90s") });
        let text = format!("Started Tripo task {id} ({}, about {credits} credits). Wait for it with `z3d tripo task wait {id} --timeout 90s`.", job.what);
        return Ok(Reply { value, text });
    }
    let task = wait_noting(&api, &id, timeout, out)?;
    let mut value = summary(&task);
    value["estimatedCredits"] = json!(credits);
    if let Some(folder) = &wait.out {
        value["files"] = json!(download_files(&task, folder, false, None)?);
    }
    let text = done_text(&id, &value);
    Ok(Reply { value, text })
}

fn wait_noting(api: &Api, id: &str, timeout: Duration, out: Out) -> ZResult<Value> {
    let mut last = String::new();
    wait_task(api, id, timeout, |t| {
        let line = format!("{} {}%", status_of(t), t["progress"].as_i64().unwrap_or(0));
        if line != last {
            out.note(&format!("Tripo task {id}: {line}"));
            last = line;
        }
    })
}

fn done_text(id: &str, value: &Value) -> String {
    let files: Vec<String> = value["files"].as_array().map(|a| a.iter().filter_map(|f| f["path"].as_str().map(str::to_string)).collect()).unwrap_or_default();
    let cost = value["creditsConsumed"].as_f64().map(|c| format!(" ({c} credits)")).unwrap_or_default();
    if files.is_empty() { format!("Tripo task {id} is done{cost}.\n{}", crate::zetta::pretty(&value["output"])) } else { format!("Tripo task {id} is done{cost}. Downloaded:\n  {}", files.join("\n  ")) }
}

// ------------------------------------------------------------------------------- generation

#[derive(Clone, Copy, PartialEq, Debug)]
enum Gen {
    Text,
    Image,
    Multiview,
}

/// Checks a generation's options against the docs' rules, writes them into `body`, and prices it.
fn generation(kind: Gen, o: &ModelOptions, body: &mut Map<String, Value>) -> ZResult<Quote> {
    let model = o.model.clone().unwrap_or_else(|| DEFAULT_MODEL.to_string());
    let p_series = model.starts_with('P');
    let p2 = model.starts_with("P2");
    let h35 = model.starts_with("v3.5");
    let label = match model.as_str() {
        "v3.5-20261108" => "H3.5",
        "v3.1-20260211" => "H3.1",
        "v3.0-20250812" => "H3.0",
        "P1-20260311" => "P1",
        _ => "P2",
    };
    let detailed_geometry = o.geometry_quality.as_deref() == Some("detailed");
    let textured = !o.no_texture;
    let mut problems: Vec<String> = Vec::new();
    if p_series {
        for (on, flag) in [(o.geometry_quality.is_some(), "--geometry-quality"), (o.smart_low_poly, "--smart-low-poly"), (o.parts, "--parts"), (o.compress, "--compress")] {
            if on {
                problems.push(format!("{flag} is for the H series (v3.x), not {label}."));
            }
        }
        if o.quad && !p2 {
            problems.push("--quad on the P series is P2-20260801 only.".into());
        }
    }
    if h35 {
        if o.quad {
            problems.push("H3.5 (v3.5-20261108) makes triangles only: for quads use --model P2-20260801 (native quads) or v3.1-20260211 (H3.1), or `z3d tripo retopo --quad` afterwards.".into());
        }
        if o.smart_low_poly {
            problems.push("H3.5 (v3.5-20261108) has no --smart-low-poly: use --model P2-20260801, or v3.1-20260211, or `z3d tripo retopo` afterwards.".into());
        }
    }
    if o.parts {
        if textured {
            problems.push("--parts makes untextured parts: add --no-texture.".into());
        }
        if o.quad || o.smart_low_poly {
            problems.push("--parts doesn't go with --quad or --smart-low-poly.".into());
        }
    }
    if !textured {
        for (on, flag) in [(o.texture_quality.is_some(), "--texture-quality"), (o.texture_version.is_some(), "--texture-version"), (o.delight || o.no_delight, "--delight"), (o.texture_seed.is_some(), "--texture-seed"), (o.no_pbr, "--no-pbr")] {
            if on {
                problems.push(format!("{flag} needs a texture; leave out --no-texture."));
            }
        }
    }
    if let Some(faces) = o.faces {
        let (lo, hi, rule) = if h35 && detailed_geometry {
            (20_000, 5_000_000, "H3.5 with detailed geometry: 20,000–5,000,000")
        } else if h35 {
            (20_000, 2_000_000, "H3.5: 20,000–2,000,000")
        } else if model == "P1-20260311" {
            (50, 20_000, "P1: 50–20,000")
        } else if p2 && o.quad {
            (48, 25_000, "P2 quads: 48–25,000")
        } else if p2 {
            (48, 50_000, "P2 triangles: 48–50,000")
        } else if o.smart_low_poly && o.quad {
            (500, 10_000, "smart low-poly quads: 500–10,000")
        } else if o.smart_low_poly {
            (500, 20_000, "smart low-poly: 500–20,000")
        } else if o.quad {
            (1, 150_000, "H quads: up to 150,000")
        } else if detailed_geometry {
            (1, 2_000_000, "H with detailed geometry: up to 2,000,000")
        } else if model == "v3.0-20250812" {
            (1, 1_000_000, "H3.0: up to 1,000,000")
        } else {
            (1, 1_500_000, "H3.1: up to 1,500,000")
        };
        if faces < lo || faces > hi {
            problems.push(format!("--faces {faces} is out of range ({rule})."));
        }
    }
    if !problems.is_empty() {
        return Err(ZettaError::new("INVALID_INPUT", format!("These options don't work together: {}", problems.join(" "))).details(json!({ "problems": problems })));
    }
    put(body, "model", model.clone());
    put_some(body, "face_limit", o.faces);
    if !textured {
        put(body, "texture", false);
        put(body, "pbr", false);
    } else if o.no_pbr {
        put(body, "pbr", false);
    }
    put_some(body, "texture_seed", o.texture_seed);
    put_some(body, "texture_quality", o.texture_quality.clone());
    put_some(body, "texture_version", o.texture_version.clone());
    put_some(body, "delight", delight(o.delight, o.no_delight));
    put_some(body, "geometry_quality", o.geometry_quality.clone());
    if o.auto_size {
        put(body, "auto_size", true);
    }
    if o.quad {
        put(body, "quad", true);
    }
    if o.smart_low_poly {
        put(body, "smart_low_poly", true);
    }
    if o.parts {
        put(body, "generate_parts", true);
    }
    if o.compress {
        put(body, "compress", "geometry");
    }
    put_some(body, "export_orientation", o.export_orientation.clone());
    if o.no_uv {
        put(body, "export_uv", false);
    }
    put_some(body, "model_seed", o.seed);

    let mut quote = Quote::default();
    let (table, task) = match (kind, label) {
        (Gen::Text, "P1") => (P1_TEXT, "Text to 3D"),
        (Gen::Image, "P1") => (P1_IMAGE, "Image to 3D"),
        (Gen::Multiview, "P1") => (P1_MULTIVIEW, "Multiview to 3D"),
        (Gen::Text, "P2") => (P2_ANY, "Text to 3D"),
        (Gen::Image, "P2") => (P2_ANY, "Image to 3D"),
        (Gen::Multiview, "P2") => (P2_ANY, "Multiview to 3D"),
        (Gen::Text, _) => (H_TEXT, "Text to 3D"),
        (Gen::Image, _) => (H_IMAGE, "Image to 3D"),
        (Gen::Multiview, _) => (H_MULTIVIEW, "Multiview to 3D"),
    };
    let base_label = format!("{task}, {label}, {}", if textured { "standard texture" } else { "no texture" });
    let base = if textured { table.1 } else { table.0 };
    if h35 {
        quote.assumed("base", base_label, base, "Tripo's price list here covers H3.1 and H3.0; H3.5 is counted at the same H series price. The task's charge is what Tripo bills.");
    } else {
        quote.line("base", base_label, base);
    }
    let p_texture_note = "Tripo's price list says P series texture add-ons match P1 but gives no P1 figures; this uses the H series add-on.";
    match o.texture_quality.as_deref() {
        Some("detailed") if p_series => quote.assumed("hd_texture", "HD texture (detailed)", ADD_HD_TEXTURE, p_texture_note),
        Some("detailed") => quote.line("hd_texture", "HD texture (detailed)", ADD_HD_TEXTURE),
        Some("extreme") if p_series => quote.assumed("8k_texture", "8K Ultra texture (extreme)", ADD_8K_TEXTURE, p_texture_note),
        Some("extreme") => quote.line("8k_texture", "8K Ultra texture (extreme)", ADD_8K_TEXTURE),
        _ => {}
    }
    if detailed_geometry {
        quote.line("hd_geometry", "HD geometry quality (detailed)", ADD_HD_GEOMETRY);
    }
    if o.quad && p2 {
        quote.assumed("quad", "Quad mesh", ADD_QUAD, "Tripo's price list says P2 supports quads but gives no quad add-on for it; this counts the H series quad add-on to be safe.");
    } else if o.quad {
        quote.line("quad", "Quad mesh", ADD_QUAD);
    }
    if o.smart_low_poly {
        quote.line("smart_low_poly", "Smart low-poly", ADD_SMART_LOW_POLY);
    }
    if o.parts {
        quote.line("parts", "Generate parts", ADD_PARTS);
    }
    Ok(quote)
}

fn text_to_model(a: &TextToModelArgs) -> ZResult<Job> {
    let prompt = a.prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > MAX_PROMPT {
        return Err(ZettaError::usage(format!("--prompt is 1 to {MAX_PROMPT} characters.")));
    }
    let mut body = Map::new();
    put(&mut body, "prompt", prompt);
    if let Some(n) = &a.negative_prompt {
        if n.chars().count() > MAX_NEGATIVE_PROMPT {
            return Err(ZettaError::usage(format!("--negative-prompt is up to {MAX_NEGATIVE_PROMPT} characters.")));
        }
        put(&mut body, "negative_prompt", n.as_str());
    }
    put_some(&mut body, "image_seed", a.image_seed);
    let quote = generation(Gen::Text, &a.options, &mut body)?;
    Ok(Job { what: "text to model".into(), endpoint: "/generation/text-to-model", body: Value::Object(body), quote, uploads: Vec::new() })
}

fn image_to_model(a: &ImageToModelArgs) -> ZResult<Job> {
    let mut uploads = Vec::new();
    let mut body = Map::new();
    put(&mut body, "input", input(&a.image, Accepts { task: true, file: FileKind::Image }, "--image", &mut uploads)?);
    if a.autofix {
        put(&mut body, "enable_image_autofix", true);
    }
    put_some(&mut body, "texture_alignment", a.texture_alignment.clone());
    put_some(&mut body, "orientation", a.orientation.clone());
    let quote = generation(Gen::Image, &a.options, &mut body)?;
    Ok(Job { what: "image to model".into(), endpoint: "/generation/image-to-model", body: Value::Object(body), quote, uploads })
}

fn multiview_to_model(a: &MultiviewToModelArgs) -> ZResult<Job> {
    let mut uploads = Vec::new();
    let mut body = Map::new();
    let inputs = match &a.from_task {
        Some(t) => vec![json!({ "task_id": check_task_id(t)? })],
        None if a.view.is_empty() => return Err(ZettaError::usage("Give --view front=<picture> and at least one more view, or --from-task <id>.")),
        None => views(&a.view, &mut uploads)?,
    };
    put(&mut body, "inputs", inputs);
    put_some(&mut body, "texture_alignment", a.texture_alignment.clone());
    put_some(&mut body, "orientation", a.orientation.clone());
    let quote = generation(Gen::Multiview, &a.options, &mut body)?;
    Ok(Job { what: "multiview to model".into(), endpoint: "/generation/multiview-to-model", body: Value::Object(body), quote, uploads })
}

// ------------------------------------------------------------------------------- processing

const MODEL_INPUT: Accepts = Accepts { task: true, file: FileKind::Model(&MODEL_FORMATS) };

fn texture(a: &TextureArgs) -> ZResult<Job> {
    let mut uploads = Vec::new();
    let mut body = Map::new();
    put(&mut body, "input", input(&a.input, MODEL_INPUT, "The model", &mut uploads)?);
    if a.texture_quality.as_deref() == Some("fast") && a.model.as_deref() == Some("v2.5-20250123") {
        return Err(ZettaError::usage("--texture-quality fast runs on the v3.5 texture model, not v2.5-20250123."));
    }
    put_some(&mut body, "model", a.model.clone());
    if let Some(text) = &a.prompt {
        let mut prompt = json!({ "text": text });
        if let Some(style) = &a.style_image {
            let value = input(style, Accepts { task: false, file: FileKind::Image }, "--style-image", &mut uploads)?;
            prompt["style_image"] = picture_object(&value);
        }
        put(&mut body, "texture_prompt", prompt);
    } else if !a.view.is_empty() {
        put(&mut body, "texture_prompt", json!({ "images": views(&a.view, &mut uploads)? }));
    }
    if a.no_pbr {
        put(&mut body, "pbr", false);
    }
    put_some(&mut body, "texture_seed", a.texture_seed);
    put_some(&mut body, "texture_alignment", a.texture_alignment.clone());
    put_some(&mut body, "texture_quality", a.texture_quality.clone());
    if !a.part.is_empty() {
        put(&mut body, "part_names", a.part.clone());
    }
    if a.compress {
        put(&mut body, "compress", "geometry");
    }
    if a.no_bake {
        put(&mut body, "bake", false);
    }
    put_some(&mut body, "delight", delight(a.delight, a.no_delight));
    let mut quote = Quote::default();
    match a.texture_quality.as_deref() {
        Some("fast") => quote.line("texture_fast", "Texture (fast)", TEXTURE_FAST),
        Some("detailed") => quote.line("texture_hd", "Texture (HD)", TEXTURE_HD),
        Some("extreme") => quote.line("texture_8k", "Texture (8K Ultra)", TEXTURE_8K),
        _ => quote.line("texture_standard", "Texture (standard)", TEXTURE_STANDARD),
    }
    Ok(Job { what: "texture".into(), endpoint: "/models/texture", body: Value::Object(body), quote, uploads })
}

fn convert(a: &ConvertArgs) -> ZResult<Job> {
    let format = a.format.trim().to_ascii_uppercase();
    if !["GLTF", "FBX", "USDZ", "OBJ", "STL", "3MF"].contains(&format.as_str()) {
        return Err(ZettaError::usage(format!("--format {}: GLTF, FBX, USDZ, OBJ, STL or 3MF.", a.format)));
    }
    let texture_format = a.texture_format.as_deref().map(|t| t.trim().to_ascii_uppercase());
    if let Some(t) = &texture_format
        && !["JPEG", "PNG", "WEBP", "BMP", "DPX", "HDR", "OPEN_EXR", "TARGA", "TIFF"].contains(&t.as_str())
    {
        return Err(ZettaError::usage(format!("--texture-format {t}: JPEG, PNG, WEBP, BMP, DPX, HDR, OPEN_EXR, TARGA or TIFF.")));
    }
    let fbx = format == "FBX";
    if a.quad && !fbx {
        return Err(ZettaError::usage("--quad output is always FBX: use --format FBX."));
    }
    if a.vertex_colors && !matches!(format.as_str(), "OBJ" | "GLTF") {
        return Err(ZettaError::usage("--vertex-colors is for OBJ and GLTF only."));
    }
    if (a.texture_packaging.is_some() || a.fbx_preset.is_some()) && !fbx {
        return Err(ZettaError::usage("--texture-packaging and --fbx-preset are for --format FBX."));
    }
    let mut uploads = Vec::new();
    let mut body = Map::new();
    put(&mut body, "input", input(&a.input, MODEL_INPUT, "The model", &mut uploads)?);
    put(&mut body, "format", format.clone());
    if a.quad {
        put(&mut body, "quad", true);
    }
    if a.force_symmetry {
        put(&mut body, "force_symmetry", true);
    }
    put_some(&mut body, "face_limit", a.faces);
    if a.flatten_bottom {
        put(&mut body, "flatten_bottom", true);
    }
    put_some(&mut body, "flatten_bottom_threshold", a.flatten_bottom_threshold);
    put_some(&mut body, "texture_size", a.texture_size);
    put_some(&mut body, "texture_format", texture_format.clone());
    if a.no_bake {
        put(&mut body, "bake", false);
    }
    if a.pack_uv {
        put(&mut body, "pack_uv", true);
    }
    if a.vertex_colors {
        put(&mut body, "export_vertex_colors", true);
    }
    if a.pivot_to_center_bottom {
        put(&mut body, "pivot_to_center_bottom", true);
    }
    put_some(&mut body, "scale_factor", a.scale);
    if a.no_animation {
        put(&mut body, "with_animation", false);
    }
    if a.in_place {
        put(&mut body, "animate_in_place", true);
    }
    if !a.part.is_empty() {
        put(&mut body, "part_names", a.part.clone());
    }
    put_some(&mut body, "export_orientation", a.export_orientation.clone());
    put_some(&mut body, "fbx_preset", a.fbx_preset.clone());
    put_some(&mut body, "texture_packaging", a.texture_packaging.clone());
    // Any non-default value of these is billed as an advanced conversion.
    let advanced = a.quad
        || a.faces.is_some()
        || a.flatten_bottom
        || a.flatten_bottom_threshold.is_some_and(|t| (t - 0.01).abs() > 1e-12)
        || a.texture_size.is_some_and(|s| s != 4096)
        || texture_format.as_deref().is_some_and(|t| t != "JPEG")
        || a.pivot_to_center_bottom
        || a.scale.is_some_and(|s| (s - 1.0).abs() > 1e-12);
    let mut quote = Quote::default();
    if advanced {
        quote.line("convert_advanced", format!("Format convert to {format} (advanced)"), CONVERT_ADVANCED);
    } else {
        quote.line("convert_basic", format!("Format convert to {format} (basic)"), CONVERT_BASIC);
    }
    Ok(Job { what: format!("convert to {format}"), endpoint: "/models/convert", body: Value::Object(body), quote, uploads })
}

fn retopo(a: &RetopoArgs) -> ZResult<Job> {
    let model = a.model.as_deref().unwrap_or("v2.0");
    if a.smart_uv && model != "v3.0" {
        return Err(ZettaError::usage("--smart-uv is for --model v3.0."));
    }
    if model == "v1.0" && (a.no_bake || !a.part.is_empty()) {
        return Err(ZettaError::usage("v1.0 takes neither --no-bake nor --part."));
    }
    if model == "v3.0"
        && let Some(f) = a.faces
    {
        let hi = if a.quad { 10_000 } else { 20_000 };
        if !(500..=hi).contains(&f) {
            return Err(ZettaError::usage(format!("--faces {f}: v3.0 takes 500–{} {}.", jobs_count(hi), if a.quad { "quads" } else { "triangles" })));
        }
    }
    let mut uploads = Vec::new();
    let mut body = Map::new();
    put(&mut body, "input", input(&a.input, MODEL_INPUT, "The model", &mut uploads)?);
    put_some(&mut body, "model", a.model.clone());
    put_some(&mut body, "face_limit", a.faces);
    if a.quad {
        put(&mut body, "quad", true);
    }
    if a.smart_uv {
        put(&mut body, "smart_uv", true);
    }
    if a.no_bake {
        put(&mut body, "bake", false);
    }
    if !a.part.is_empty() {
        put(&mut body, "part_names", a.part.clone());
    }
    let mut quote = Quote::default();
    match (model, a.quad) {
        ("v3.0", true) => quote.line("retopo_v3_quad", "Retopology (v3.0 quad)", RETOPO_V3_QUAD),
        ("v3.0", false) => quote.line("retopo_v3_triangle", "Retopology (v3.0 triangle)", RETOPO_V3_TRIANGLE),
        ("v1.0", _) => quote.line("retopo_v1", "Retopology (v1.0 basic)", RETOPO_V1),
        _ => quote.line("retopo_v2", "Retopology (v2.0 smart)", RETOPO_V2),
    }
    Ok(Job { what: "retopology".into(), endpoint: "/mesh/decimate", body: Value::Object(body), quote, uploads })
}

fn jobs_count(n: u64) -> String {
    crate::zetta::generate::format_count(n)
}

fn uv(a: &UvArgs) -> ZResult<Job> {
    let mut uploads = Vec::new();
    let mut body = Map::new();
    put(&mut body, "input", input(&a.input, MODEL_INPUT, "The model", &mut uploads)?);
    if a.no_bake {
        put(&mut body, "bake", false);
    }
    put_some(&mut body, "export_orientation", a.export_orientation.clone());
    if a.compress {
        put(&mut body, "compress", "geometry");
    }
    let mut quote = Quote::default();
    quote.line("smart_uv", "Smart UV", SMART_UV);
    Ok(Job { what: "smart UV".into(), endpoint: "/mesh/uv", body: Value::Object(body), quote, uploads })
}

fn segment(a: &SegmentArgs) -> ZResult<Job> {
    let v2 = a.model.as_deref() == Some("v2.0-20260430");
    if !v2 && (a.granularity.is_some() || a.no_split_by_connectivity || a.ref_image.is_some()) {
        return Err(ZettaError::usage("--granularity, --no-split-by-connectivity and --ref-image are for --model v2.0-20260430."));
    }
    let mut uploads = Vec::new();
    let mut body = Map::new();
    put(&mut body, "input", input(&a.input, MODEL_INPUT, "The model", &mut uploads)?);
    put_some(&mut body, "model", a.model.clone());
    put_some(&mut body, "segmentation_granularity", a.granularity.clone());
    if a.no_split_by_connectivity {
        put(&mut body, "split_by_connectivity", false);
    }
    if let Some(r) = &a.ref_image {
        put(&mut body, "ref_image", input(r, Accepts { task: false, file: FileKind::Image }, "--ref-image", &mut uploads)?);
    }
    let mut quote = Quote::default();
    quote.line("segment", "Segmentation", SEGMENT);
    Ok(Job { what: "segmentation".into(), endpoint: "/mesh/segment", body: Value::Object(body), quote, uploads })
}

fn complete(a: &CompleteArgs) -> ZResult<Job> {
    let mut body = Map::new();
    put(&mut body, "input", check_task_id(&a.segment_task)?);
    if !a.part.is_empty() {
        put(&mut body, "part_names", a.part.clone());
    }
    put_some(&mut body, "completion_mode", a.mode.clone());
    let mut quote = Quote::default();
    if a.mode.as_deref() == Some("quick_cap") {
        quote.line("complete_quick_cap", "Part completion (quick cap)", COMPLETE_QUICK_CAP);
    } else {
        quote.line("complete_ai", "Part completion (AI)", COMPLETE_AI);
    }
    Ok(Job { what: "part completion".into(), endpoint: "/mesh/complete", body: Value::Object(body), quote, uploads: Vec::new() })
}

fn smart_segment(a: &SmartSegmentArgs) -> ZResult<Job> {
    let model = a.seg_type == "model";
    if a.transform.is_some() && !model {
        return Err(ZettaError::usage("--transform is for --seg-type model."));
    }
    let mut uploads = Vec::new();
    let mut body = Map::new();
    put(&mut body, "seg_type", a.seg_type.clone());
    let accepts = if model { Accepts { task: true, file: FileKind::Model(&["glb"]) } } else { Accepts { task: true, file: FileKind::Image } };
    put(&mut body, "input", input(&a.input, accepts, "The input", &mut uploads)?);
    put_some(&mut body, "granularity", a.granularity.clone());
    put_some(&mut body, "hint", a.hint.clone());
    if model {
        let matrix: Vec<f64> = match &a.transform {
            Some(t) => t.split(',').map(|n| n.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| ZettaError::usage("--transform is 16 comma-separated numbers."))?,
            None => vec![1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        };
        if matrix.len() != 16 {
            return Err(ZettaError::usage("--transform is 16 comma-separated numbers (a 4x4 matrix, column by column)."));
        }
        put(&mut body, "transform", matrix);
    }
    let mut quote = Quote::default();
    if model {
        quote.line("smart_segment_model", "Smart segmentation (model)", SMART_SEGMENT_MODEL);
    } else {
        quote.line("smart_segment_image", "Smart segmentation (image)", SMART_SEGMENT_IMAGE);
    }
    Ok(Job { what: "smart segmentation".into(), endpoint: "/mesh/smartsegment", body: Value::Object(body), quote, uploads })
}

fn rig_check(a: &RigCheckArgs) -> ZResult<Job> {
    let mut uploads = Vec::new();
    let mut body = Map::new();
    put(&mut body, "input", input(&a.input, Accepts { task: true, file: FileKind::Model(&RIG_FORMATS) }, "The model", &mut uploads)?);
    let mut quote = Quote::default();
    quote.line("rig_check", "Rig check (free)", RIG_CHECK);
    Ok(Job { what: "rig check".into(), endpoint: "/animations/rig-check", body: Value::Object(body), quote, uploads })
}

fn rig(a: &RigArgs) -> ZResult<Job> {
    if a.rig_type.as_deref() == Some("others") && a.model.as_deref() != Some("v3.0-20260909") {
        return Err(ZettaError::usage("--rig-type others needs --model v3.0-20260909."));
    }
    if matches!(a.spec.as_deref(), Some("actorcore" | "unity" | "unreal" | "vrm")) && a.model.as_deref() != Some("v3.0-20260909") {
        return Err(ZettaError::usage("--spec actorcore, unity, unreal and vrm need --model v3.0-20260909."));
    }
    let mut uploads = Vec::new();
    let mut body = Map::new();
    put(&mut body, "input", input(&a.input, Accepts { task: true, file: FileKind::Model(&RIG_FORMATS) }, "The model", &mut uploads)?);
    put_some(&mut body, "model", a.model.clone());
    put_some(&mut body, "rig_type", a.rig_type.clone());
    put_some(&mut body, "spec", a.spec.clone());
    put_some(&mut body, "out_format", a.out_format.clone());
    let mut quote = Quote::default();
    quote.line("rig", "Auto rig", RIG);
    Ok(Job { what: "rig".into(), endpoint: "/animations/rig", body: Value::Object(body), quote, uploads })
}

fn retarget(a: &RetargetArgs) -> ZResult<Job> {
    if a.animation.len() > 5 {
        return Err(ZettaError::usage("Up to 5 --animation presets per task."));
    }
    if let Some(bad) = a.animation.iter().find(|p| !p.starts_with("preset:")) {
        return Err(ZettaError::usage(format!("--animation {bad}: presets start with preset: (preset:walk, preset:quadruped:walk, preset:biped:wave_goodbye_01 …).")));
    }
    let mut body = Map::new();
    put(&mut body, "input", check_task_id(&a.rig_task)?);
    if a.animation.len() == 1 {
        put(&mut body, "animation", a.animation[0].clone());
    } else {
        put(&mut body, "animations", a.animation.clone());
    }
    put_some(&mut body, "out_format", a.out_format.clone());
    if a.no_geometry {
        put(&mut body, "export_with_geometry", false);
    }
    if a.in_place {
        put(&mut body, "animate_in_place", true);
    }
    let n = a.animation.len() as u64;
    let mut quote = Quote::default();
    quote.line("retarget", format!("Animation retarget × {n}"), RETARGET_PER_ANIMATION * n);
    Ok(Job { what: format!("retarget ({n} animation{})", if n == 1 { "" } else { "s" }), endpoint: "/animations/retarget", body: Value::Object(body), quote, uploads: Vec::new() })
}

// ----------------------------------------------------------------------------------- import

/// Brings a finished task's GLB into `game`.
fn import(api: &Api, game: &Game, a: &ImportArgs, out: Out) -> ZResult<Value> {
    let id = check_task_id(&a.id)?;
    let placing = bring::ImportArgs { source: id.clone(), name: a.name.clone(), size: a.size, height: a.height, facing: a.facing.clone(), force: a.force, outfit: None };
    let task = get_task(api, &id)?;
    if ended_badly(&task) {
        return Err(failed(&task));
    }
    if status_of(&task) != "success" {
        let mut e = ZettaError::new("TASK_NOT_READY", format!("Tripo task {id} isn't finished yet ({}).", status_of(&task))).hint(format!("Wait for it: `z3d tripo task wait {id} --timeout 90s`, then import it."));
        e.status = 409;
        return Err(e);
    }
    let Some((field, url)) = output_files(&task, false).into_iter().next() else {
        return Err(ZettaError::new("NOT_FOUND", format!("Tripo task {id} has no model to import.")).details(summary(&task)));
    };
    let scratch = game.dir.join(".z3d").join("tripo-import");
    std::fs::create_dir_all(&scratch)?;
    out.note(&format!("Downloading Tripo task {id}'s model..."));
    let file = scratch.join("model.download");
    let fetched = plain_client().download(&url, &file).and_then(|_| std::fs::read(&file).map_err(ZettaError::from));
    let _ = std::fs::remove_dir_all(&scratch);
    let bytes = fetched?;
    if !bytes.starts_with(b"glTF") {
        return Err(ZettaError::new("INVALID_INPUT", format!("Tripo task {id}'s model is {}, not a GLB, so it can't be brought in as it is.", sniff(&bytes)))
            .hint("Import a task whose model is a GLB: generations, texture, rig and retarget tasks (rig and retarget with --out-format glb). Or download it: `z3d tripo download <id> --out <folder>`."));
    }
    let mut fields = Map::new();
    fields.insert("task_id".into(), json!(id));
    for (from, to) in [("type", "task_type"), ("credits_consumed", "credits_consumed"), ("created_at", "made_at"), ("completed_at", "completed_at")] {
        if !task[from].is_null() {
            fields.insert(to.into(), task[from].clone());
        }
    }
    fields.insert("output_field".into(), json!(field));
    let origin = bring::Origin { kind: "tripo", url: Some(url.split('?').next().unwrap_or(&url).to_string()), service: Some(("tripo", Value::Object(fields))), ..bring::Origin::default() };
    let short: String = id.chars().take(8).collect();
    let mut value = bring::place(game, &bytes, &origin, format!("tripo-{short}"), &placing)?;
    value["source"]["taskId"] = json!(id);
    Ok(value)
}

// ---------------------------------------------------------------------------------- commands

/// Runs one command; `connect` gives the API (only called once a request is really sent) and
/// `game` the game in this folder (only for import).
fn execute(command: TripoCommand, out: Out, connect: &dyn Fn() -> ZResult<Api>, game: &dyn Fn() -> ZResult<Game>) -> ZResult<Reply> {
    match command {
        TripoCommand::Balance => {
            let value = balance(&connect()?)?;
            let text = format!("Tripo: {} credits available, {} frozen in running tasks.", value["balance"], value["frozen"]);
            Ok(Reply { value, text })
        }
        TripoCommand::TextToModel(a) => run_job(text_to_model(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::ImageToModel(a) => run_job(image_to_model(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::MultiviewToModel(a) => run_job(multiview_to_model(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::Texture(a) => run_job(texture(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::Convert(a) => run_job(convert(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::Retopo(a) => run_job(retopo(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::Uv(a) => run_job(uv(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::Segment(a) => run_job(segment(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::Complete(a) => run_job(complete(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::SmartSegment(a) => run_job(smart_segment(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::RigCheck(a) => run_job(rig_check(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::Rig(a) => run_job(rig(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::Retarget(a) => run_job(retarget(&a)?, &a.spend, &a.wait, out, connect),
        TripoCommand::Task { what: TaskCommand::Get { id } } => {
            let id = check_task_id(&id)?;
            let value = summary(&get_task(&connect()?, &id)?);
            let text = crate::zetta::pretty(&value);
            Ok(Reply { value, text })
        }
        TripoCommand::Task { what: TaskCommand::Wait { id, timeout, out: folder } } => {
            let id = check_task_id(&id)?;
            let timeout = match &timeout {
                Some(t) => jobs::parse_duration(t)?,
                None => Duration::from_secs(24 * 3600),
            };
            let api = connect()?;
            let task = wait_noting(&api, &id, timeout, out)?;
            let mut value = summary(&task);
            if let Some(folder) = &folder {
                value["files"] = json!(download_files(&task, folder, false, None)?);
            }
            let text = done_text(&id, &value);
            Ok(Reply { value, text })
        }
        TripoCommand::Download(a) => {
            let id = check_task_id(&a.id)?;
            let task = get_task(&connect()?, &id)?;
            if ended_badly(&task) {
                return Err(failed(&task));
            }
            if status_of(&task) != "success" {
                let mut e = ZettaError::new("TASK_NOT_READY", format!("Tripo task {id} isn't finished yet ({}).", status_of(&task))).hint(format!("Wait for it: `z3d tripo task wait {id} --timeout 90s`."));
                e.status = 409;
                return Err(e);
            }
            let files = download_files(&task, &a.out, a.all, a.format.as_deref())?;
            let paths: Vec<String> = files.iter().filter_map(|f| f["path"].as_str().map(str::to_string)).collect();
            Ok(Reply { value: json!({ "service": "tripo", "taskId": id, "files": files }), text: format!("Downloaded:\n  {}", paths.join("\n  ")) })
        }
        TripoCommand::Import(a) => {
            let game = game()?;
            let value = import(&connect()?, &game, &a, out)?;
            let text = format!("Brought Tripo task {} into {}.\nUse it: {}", a.id, value["path"].as_str().unwrap_or(""), value["use"].as_str().unwrap_or(""));
            Ok(Reply { value, text })
        }
    }
}

/// `z3d tripo …`.
pub fn run(args: TripoArgs) -> u8 {
    let out = Out::new(args.json);
    let connect = || -> ZResult<Api> { Ok(Api::new(&super::require_key(Provider::Tripo)?)) };
    let result = execute(args.command, out, &connect, &bring::find_game).map(|reply| {
        out.result(&reply.value, || reply.text);
        exit::OK
    });
    crate::zetta::finish(out, result)
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::zetta::testserver::{Route, TestServer};

    const ID: &str = "123e4567-e89b-42d3-a456-426614174000";

    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: TripoArgs,
    }

    fn parse(line: &str) -> TripoCommand {
        let words = std::iter::once("tripo").chain(line.split_whitespace());
        Cli::try_parse_from(words).unwrap_or_else(|e| panic!("{line}: {e}")).args.command
    }

    fn out() -> Out {
        Out { json: true }
    }

    fn no_game() -> ZResult<Game> {
        Err(ZettaError::new("NOT_A_GAME", "no game in tests"))
    }

    /// Runs a command against a test server.
    fn exec(line: &str, server: &TestServer) -> ZResult<Reply> {
        let base = format!("{}/v3", server.base);
        execute(parse(line), out(), &|| Ok(Api::with_base("tsk_test-key", &base)), &no_game)
    }

    /// Runs a command that mustn't reach the API (a dry run, a refused spend).
    fn offline(line: &str) -> ZResult<Reply> {
        execute(parse(line), out(), &|| panic!("connected for {line}"), &no_game)
    }

    fn created() -> Value {
        json!({ "code": 0, "data": { "task_id": ID } })
    }

    fn dry_body(line: &str) -> (Value, u64) {
        let reply = offline(&format!("{line} --dry-run")).unwrap();
        assert_eq!(reply.value["dryRun"], true, "{line}");
        (reply.value["request"]["body"].clone(), reply.value["credits"].as_u64().unwrap())
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("z3d-tripo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn text_to_model_sends_the_documented_body_with_the_key() {
        let server = TestServer::start(vec![Route::json("POST", "/v3/generation/text-to-model", created())]);
        let reply = exec("text-to-model -p chest --model v3.1-20260211 --faces 8000 --texture-quality detailed --geometry-quality detailed --auto-size --seed 7 --yes", &server).unwrap();
        assert_eq!(reply.value["taskId"], ID);
        assert_eq!(reply.value["estimatedCredits"], 20 + 10 + 20);
        assert_eq!(reply.value["next"], format!("z3d tripo task wait {ID} --timeout 90s"));
        let sent = server.last("POST", "/v3/generation/text-to-model").unwrap();
        assert_eq!(sent.header("authorization"), Some("Bearer tsk_test-key"));
        assert_eq!(sent.json(), json!({ "prompt": "chest", "model": "v3.1-20260211", "face_limit": 8000, "texture_quality": "detailed", "geometry_quality": "detailed", "auto_size": true, "model_seed": 7 }));
    }

    #[test]
    fn generation_rules_and_prices_follow_the_docs() {
        // H series: base, then the add-ons stacked.
        assert_eq!(dry_body("text-to-model -p x").1, 20);
        assert_eq!(dry_body("text-to-model -p x --no-texture").1, 10);
        let (body, credits) = dry_body("text-to-model -p x --no-texture --parts");
        assert_eq!((body["texture"].clone(), body["pbr"].clone(), body["generate_parts"].clone(), credits), (json!(false), json!(false), json!(true), 30));
        assert_eq!(dry_body("text-to-model -p x --model v3.1-20260211 --quad --smart-low-poly --faces 4000 --texture-quality extreme").1, 20 + 5 + 10 + 20);
        assert_eq!(dry_body("image-to-model -i https://e.x/a.png").1, 30);
        // P series: its own table; P2 quads and P texture add-ons are marked as assumed.
        let (body, credits) = dry_body("text-to-model -p x --model P1-20260311 --faces 3000");
        assert_eq!((body["model"].clone(), body["face_limit"].clone(), credits), (json!("P1-20260311"), json!(3000), 40));
        assert_eq!(dry_body("image-to-model -i https://e.x/a.png --model P1-20260311 --no-texture").1, 40);
        let reply = offline("text-to-model -p x --model P2-20260801 --quad --dry-run").unwrap();
        assert_eq!((reply.value["credits"].as_u64(), reply.value["exact"].as_bool()), (Some(115), Some(false)));
        assert!(reply.value["lines"][1]["assumed"] == true && !reply.value["notes"].as_array().unwrap().is_empty());
        // Refused before anything is priced or sent.
        for bad in ["text-to-model -p x --model P1-20260311 --quad", "text-to-model -p x --model P2-20260801 --smart-low-poly", "text-to-model -p x --parts", "text-to-model -p x --model P1-20260311 --faces 30000", "text-to-model -p x --model v3.1-20260211 --faces 1600000", "text-to-model -p x --no-texture --texture-quality detailed"] {
            let e = offline(&format!("{bad} --dry-run")).err().unwrap_or_else(|| panic!("{bad} was accepted"));
            assert_eq!(e.exit_code(), exit::USAGE, "{bad}: {}", e.message);
        }
    }

    #[test]
    fn every_task_type_builds_its_documented_body_and_price() {
        let (body, credits) = dry_body(&format!("texture {ID} -p leather --texture-quality extreme --no-pbr --part tripo_part_0 --no-bake --delight"));
        assert_eq!((body, credits), (json!({ "input": ID, "texture_prompt": { "text": "leather" }, "pbr": false, "texture_quality": "extreme", "part_names": ["tripo_part_0"], "bake": false, "delight": true }), 30));
        let (body, credits) = dry_body(&format!("texture {ID} --view front=https://e.x/f.png --view left=file_abc"));
        assert_eq!((body["texture_prompt"].clone(), credits), (json!({ "images": [{ "front": "https://e.x/f.png" }, { "left": "file_abc" }] }), 10));
        let (body, credits) = dry_body(&format!("convert {ID} --format fbx --fbx-preset mixamo --texture-packaging zip"));
        assert_eq!((body, credits), (json!({ "input": ID, "format": "FBX", "fbx_preset": "mixamo", "texture_packaging": "zip" }), 5));
        let (body, credits) = dry_body(&format!("convert {ID} --format GLTF --texture-size 2048 --pivot-to-center-bottom"));
        assert_eq!((body["texture_size"].clone(), body["pivot_to_center_bottom"].clone(), credits), (json!(2048), json!(true), 10));
        let (body, credits) = dry_body(&format!("retopo {ID} --model v3.0 --faces 5000 --quad --smart-uv"));
        assert_eq!((body, credits), (json!({ "input": ID, "model": "v3.0", "face_limit": 5000, "quad": true, "smart_uv": true }), 40));
        assert_eq!(dry_body(&format!("retopo {ID} --faces 5000")).1, 30);
        assert_eq!(dry_body(&format!("retopo {ID} --model v1.0 --faces 3000")).1, 10);
        assert_eq!(dry_body(&format!("uv {ID} --no-bake")), (json!({ "input": ID, "bake": false }), 20));
        let (body, credits) = dry_body(&format!("segment {ID} --model v2.0-20260430 --granularity detailed --no-split-by-connectivity"));
        assert_eq!((body, credits), (json!({ "input": ID, "model": "v2.0-20260430", "segmentation_granularity": "detailed", "split_by_connectivity": false }), 40));
        assert_eq!(dry_body(&format!("complete {ID} --mode quick_cap --part tripo_part_1")), (json!({ "input": ID, "completion_mode": "quick_cap", "part_names": ["tripo_part_1"] }), 30));
        assert_eq!(dry_body(&format!("complete {ID}")).1, 50);
        let (body, credits) = dry_body("smart-segment https://e.x/hero.glb --seg-type model --granularity fine");
        assert_eq!((body["seg_type"].clone(), body["transform"].as_array().map(Vec::len), credits), (json!("model"), Some(16), 55));
        assert_eq!(dry_body("smart-segment file_abc --seg-type image --hint armour").1, 85);
        assert_eq!(dry_body(&format!("rig {ID} --model v3.0-20260909 --rig-type biped --spec unity --out-format fbx")), (json!({ "input": ID, "model": "v3.0-20260909", "rig_type": "biped", "spec": "unity", "out_format": "fbx" }), 25));
        assert_eq!(dry_body(&format!("retarget {ID} --animation preset:walk")), (json!({ "input": ID, "animation": "preset:walk" }), 10));
        assert_eq!(dry_body(&format!("retarget {ID} --animation preset:idle --animation preset:walk --animation preset:run --in-place")), (json!({ "input": ID, "animations": ["preset:idle", "preset:walk", "preset:run"], "animate_in_place": true }), 30));
        let (body, credits) = dry_body(&format!("multiview-to-model --from-task {ID} --model P2-20260801"));
        assert_eq!((body["inputs"].clone(), credits), (json!([{ "task_id": ID }]), 110));
        assert_eq!(dry_body(&format!("rig-check {ID}")), (json!({ "input": ID }), 0));
        // The docs' limits are checked before anything is priced.
        for bad in [format!("retopo {ID} --smart-uv"), format!("convert {ID} --format OBJ --quad"), format!("convert {ID} --format STL --vertex-colors"), format!("segment {ID} --granularity detailed"), "multiview-to-model --view front=https://e.x/f.png".to_string(), format!("rig {ID} --spec vrm"), format!("retarget {ID} --animation walk")] {
            assert_eq!(offline(&format!("{bad} --dry-run")).err().map(|e| e.exit_code()), Some(exit::USAGE), "{bad}");
        }
    }

    #[test]
    fn a_dry_run_sends_nothing_and_spending_needs_a_yes() {
        let server = TestServer::start(vec![]);
        let reply = exec("text-to-model -p chest --dry-run", &server).unwrap();
        assert_eq!((reply.value["dryRun"].as_bool(), reply.value["credits"].as_u64(), reply.value["request"]["endpoint"].as_str()), (Some(true), Some(20), Some("POST /generation/text-to-model")));
        // Without a terminal, no flag means no spending; a limit under the price is refused.
        let e = exec("text-to-model -p chest", &server).err().unwrap();
        assert_eq!((e.code.as_str(), e.exit_code()), ("SPEND_NOT_CONFIRMED", exit::CREDITS));
        let e = exec("text-to-model -p chest --max-credits 19", &server).err().unwrap();
        assert_eq!((e.code.as_str(), e.exit_code(), e.details["credits"].as_u64()), ("SPEND_LIMIT", exit::CREDITS, Some(20)));
        assert!(server.requests().is_empty(), "nothing reached Tripo: {:?}", server.requests());
        // A free rig check needs no confirmation.
        let server = TestServer::start(vec![Route::json("POST", "/v3/animations/rig-check", created())]);
        assert_eq!(exec(&format!("rig-check {ID}"), &server).unwrap().value["taskId"], ID);
    }

    #[test]
    fn a_local_picture_is_uploaded_first_then_its_token_sent() {
        let dir = temp("upload");
        let picture = dir.join("chest.png");
        std::fs::write(&picture, b"\x89PNG fake picture").unwrap();
        let server = TestServer::start(vec![Route::json("POST", "/v3/files", json!({ "code": 0, "data": { "file_token": "file_abc123" } })), Route::json("POST", "/v3/generation/image-to-model", created())]);
        // The dry run shows a placeholder and uploads nothing.
        let dry = exec(&format!("image-to-model -i {} --dry-run", picture.display()), &server).unwrap();
        assert!(dry.value["request"]["body"]["input"].as_str().unwrap().starts_with("<upload "));
        assert!(server.requests().is_empty());
        exec(&format!("image-to-model -i {} --autofix --texture-alignment geometry --max-credits 30", picture.display()), &server).unwrap();
        let upload = server.last("POST", "/v3/files").unwrap();
        assert_eq!(upload.header("authorization"), Some("Bearer tsk_test-key"));
        assert!(upload.header("content-type").unwrap().starts_with("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&upload.body).to_string();
        assert!(text.contains("name=\"file\"; filename=\"chest.png\"") && text.contains("Content-Type: image/png") && text.contains("fake picture"), "{text}");
        let sent = server.last("POST", "/v3/generation/image-to-model").unwrap().json();
        assert_eq!(sent, json!({ "input": "file_abc123", "model": "v3.5-20261108", "enable_image_autofix": true, "texture_alignment": "geometry" }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn h35_is_the_default_and_makes_triangles_only() {
        let (body, _) = dry_body("text-to-model -p chest --faces 40000 --delight");
        assert_eq!((body["model"].clone(), body["face_limit"].clone(), body["delight"].clone()), (json!("v3.5-20261108"), json!(40000), json!(true)));
        // Detailed geometry reaches 5,000,000; H3.5 starts at 20,000.
        dry_body("text-to-model -p chest --faces 4000000 --geometry-quality detailed");
        for refused in ["--quad", "--smart-low-poly", "--faces 8000", "--faces 3000000"] {
            let code = offline(&format!("text-to-model -p chest {refused} --dry-run")).err().map(|e| e.code);
            assert_eq!(code.as_deref(), Some("INVALID_INPUT"), "{refused}");
        }
        // H3.1 still takes quads and smart low-poly.
        dry_body("text-to-model -p chest --model v3.1-20260211 --smart-low-poly --faces 3000");
    }

    #[test]
    fn other_formats_use_the_presigned_upload_without_the_key() {
        let dir = temp("presign");
        let picture = dir.join("front.webp");
        std::fs::write(&picture, b"RIFF0000WEBPfake").unwrap();
        let storage = TestServer::start(vec![Route::bytes("PUT", "/bucket/input.webp", "")]);
        let server = TestServer::start(vec![
            Route::json("POST", "/v3/files/presign", json!({ "code": 0, "data": { "presigned_url": format!("{}/bucket/input.webp?X-Amz-Signature=s", storage.base), "file_token": "file_presigned", "expires_in": 1800 } })),
            Route::json("POST", "/v3/generation/multiview-to-model", created()),
        ]);
        exec(&format!("multiview-to-model --view front={} --view back=https://e.x/b.png --yes", picture.display()), &server).unwrap();
        assert_eq!(server.last("POST", "/v3/files/presign").unwrap().json(), json!({ "format": "webp" }));
        let put = storage.last("PUT", "/bucket/input.webp").unwrap();
        assert_eq!((put.header("authorization"), put.body.as_slice()), (None, b"RIFF0000WEBPfake".as_slice()));
        assert_eq!(server.last("POST", "/v3/generation/multiview-to-model").unwrap().json()["inputs"], json!([{ "front": "file_presigned" }, { "back": "https://e.x/b.png" }]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn waiting_times_out_with_10_and_a_failed_task_is_9() {
        let running = json!({ "code": 0, "data": { "task_id": ID, "type": "text_to_model", "status": "running", "progress": 40 } });
        let server = TestServer::start(vec![Route::json("GET", &format!("/v3/tasks/{ID}"), running)]);
        let e = exec(&format!("task wait {ID} --timeout 0s"), &server).err().unwrap();
        assert_eq!((e.code.as_str(), e.exit_code()), ("WAIT_TIMEOUT", exit::WAIT_TIMEOUT));
        assert!(e.hint.unwrap().contains(&format!("z3d tripo task wait {ID}")));
        let failed = json!({ "code": 0, "data": { "task_id": ID, "type": "image_to_model", "status": "failed", "progress": 0, "error_code": 1, "error_message": "bad picture" } });
        let server = TestServer::start(vec![Route::json("GET", &format!("/v3/tasks/{ID}"), failed)]);
        let e = exec(&format!("task wait {ID} --timeout 30s"), &server).err().unwrap();
        assert_eq!((e.code.as_str(), e.exit_code()), ("JOB_FAILED", exit::JOB_FAILED));
        assert!(e.message.contains("bad picture"));
        // A paid command with --wait stops the same way.
        let server = TestServer::start(vec![Route::json("POST", "/v3/models/convert", created()), Route::json("GET", &format!("/v3/tasks/{ID}"), json!({ "code": 0, "data": { "task_id": ID, "status": "cancelled" } }))]);
        assert_eq!(exec(&format!("convert {ID} --format OBJ --yes --wait"), &server).err().map(|e| e.exit_code()), Some(exit::JOB_FAILED));
    }

    fn finished(server_base: &str, model: &str) -> Value {
        json!({ "code": 0, "data": { "task_id": ID, "type": "text_to_model", "status": "success", "progress": 100, "credits_consumed": 20.0,
            "output": { "model_url": format!("{server_base}/cdn/{model}?sig=1"), "rendered_image_url": format!("{server_base}/cdn/preview.png") },
            "created_at": "2026-11-28T12:00:00Z", "completed_at": "2026-11-28T12:01:30Z" } })
    }

    #[test]
    fn download_writes_the_files_without_the_key() {
        let cdn = TestServer::start(vec![Route::bytes("GET", "/cdn/model.glb", "glTF-model-bytes"), Route::bytes("GET", "/cdn/preview.png", "png-bytes")]);
        let server = TestServer::start(vec![Route::json("GET", &format!("/v3/tasks/{ID}"), finished(&cdn.base, "model.glb"))]);
        let dir = temp("download");
        let reply = exec(&format!("download {ID} --out {}", dir.display()), &server).unwrap();
        let path = PathBuf::from(reply.value["files"][0]["path"].as_str().unwrap());
        assert_eq!((path.file_name().unwrap().to_str(), std::fs::read(&path).unwrap()), (Some("tripo-123e4567-model.glb"), b"glTF-model-bytes".to_vec()));
        assert_eq!(reply.value["files"].as_array().unwrap().len(), 1);
        let all = exec(&format!("download {ID} --out {} --all", dir.display()), &server).unwrap();
        assert_eq!(all.value["files"].as_array().unwrap().len(), 2);
        assert!(cdn.requests().iter().all(|r| r.header("authorization").is_none()), "the key stays with Tripo's API");
        let e = exec(&format!("download {ID} --out {} --format fbx", dir.display()), &server).err().unwrap();
        assert!(e.hint.unwrap().contains(&format!("z3d tripo convert {ID} --format FBX")));
        // --wait --out on a paid command downloads too.
        let server = TestServer::start(vec![Route::json("POST", "/v3/animations/rig", created()), Route::json("GET", &format!("/v3/tasks/{ID}"), finished(&cdn.base, "model.glb"))]);
        let reply = exec(&format!("rig {ID} --yes --out {}", dir.join("rigged").display()), &server).unwrap();
        assert_eq!((reply.value["creditsConsumed"].as_f64(), reply.value["files"].as_array().map(Vec::len)), (Some(20.0), Some(1)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A GLB whose bytes are all ASCII (the test server answers text): only a JSON chunk, one
    /// mesh 2 m tall.
    fn ascii_glb() -> String {
        let mut json = json!({
            "asset": { "version": "2.0" }, "scene": 0, "scenes": [{ "nodes": [0] }], "nodes": [{ "mesh": 0 }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
            "accessors": [{ "componentType": 5126, "count": 3, "type": "VEC3", "min": [-0.5, 0.0, -0.5], "max": [0.5, 2.0, 0.5] }],
        })
        .to_string();
        while json.len() < 512 {
            json.push(' ');
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"glTF");
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&(20 + json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"JSON");
        bytes.extend_from_slice(json.as_bytes());
        String::from_utf8(bytes).expect("ASCII")
    }

    #[test]
    fn import_brings_the_model_into_the_game_with_its_note() {
        let cdn = TestServer::start(vec![Route::bytes("GET", "/cdn/model.glb", &ascii_glb()), Route::bytes("GET", "/cdn/model.fbx", "Kaydara FBX Binary  ")]);
        let server = TestServer::start(vec![Route::json("GET", &format!("/v3/tasks/{ID}"), finished(&cdn.base, "model.glb"))]);
        let dir = temp("import");
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let game = Game { dir: dir.clone(), threejs: false };
        let api = Api::with_base("tsk_test-key", &format!("{}/v3", server.base));
        let args = ImportArgs { id: ID.into(), name: Some("Chest".into()), size: Some(1.0), height: true, facing: None, force: false };
        let value = import(&api, &game, &args, out()).unwrap();
        assert_eq!((value["path"].as_str(), value["source"]["kind"].as_str(), value["source"]["taskId"].as_str()), (Some("assets/models/generated/chest.glb"), Some("tripo"), Some(ID)));
        assert!(dir.join("assets/models/generated/chest.glb").is_file());
        let note: toml::Table = std::fs::read_to_string(dir.join("assets/models/generated/chest.gen.toml")).unwrap().parse().unwrap();
        assert_eq!((note["tripo"]["task_id"].as_str(), note["tripo"]["task_type"].as_str()), (Some(ID), Some("text_to_model")));
        assert!(note["import"]["made_with"].as_str().unwrap().starts_with("z3d tripo import"));
        assert_eq!(note["import"]["scale"].as_float(), Some(0.5));
        assert!(!dir.join(".z3d/tripo-import").exists(), "the download is cleaned up");
        // A model that isn't a GLB says what to do instead.
        let server = TestServer::start(vec![Route::json("GET", &format!("/v3/tasks/{ID}"), finished(&cdn.base, "model.fbx"))]);
        let api = Api::with_base("k", &format!("{}/v3", server.base));
        let e = import(&api, &game, &ImportArgs { name: Some("other".into()), ..args.clone() }, out()).err().unwrap();
        assert_eq!((e.code.as_str(), e.exit_code()), ("INVALID_INPUT", exit::USAGE));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tripo_errors_map_to_z3ds_exit_codes_and_hints() {
        let server = TestServer::start(vec![Route::json("GET", "/v3/account/balance", json!({ "code": 1002, "message": "Authentication failed" })).status(401)]);
        let e = exec("balance", &server).err().unwrap();
        assert_eq!((e.code.as_str(), e.exit_code()), ("INVALID_API_KEY", exit::AUTH));
        assert!(e.hint.unwrap().contains("z3d connect tripo"));
        let server = TestServer::start(vec![
            Route::json("POST", "/v3/generation/text-to-model", json!({ "code": 2010, "status": "error", "message": "You don't have enough credit to create this task", "suggestion": "Please purchase more credit", "request_id": "req_1" })).status(403),
            Route::json("GET", "/v3/account/balance", json!({ "code": 0, "data": { "balance": 5.0, "frozen": 0.0 } })),
        ]);
        let e = exec("text-to-model -p x --yes", &server).err().unwrap();
        assert_eq!((e.code.as_str(), e.exit_code(), e.details["balance"]["balance"].as_f64(), e.details["requestId"].as_str()), ("INSUFFICIENT_CREDITS", exit::CREDITS, Some(5.0), Some("req_1")));
        let server = TestServer::start(vec![Route::json("POST", "/v3/mesh/uv", json!({ "code": 2000, "message": "You have exceeded the limit of generation" })).status(429)]);
        let e = exec(&format!("uv {ID} --yes"), &server).err().unwrap();
        assert_eq!((e.code.as_str(), e.exit_code()), ("RATE_LIMITED", exit::RATE_LIMITED));
        assert_eq!(server.requests().len(), 1, "a task creation is never retried");
        let e = error_from(404, r#"{"code":2001,"message":"The task is not found"}"#, None);
        assert_eq!(e.exit_code(), exit::NOT_FOUND);
        assert_eq!(error_from(400, r#"{"code":2008,"message":"rejected"}"#, None).exit_code(), exit::USAGE);
        // The balance answer, as `z3d connect tripo` shows it.
        let server = TestServer::start(vec![Route::json("GET", "/v3/account/balance", json!({ "code": 0, "data": { "balance": 10000.0, "frozen": 200.0 } }))]);
        let b = balance(&Api::with_base("k", &format!("{}/v3", server.base))).unwrap();
        assert_eq!((b["balance"].as_f64(), b["frozen"].as_f64(), b["usd"].as_f64()), (Some(10000.0), Some(200.0), Some(100.0)));
    }
}
