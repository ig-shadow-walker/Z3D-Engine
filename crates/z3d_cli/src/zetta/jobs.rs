//! Library items and jobs: waiting for one to finish (without blocking an agent's shell for
//! minutes) and downloading its result files.
//!
//! Jobs take 30 seconds to several minutes. `wait` polls every 2.5 s up to a timeout and then
//! stops with WAIT_TIMEOUT (exit code 10) while the job keeps running: run the wait again.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::client::{Client, Req};
use super::{ZResult, ZettaError};

pub const TERMINAL: [&str; 3] = ["success", "failed", "cancelled"];
const FORMAT_ORDER: [&str; 11] = ["glb", "fbx", "gltf", "obj", "zip", "usdz", "stl", "3mf", "ply", "spz", "splat"];

/// An item's record (`GET /3d/generations/:id`): `{generation, queuePosition}`.
pub fn get(client: &Client, id: u64) -> ZResult<Value> {
    client.get(&format!("/3d/generations/{id}"))
}

pub fn is_terminal(generation: &Value) -> bool {
    generation["status"].as_str().is_some_and(|s| TERMINAL.contains(&s))
}

/// A readable timeout: `90s`, `10m`, `1h` or a number of seconds.
pub fn parse_duration(text: &str) -> ZResult<Duration> {
    let t = text.trim();
    let (number, unit) = t.split_at(t.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(t.len()));
    let n: f64 = number.parse().map_err(|_| ZettaError::usage(format!("{text} isn't a duration (like 90s, 10m or 1h).")))?;
    let secs = match unit {
        "" | "s" => n,
        "m" => n * 60.0,
        "h" => n * 3600.0,
        "ms" => n / 1000.0,
        _ => return Err(ZettaError::usage(format!("{text} isn't a duration (like 90s, 10m or 1h)."))),
    };
    Ok(Duration::from_secs_f64(secs.max(0.0)))
}

/// Waits until an item finishes or `timeout` runs out (WAIT_TIMEOUT, the job keeps running).
/// A failed job is an error (JOB_FAILED: its credits were refunded).
pub fn wait(client: &Client, id: u64, timeout: Duration, mut on_status: impl FnMut(&Value)) -> ZResult<Value> {
    let deadline = Instant::now() + timeout;
    let interval = Duration::from_millis(2500);
    loop {
        let detail = get(client, id)?;
        let generation = &detail["generation"];
        on_status(&detail);
        if is_terminal(generation) {
            if generation["status"] != "success" {
                return Err(failed(generation));
            }
            return Ok(detail);
        }
        if Instant::now() + interval > deadline {
            return Err(ZettaError::new("WAIT_TIMEOUT", format!("Stopped waiting for #{id}; it's still running ({}).", generation["status"].as_str().unwrap_or("?")))
                .details(json!({ "id": id, "status": generation["status"], "queuePosition": detail["queuePosition"] }))
                .hint(format!("Wait again: `z3d zetta asset wait {id}`.")));
        }
        std::thread::sleep(interval);
    }
}

/// The error for a failed or cancelled job.
pub fn failed(generation: &Value) -> ZettaError {
    let id = generation["id"].as_u64().unwrap_or(0);
    let message = match generation["errorMessage"].as_str() {
        Some(m) if !m.is_empty() => format!("#{id} failed: {m}. Its credits were refunded."),
        _ => format!("#{id} {}. Its credits were refunded.", if generation["status"] == "cancelled" { "was cancelled" } else { "failed" }),
    };
    ZettaError::new("JOB_FAILED", message).details(json!({ "id": id, "status": generation["status"] }))
}

/// A result file's extension, from its key.
pub fn file_format(file: &Value) -> String {
    let key = file["key"].as_str().unwrap_or("");
    let name = key.rsplit('/').next().unwrap_or("");
    match name.rfind('.') {
        Some(dot) => name[dot + 1..].to_ascii_lowercase(),
        None => file["type"].as_str().unwrap_or("").to_ascii_lowercase(),
    }
}

