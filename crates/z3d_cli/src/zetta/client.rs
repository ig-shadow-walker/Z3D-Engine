//! Talking to the Zetta 3D API: the Bearer sign-in, z3d's client headers, retries (reads, writes
//! that carry an idempotency key, and 429s), timeouts, and the server's errors as `ZettaError`s.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::Digest as _;
use ureq::Agent;

use super::credentials::{self, Kind, Profile};
use super::{ZResult, ZettaError};

const BACKOFF_MS: [u64; 3] = [600, 1800, 4000];
/// The longest Retry-After waited out by itself; longer limits fail with the wait in details.
const MAX_RETRY_AFTER_MS: u64 = 60_000;

/// Options for one request.
#[derive(Clone, Debug)]
pub struct Req {
    pub query: Vec<(String, String)>,
    pub body: Option<Value>,
    /// Sent as `Idempotency-Key`: the server never charges twice for the same key.
    pub idempotency: Option<String>,
    /// Retry reads and keyed writes (default), or never.
    pub retry: bool,
    pub timeout: Duration,
    /// Send the sign-in (default true).
    pub auth: bool,
}

impl Default for Req {
    fn default() -> Self {
        Req { query: Vec::new(), body: None, idempotency: None, retry: true, timeout: Duration::from_secs(60), auth: true }
    }
}

impl Req {
    pub fn body(body: Value) -> Req {
        Req { body: Some(body), ..Req::default() }
    }

    pub fn query(pairs: &[(&str, Option<String>)]) -> Req {
        Req { query: pairs.iter().filter_map(|(k, v)| v.clone().filter(|v| !v.is_empty()).map(|v| ((*k).to_string(), v))).collect(), ..Req::default() }
    }

    pub fn once(mut self) -> Req {
        self.retry = false;
        self
    }