/// The result files to download: only `formats` when given; `primary` keeps the single best model
/// file (GLB, then FBX, glTF, the OBJ zip …).
pub fn select_files(generation: &Value, formats: &[String], primary: bool) -> Vec<Value> {
    let files: Vec<Value> = generation["result"]["files"].as_array().cloned().unwrap_or_default();
    let mut chosen: Vec<Value> = if formats.is_empty() {
        files
    } else {
        let wanted: Vec<String> = formats.iter().map(|f| f.trim_start_matches('.').to_ascii_lowercase()).collect();
        files.into_iter().filter(|f| wanted.contains(&file_format(f))).collect()
    };
    if primary {
        chosen.sort_by_key(|f| FORMAT_ORDER.iter().position(|x| *x == file_format(f)).unwrap_or(FORMAT_ORDER.len()));
        chosen.truncate(1);
    }
    chosen
}

/// A fresh pre-signed link for one result file (`GET /3d/generations/:id/download?key=…`).
pub fn download_link(client: &Client, id: u64, key: Option<&str>) -> ZResult<String> {
    let link = client.get_with(&format!("/3d/generations/{id}/download"), Req::query(&[("key", key.map(str::to_string))]))?;
    link["url"].as_str().map(str::to_string).ok_or_else(|| ZettaError::new("INVALID_RESPONSE", "The download link was missing."))
}

/// A safe file name for a downloaded result: `<id>-<title>-<name>`.
pub fn local_name(generation: &Value, file: &Value) -> String {
    let id = generation["id"].as_u64().unwrap_or(0);
    let key_name = file["key"].as_str().unwrap_or("model").rsplit('/').next().unwrap_or("model");
    let title = generation["title"].as_str().map(slug).filter(|s| !s.is_empty());
    match title {
        Some(t) => format!("{id}-{t}-{}", slug_keep_ext(key_name)),
        None => format!("{id}-{}", slug_keep_ext(key_name)),
    }
}

/// Lower-case letters, digits and dashes.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(48).collect()
}

fn slug_keep_ext(name: &str) -> String {
    match name.rfind('.') {
        Some(dot) => format!("{}.{}", slug(&name[..dot]), slug(&name[dot + 1..])),
        None => slug(name),
    }
}

/// Downloads an item's chosen result files into `folder`; returns `[{key, format, path, bytes}]`.
pub fn download(client: &Client, generation: &Value, folder: &Path, formats: &[String], primary: bool) -> ZResult<Vec<Value>> {
    let id = generation["id"].as_u64().ok_or_else(|| ZettaError::new("INVALID_RESPONSE", "The item had no id."))?;
    let files = select_files(generation, formats, primary);
    if files.is_empty() {
        let have: Vec<String> = generation["result"]["files"].as_array().map(|a| a.iter().map(file_format).collect()).unwrap_or_default();
        return Err(ZettaError::new("NOT_FOUND", format!("#{id} has no {} files (it has: {}).", if formats.is_empty() { "result".to_string() } else { formats.join(", ") }, if have.is_empty() { "none".into() } else { have.join(", ") })));
    }
    std::fs::create_dir_all(folder)?;
    let mut done = Vec::new();
    for file in &files {
        let key = file["key"].as_str().unwrap_or_default();
        let url = download_link(client, id, Some(key))?;
        let path: PathBuf = folder.join(local_name(generation, file));
        let bytes = client.download(&url, &path)?;
        done.push(json!({ "key": key, "format": file_format(file), "path": path.display().to_string(), "bytes": bytes }));
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_chosen_and_named() {
        let g = json!({ "id": 42, "title": "Treasure Chest!", "result": { "files": [
            { "key": "u/1/model.fbx", "type": "fbx" }, { "key": "u/1/model.glb", "type": "glb" }, { "key": "u/1/thumb.png", "type": "image" }
        ] } });
        assert_eq!(select_files(&g, &[], true)[0]["key"], "u/1/model.glb");
        assert_eq!(select_files(&g, &["FBX".into()], false).len(), 1);
        assert_eq!(local_name(&g, &select_files(&g, &[], true)[0]), "42-treasure-chest-model.glb");
        assert_eq!(parse_duration("90s").unwrap(), Duration::from_secs(90));
        assert_eq!(parse_duration("10m").unwrap(), Duration::from_secs(600));
        assert!(parse_duration("soon").is_err());
        assert!(failed(&json!({ "id": 7, "status": "failed", "errorMessage": "bad picture" })).message.contains("refunded"));
    }
}