    pub fn timeout(mut self, secs: u64) -> Req {
        self.timeout = Duration::from_secs(secs);
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Req {
        self.idempotency = Some(key.into());
        self
    }
}

/// A connection to the Zetta 3D API.
pub struct Client {
    pub profile: Profile,
    token: Option<String>,
    agent: Agent,
}

fn agent() -> Agent {
    Agent::config_builder().http_status_as_error(false).timeout_connect(Some(Duration::from_secs(20))).user_agent(format!("Z3D/{}", env!("CARGO_PKG_VERSION"))).build().into()
}

/// A fresh idempotency key.
pub fn new_key() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let seed = format!("{nanos}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let hash = sha2::Sha256::digest(seed.as_bytes());
    let hex: String = hash.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("z3d-{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

impl Client {
    /// A client for a profile, signed in (or a clear error saying how to connect).
    pub fn connected(profile: Option<&str>) -> ZResult<Client> {
        let profile = Profile::pick(profile)?;
        let credential = credentials::get(&profile.name, false)?;
        let Some((c, _)) = credential else {
            return Err(ZettaError::new("NOT_CONNECTED", "Z3D isn't connected to a Zetta 3D account.").hint("Ask the person to run `z3d connect zetta` (it opens zetta3d.ai to sign in), or set ZETTA_API_KEY to one of their API keys."));
        };
        if c.kind == Kind::Session
            && let Some(expiry) = c.expires_at.as_deref().and_then(credentials::parse_rfc3339)
            && expiry <= std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
        {
            return Err(ZettaError::new("INVALID_SESSION", "The Zetta 3D sign-in has expired (they last 30 days).").hint("Run `z3d connect zetta` to sign in again."));
        }
        Ok(Client { profile, token: Some(c.token), agent: agent() })
    }

    /// A client that sends no sign-in (public calls, and checking a token before saving it).
    pub fn anonymous(profile: Profile) -> Client {
        Client { profile, token: None, agent: agent() }
    }

    /// The same server with a given token (used right after signing in).
    pub fn with_token(profile: Profile, token: &str) -> Client {
        Client { profile, token: Some(token.to_string()), agent: agent() }
    }

    pub fn is_api_key(&self) -> bool {
        self.token.as_deref().is_some_and(|t| credentials::kind_of(t) == Kind::ApiKey)
    }

    pub fn url(&self, path: &str, query: &[(String, String)]) -> String {
        let mut url = if path.starts_with("http://") || path.starts_with("https://") { path.to_string() } else { format!("{}{}{}", self.profile.api_url, if path.starts_with('/') { "" } else { "/" }, path) };
        if !query.is_empty() {
            let q: Vec<String> = query.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect();
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&q.join("&"));
        }
        url
    }

    pub fn get(&self, path: &str) -> ZResult<Value> {
        self.request("GET", path, Req::default())
    }

    pub fn get_with(&self, path: &str, req: Req) -> ZResult<Value> {
        self.request("GET", path, req)
    }

    pub fn post(&self, path: &str, req: Req) -> ZResult<Value> {
        self.request("POST", path, req)
    }

    pub fn patch(&self, path: &str, req: Req) -> ZResult<Value> {
        self.request("PATCH", path, req)
    }

    pub fn delete(&self, path: &str) -> ZResult<Value> {
        self.request("DELETE", path, Req::default())
    }

    /// Performs a request and returns its JSON body (Null when empty).
    pub fn request(&self, method: &str, path: &str, req: Req) -> ZResult<Value> {
        let url = self.url(path, &req.query);
        let upper = method.to_ascii_uppercase();
        let safe = matches!(upper.as_str(), "GET" | "HEAD" | "DELETE" | "PUT" | "PATCH");
        let replayable = req.retry && (safe || req.idempotency.is_some());
        let attempts = if req.retry { 3 } else { 1 };
        let same_origin = origin(&url) == origin(&self.profile.api_url);
        let body = req.body.as_ref().map(|b| b.to_string());
        let mut last = ZettaError::new("NETWORK_ERROR", "Request failed.");
        for attempt in 1..=attempts {
            let result = self.send_once(&upper, &url, body.as_deref(), &req, same_origin);
            match result {
                Ok((status, text, retry_after)) => {
                    if (200..300).contains(&status) {
                        return parse_body(status, &text);
                    }
                    last = error_from_response(status, &text, retry_after.as_deref());
                    let retryable = status == 429 || (status >= 500 && replayable);
                    let asked = retry_after.as_deref().and_then(retry_after_ms);
                    let too_long = asked.is_some_and(|ms| ms > MAX_RETRY_AFTER_MS);
                    if retryable && !too_long && attempt < attempts {
                        std::thread::sleep(Duration::from_millis(asked.unwrap_or(BACKOFF_MS[attempt - 1])));
                        continue;
                    }
                    return Err(last);
                }
                Err(e) => {
                    last = e;
                    if replayable && attempt < attempts {
                        std::thread::sleep(Duration::from_millis(BACKOFF_MS[attempt - 1]));
                        continue;
                    }
                    return Err(last);
                }
            }
        }
        Err(last)
    }

    fn send_once(&self, method: &str, url: &str, body: Option<&str>, req: &Req, same_origin: bool) -> ZResult<(u16, String, Option<String>)> {
        let version = env!("CARGO_PKG_VERSION");
        let mut headers: Vec<(&str, String)> = vec![
            ("Accept", "application/json".into()),
            ("X-Zetta-Client", super::CLIENT.into()),
            ("X-Zetta-Client-Version", version.into()),
            ("X-Zetta-Host-Version", version.into()),
        ];
        if let Some(key) = &req.idempotency {
            headers.push(("Idempotency-Key", key.clone()));
        }
        // The sign-in goes to the API's own origin only, never to a URL elsewhere.
        if req.auth
            && same_origin
            && let Some(token) = &self.token
        {
            headers.push(("Authorization", format!("Bearer {token}")));
        }
        let host = url.split('/').nth(2).unwrap_or(url).to_string();
        let timeout = Some(req.timeout);
        let response = match (method, body) {
            ("GET", _) => {
                let mut r = self.agent.get(url).config().timeout_global(timeout).build();
                for (k, v) in &headers {
                    r = r.header(*k, v);
                }
                r.call()
            }
            ("DELETE", _) => {
                let mut r = self.agent.delete(url).config().timeout_global(timeout).build();
                for (k, v) in &headers {
                    r = r.header(*k, v);
                }
                r.call()
            }
            (m, body) => {
                let mut r = match m {
                    "POST" => self.agent.post(url),
                    "PUT" => self.agent.put(url),
                    "PATCH" => self.agent.patch(url),
                    other => return Err(ZettaError::new("USAGE", format!("Unsupported method {other}."))),
                }
                .config()
                .timeout_global(timeout)
                .build();
                for (k, v) in &headers {
                    r = r.header(*k, v);
                }
                match body {
                    // A body-less POST must not declare JSON: the server answers 400 to an empty JSON body.
                    Some(text) => r.header("Content-Type", "application/json").send(text),
                    None => r.send_empty(),
                }
            }
        };
        let mut response = response.map_err(|e| network_error(&host, &e))?;
        let status = response.status().as_u16();
        let retry_after = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
        let text = response.body_mut().with_config().limit(64 * 1024 * 1024).read_to_string().unwrap_or_default();
        Ok((status, text, retry_after))
    }

    /// Sends raw bytes (uploads): to a pre-signed URL or the upload relay, with the ticket's
    /// headers and no sign-in.
    pub fn send_bytes(&self, method: &str, url: &str, headers: &[(String, String)], bytes: &[u8]) -> ZResult<(u16, String)> {
        let host = url.split('/').nth(2).unwrap_or(url).to_string();
        let builder = match method {
            "POST" => self.agent.post(url),
            "PATCH" => self.agent.patch(url),
            _ => self.agent.put(url),
        };
        let mut r = builder.config().timeout_global(Some(Duration::from_secs(600))).build();
        for (k, v) in headers {
            r = r.header(k.as_str(), v.as_str());
        }
        let mut response = if bytes.is_empty() && method == "POST" { r.send_empty() } else { r.send(bytes) }.map_err(|e| network_error(&host, &e))?;
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().unwrap_or_default();
        Ok((status, text))
    }

    /// A plain DELETE to an absolute URL, without the sign-in (aborting a relay upload).
    pub fn delete_url(&self, url: &str) {
        let _ = self.agent.delete(url).call();
    }

    /// Downloads a pre-signed link (sending no sign-in) into `dest`; returns its size.
    pub fn download(&self, url: &str, dest: &Path) -> ZResult<u64> {
        let host = url.split('/').nth(2).unwrap_or(url).to_string();
        let mut response = self.agent.get(url).config().timeout_global(Some(Duration::from_secs(900))).build().call().map_err(|e| network_error(&host, &e))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let text = response.body_mut().read_to_string().unwrap_or_default();
            return Err(ZettaError::new("DOWNLOAD_FAILED", format!("Downloading from {host} failed ({status}).")).details(json!({ "status": status, "body": text.chars().take(300).collect::<String>() })));
        }
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let partial = dest.with_extension(format!("{}.part", dest.extension().and_then(|e| e.to_str()).unwrap_or("bin")));
        let mut file = std::fs::File::create(&partial)?;
        let mut reader = response.into_body().into_reader();
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|e| ZettaError::new("DOWNLOAD_FAILED", format!("Downloading from {host} stopped: {e}")))?;
            if n == 0 {
                break;
            }
            std::io::Write::write_all(&mut file, &buf[..n])?;
            total += n as u64;
        }
        drop(file);
        std::fs::rename(&partial, dest)?;
        Ok(total)
    }
}

fn network_error(host: &str, e: &ureq::Error) -> ZettaError {
    let timed_out = matches!(e, ureq::Error::Timeout(_));
    ZettaError::new(
        if timed_out { "REQUEST_TIMEOUT" } else { "NETWORK_ERROR" },
        if timed_out { format!("The request to {host} timed out.") } else { format!("Couldn't reach {host}: {e}. Check the connection.") },
    )
}

fn origin(url: &str) -> String {
    let mut parts = url.splitn(4, '/');
    let scheme = parts.next().unwrap_or("");
    let _ = parts.next();
    let host = parts.next().unwrap_or("");
    format!("{scheme}//{host}").to_ascii_lowercase()
}

/// Percent-encoding for query keys and values.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn parse_body(status: u16, text: &str) -> ZResult<Value> {
    if status == 204 || text.trim().is_empty() {
        return Ok(Value::Null);
    }
    match serde_json::from_str(text) {
        Ok(v) => Ok(v),
        Err(_) if text.trim_start().starts_with(['{', '[']) => Err(ZettaError { code: "INVALID_RESPONSE".into(), message: "The server sent a response that couldn't be read.".into(), status, details: json!({}), hint: None }),
        Err(_) => Ok(Value::String(text.to_string())),
    }
}

fn retry_after_ms(header: &str) -> Option<u64> {
    header.trim().parse::<f64>().ok().map(|s| (s.max(0.0) * 1000.0) as u64)
}

fn code_for_status(status: u16) -> &'static str {
    match status {
        400 => "BAD_REQUEST",
        401 => "UNAUTHORIZED",
        402 => "INSUFFICIENT_CREDITS",
        403 => "FORBIDDEN",
        404 => "NOT_FOUND",
        409 => "CONFLICT",
        413 => "FILE_TOO_LARGE",
        422 => "VALIDATION_FAILED",
        429 => "RATE_LIMITED",
        s if s >= 500 => "SERVER_ERROR",
        _ => "ERROR",
    }
}

/// The server's error body as a `ZettaError`: its `code`, `message` (a string or the validation
/// pipe's list) and the other fields as details.
pub fn error_from_response(status: u16, text: &str, retry_after: Option<&str>) -> ZettaError {
    let mut details = serde_json::Map::new();
    let mut code: Option<String> = None;
    let mut message: Option<String> = None;
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(record)) => {
            for (k, v) in &record {
                if !matches!(k.as_str(), "message" | "code" | "statusCode" | "error") {
                    details.insert(k.clone(), v.clone());
                }
            }
            code = record.get("code").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
            message = match record.get("message") {
                Some(Value::String(s)) => Some(s.clone()),
                Some(Value::Array(items)) => {
                    let joined: Vec<String> = items.iter().filter_map(|i| i.as_str().map(str::to_string)).collect();
                    if code.is_none() && status == 400 {
                        code = Some("VALIDATION_FAILED".into());
                        details.insert("problems".into(), Value::Array(items.clone()));
                    }
                    Some(joined.join(" "))
                }
                _ => record.get("error").and_then(Value::as_str).map(str::to_string),
            };
        }
        _ if !text.trim().is_empty() => message = Some(text.trim().chars().take(500).collect()),
        _ => {}
    }
    if status == 429 {
        code.get_or_insert_with(|| "RATE_LIMITED".into());
        let wait = retry_after.and_then(|h| h.trim().parse::<f64>().ok()).map(|s| s.ceil() as u64);
        if let Some(w) = wait {
            details.insert("retryAfter".into(), json!(w));
        }
        message = Some(match wait {
            Some(w) if w > 0 => format!("Too many requests. Try again in {w} second{}.", if w == 1 { "" } else { "s" }),
            _ => "Too many requests. Slow down and try again shortly.".into(),
        });
    }
    let code = code.unwrap_or_else(|| code_for_status(status).to_string());
    let hint = match code.as_str() {
        "PLAN_REQUIRED" => Some(super::generate::PLAN_REQUIRED_HINT.to_string()),
        "FREE_IMAGES_USED" => Some("Free accounts have 10 pictures in all (generated, edited, composed and drawn for 3D alike). Choose a plan for unlimited pictures: `z3d zetta billing plans`, or `z3d zetta account redeem <code>` for a trial.".to_string()),
        "IMAGE_RESOLUTION_REQUIRES_PLAN" => Some("Free accounts make pictures at 1K: leave out --resolution (or use 1K), or see `z3d zetta billing plans`.".to_string()),
        "IMAGE_EDITING_REQUIRES_PLAN" => Some("AI texture maps need a paid plan: `z3d zetta billing plans`, or `z3d zetta account redeem <code>` for a trial.".to_string()),
        "INSUFFICIENT_CREDITS" => Some("Not enough credits: `z3d zetta account credits` shows the balance; `z3d zetta billing plans` lists plans and credit packs.".to_string()),
        "INVALID_SESSION" | "UNAUTHORIZED" => Some("Run `z3d connect zetta` to sign in again.".to_string()),
        "INVALID_API_KEY" => Some("The API key was refused (revoked or mistyped): make a new one on zetta3d.ai under Profile › API keys.".to_string()),
        "API_KEY_NOT_ALLOWED" => Some("This needs the browser sign-in: run `z3d connect zetta` (and unset ZETTA_API_KEY).".to_string()),
        _ => None,
    };
    ZettaError { code, message: message.unwrap_or_else(|| format!("The server answered {status}.")), status, details: Value::Object(details), hint }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_errors_are_read() {
        let e = error_from_response(400, r#"{"statusCode":400,"message":["faceCount must be a number","engine is wrong"],"error":"Bad Request"}"#, None);
        assert_eq!(e.code, "VALIDATION_FAILED");
        assert_eq!(e.exit_code(), super::super::exit::USAGE);
        assert!(e.message.contains("faceCount"));
        let e = error_from_response(403, r#"{"code":"PLAN_REQUIRED","message":"A plan is needed.","required":"basic"}"#, None);
        assert_eq!(e.code, "PLAN_REQUIRED");
        assert_eq!(e.details["required"], "basic");
        assert!(e.hint.is_some());
        let e = error_from_response(429, "", Some("12"));
        assert_eq!((e.code.as_str(), e.details["retryAfter"].as_u64()), ("RATE_LIMITED", Some(12)));
        assert_eq!(error_from_response(502, "<html>", None).exit_code(), super::super::exit::NETWORK);
    }

    #[test]
    fn urls_and_keys() {
        let c = Client::anonymous(Profile::pick(Some("local")).unwrap());
        assert_eq!(c.url("/3d/generations", &[("status".into(), "a b".into())]), "http://localhost:4000/api/3d/generations?status=a%20b");
        assert_eq!(origin("https://api.zetta3d.ai/api/x"), "https://api.zetta3d.ai");
        let (a, b) = (new_key(), new_key());
        assert!(a != b && a.starts_with("z3d-") && a.len() == 40, "{a}");
    }
}
