//! Connecting z3d to a Zetta 3D account, and the engine's connections.
//!
//! The browser way is the desktop plugins' hand-off: z3d listens once on 127.0.0.1, opens
//! `<site>/plugin-auth?port=…&state=…&client=z3d`, and the person clicks Connect there; the page
//! posts `{token, state}` back to the listener. Only the site's own origin is answered, and a
//! wrong state is refused. Without a browser on this machine (SSH, a container, CI) the person
//! uses an API key instead.

use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::Digest as _;

use super::client::Client;
use super::credentials::{self, Credential, Kind, Profile, Source};
use super::{Out, ZResult, ZettaError, exit};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// A browser sign-in lasts 30 days.
const SESSION_DAYS: u64 = 30;

/// `z3d connect zetta`.
pub fn connect(profile: Option<&str>, api_key: bool, print_url: bool, out: Out) -> ZResult<u8> {
    let profile = Profile::pick(profile)?;
    if std::env::var(credentials::API_KEY_VAR).is_ok_and(|v| !v.trim().is_empty()) {
        out.note("Note: ZETTA_API_KEY is set, so z3d uses it whatever is saved here. Unset it to use this sign-in.");
    }
    let token = if api_key { read_api_key()? } else { browser_login(&profile, print_url, out)? };
    // Check the token before keeping it, and learn whose it is.
    let client = Client::with_token(profile.clone(), &token);
    let me = client.get("/auth/me")?;
    let user = &me["user"];
    let email = user["email"].as_str().map(str::to_string);
    let plan = user["paymentPlan"].as_str().map(str::to_string);
    let kind = credentials::kind_of(&token);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let credential = Credential {
        token,
        kind,
        email: email.clone(),
        plan: plan.clone(),
        expires_at: (kind == Kind::Session).then(|| credentials::rfc3339(now + SESSION_DAYS * 86_400)),
        saved_at: credentials::now_rfc3339(),
    };
    let source = credentials::save(&profile.name, &credential)?;
    let value = json!({
        "connected": true,
        "service": "zetta",
        "profile": profile.name,
        "email": email,
        "plan": plan,
        "credential": if kind == Kind::Session { "session" } else { "api_key" },
        "expiresAt": credential.expires_at,
        "savedIn": source.label(),
    });
    out.result(&value, || {
        format!(
            "Connected to Zetta 3D as {}{}. Agents in Z3D games can now make models, pictures and textures with `z3d zetta …` (each paid step shows its price first).",
            email.as_deref().unwrap_or("your account"),
            plan.as_deref().map(|p| format!(" ({p} plan)")).unwrap_or_default()
        )
    });
    Ok(exit::OK)
}

/// `z3d disconnect zetta`.
pub fn disconnect(profile: Option<&str>, out: Out) -> ZResult<u8> {
    let profile = Profile::pick(profile)?;
    // Tell the server a browser session is over (an API key works until it's revoked).
    if let Ok(Some((c, Source::Keychain | Source::File))) = credentials::get(&profile.name, true)
        && c.kind == Kind::Session
    {
        let _ = Client::with_token(profile.clone(), &c.token).post("/auth/logout", super::client::Req::default().once());
    }
    let had = credentials::forget(&profile.name)?;
    let env_still = std::env::var(credentials::API_KEY_VAR).is_ok_and(|v| !v.trim().is_empty());
    let value = json!({ "connected": false, "service": "zetta", "profile": profile.name, "forgot": had, "apiKeyVariableStillSet": env_still });
    out.result(&value, || {
        let mut text = if had { "Disconnected from Zetta 3D: the saved sign-in is gone from this computer.".to_string() } else { "Z3D wasn't connected to Zetta 3D on this computer.".to_string() };
        if env_still {
            text.push_str(" ZETTA_API_KEY is still set, so z3d keeps using that key until it's unset.");
        }
        text
    });
    Ok(exit::OK)
}

/// The Zetta connection's state, for `z3d connections`, `z3d zetta status` and `z3d doctor`.
pub fn status_value(profile: Option<&str>, check: bool) -> ZResult<Value> {
    let profile = Profile::pick(profile)?;
    let Some((c, source)) = credentials::get(&profile.name, false)? else {
        return Ok(json!({ "service": "zetta", "name": "Zetta 3D", "connected": false, "profile": profile.name, "how": "z3d connect zetta" }));
    };
    let mut value = json!({
        "service": "zetta",
        "name": "Zetta 3D",
        "connected": true,
        "profile": profile.name,
        "email": c.email,
        "plan": c.plan,
        "credential": if c.kind == Kind::Session { "session".to_string() } else { format!("api_key {}", credentials::key_hint(&c.token)) },
        "from": source.label(),
        "expiresAt": c.expires_at,
        "api": profile.api_url,
    });
    if check {
        match Client::connected(Some(&profile.name)).and_then(|client| client.get("/auth/me")) {
            Ok(me) => {
                value["email"] = me["user"]["email"].clone();
                if let Some(plan) = me["user"]["paymentPlan"].as_str() {
                    value["plan"] = json!(plan);
                }
                value["working"] = json!(true);
            }
            Err(e) => {
                value["working"] = json!(false);
                value["problem"] = e.to_json()["error"].clone();
            }
        }
    }
    Ok(value)
}

/// `z3d connections`: what the engine is connected to. Zetta 3D, z3d's own service, comes first
/// and is the one recommended; Meshy and Tripo follow, for people who'd rather use their own key.
pub fn connections(profile: Option<&str>, check: bool, out: Out) -> ZResult<u8> {
    let mut zetta = status_value(profile, check)?;
    zetta["recommended"] = json!(true);
    let mut list = vec![zetta.clone()];
    let others: Vec<Value> = crate::providers::Provider::ALL.iter().map(|p| crate::providers::status_value(*p, check)).collect();
    list.extend(others.iter().cloned());
    let any_connected = list.iter().any(|c| c["connected"] == true);
    let value = json!({ "connections": list, "suggest": if zetta["connected"] == true { Value::Null } else { json!("z3d connect zetta") } });
    out.result(&value, || {
        let mut text = String::from("Connections (optional AI services for making 3D models, pictures and textures):\n");
        if zetta["connected"].as_bool() == Some(true) {
            text.push_str(&format!(
                "  Zetta 3D   connected as {} ({}, from {}){}\n",
                zetta["email"].as_str().unwrap_or("?"),
                zetta["credential"].as_str().unwrap_or(""),
                zetta["from"].as_str().unwrap_or(""),
                match zetta["working"].as_bool() {
                    Some(true) => " - working".to_string(),
                    Some(false) => format!(" - not working: {}", zetta["problem"]["message"].as_str().unwrap_or("")),
                    None => String::new(),
                }
            ));
        } else {
            text.push_str("  Zetta 3D   not connected - recommended: z3d's own service, sign in with `z3d connect zetta` (no API key needed)\n");
        }
        for c in &others {
            let name = c["name"].as_str().unwrap_or("");
            if c["connected"] == true {
                text.push_str(&format!(
                    "  {name:<10} connected with your key {} (from {}){}\n",
                    c["key"].as_str().unwrap_or(""),
                    c["from"].as_str().unwrap_or(""),
                    match c["working"].as_bool() {
                        Some(true) => " - working".to_string(),
                        Some(false) => format!(" - not working: {}", c["problem"]["message"].as_str().unwrap_or("")),
                        None => String::new(),
                    }
                ));
            } else {
                text.push_str(&format!("  {name:<10} not connected (optional, your own API key: `z3d connect {}`)\n", c["service"].as_str().unwrap_or("")));
            }
        }
        if !any_connected {
            text.push_str("Nothing needs these: games work without them.");
        }
        text.trim_end().to_string()
    });
    Ok(exit::OK)
}

fn read_api_key() -> ZResult<String> {
    let stdin = io::stdin();
    let key = if stdin.is_terminal() {
        eprint!("Paste a Zetta 3D API key (zk_live_…; it isn't shown): ");
        let _ = io::stderr().flush();
        read_hidden_line()?
    } else {
        let mut text = String::new();
        stdin.lock().read_to_string(&mut text)?;
        text
    };
    let key = key.trim().to_string();
    if credentials::kind_of(&key) != Kind::ApiKey || key.len() < 20 {
        return Err(ZettaError::new("INVALID_API_KEY", "That isn't a Zetta 3D API key (they start with zk_live_).").hint("Make one on zetta3d.ai under Profile › API keys, then pipe it in: `echo $KEY | z3d connect zetta --api-key`."));
    }
    Ok(key)
}

/// A line from the terminal with echo off (stty on Unix; Windows' console doesn't echo a
/// redirected read, so a plain read is the fallback there).
fn read_hidden_line() -> ZResult<String> {
    #[cfg(unix)]
    {
        let off = std::process::Command::new("stty").arg("-echo").stdin(std::process::Stdio::inherit()).status().is_ok_and(|s| s.success());
        let mut line = String::new();
        let read = io::stdin().lock().read_line(&mut line);
        if off {
            let _ = std::process::Command::new("stty").arg("echo").stdin(std::process::Stdio::inherit()).status();
            eprintln!();
        }
        read?;
        Ok(line)
    }
    #[cfg(not(unix))]
    {
        let mut line = String::new();
        io::stdin().lock().read_line(&mut line)?;
        Ok(line)
    }
}

/// True when a browser on this computer can't be what the person is looking at.
fn no_local_browser() -> bool {
    let remote = std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some();
    let headless_linux = cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none();
    remote || headless_linux || std::env::var_os("CI").is_some()
}

pub(crate) fn open_browser(url: &str) -> bool {
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(url).status();
    #[cfg(target_os = "windows")]
    let result = std::process::Command::new("cmd").args(["/C", "start", "", url]).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = std::process::Command::new("xdg-open").arg(url).status();
    result.is_ok_and(|s| s.success())
}

pub(crate) fn random_state() -> String {
    let mut seed = Vec::new();
    seed.extend_from_slice(&std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0).to_le_bytes());
    seed.extend_from_slice(&std::process::id().to_le_bytes());
    // Some bytes the OS has for us, where it has them.
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let mut buf = [0u8; 32];
        if f.read_exact(&mut buf).is_ok() {
            seed.extend_from_slice(&buf);
        }
    }
    let addr = &seed as *const _ as usize;
    seed.extend_from_slice(&addr.to_le_bytes());
    sha2::Sha256::digest(&seed).iter().take(24).map(|b| format!("{b:02x}")).collect()
}

/// The connect page's address for this listener.
pub fn connect_url(site: &str, port: u16, state: &str) -> String {
    format!("{site}/plugin-auth?port={port}&state={state}&client={}", super::CLIENT)
}

fn browser_login(profile: &Profile, print_url: bool, out: Out) -> ZResult<String> {
    if no_local_browser() && !print_url {
        return Err(ZettaError::new("NO_BROWSER", "This computer has no browser for the sign-in (SSH, a container or CI): the connect page hands the sign-in to this computer only.")
            .hint("Use an API key: make one on zetta3d.ai under Profile › API keys, then `echo $KEY | z3d connect zetta --api-key` (or set ZETTA_API_KEY)."));
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let state = random_state();
    let url = connect_url(&profile.site_url, port, &state);
    if print_url || !open_browser(&url) {
        out.note(&format!("Open this page on this computer to connect Z3D to your Zetta 3D account:\n  {url}"));
    } else {
        out.note(&format!("Opened zetta3d.ai in your browser: sign in if asked, then click Connect. (If nothing opened: {url})"));
    }
    out.note("Waiting for the browser...");
    wait_for_token(&listener, &state, &origin_of(&profile.site_url), LOGIN_TIMEOUT)
}

fn origin_of(url: &str) -> String {
    let mut parts = url.splitn(4, '/');
    let scheme = parts.next().unwrap_or("");
    let _ = parts.next();
    format!("{scheme}//{}", parts.next().unwrap_or(""))
}

/// Answers the connect page until it posts a token with the right state (or time runs out).
pub fn wait_for_token(listener: &TcpListener, state: &str, site_origin: &str, timeout: Duration) -> ZResult<String> {
    listener.set_nonblocking(true)?;
    let started = Instant::now();
    loop {
        if started.elapsed() > timeout {
            return Err(ZettaError::new("LOGIN_TIMEOUT", "Gave up waiting for the browser after 10 minutes.").hint("Run `z3d connect zetta` again."));
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                if let Some(token) = handle(stream, state, site_origin) {
                    return Ok(token);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.into()),
        }
    }
}

/// One request to the listener; the token when it's the page's valid callback.
fn handle(mut stream: TcpStream, state: &str, site_origin: &str) -> Option<String> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut first = String::new();
    reader.read_line(&mut first).ok()?;
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").split('?').next().unwrap_or("").to_string();
    let mut origin: Option<String> = None;
    let mut private_network = false;
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim().to_string();
            match name.trim().to_ascii_lowercase().as_str() {
                "origin" => origin = Some(value),
                "access-control-request-private-network" => private_network = true,
                "content-length" => length = value.parse().unwrap_or(0).min(64 * 1024),
                _ => {}
            }
        }
    }
    let allowed = origin.as_deref().is_none_or(|o| o == site_origin);
    let mut cors = String::new();
    if let Some(o) = origin.as_deref().filter(|o| *o == site_origin) {
        cors.push_str(&format!("Access-Control-Allow-Origin: {o}\r\nVary: Origin\r\n"));
    }
    // Chrome's private-network rule: a public page may reach 127.0.0.1 only if we say so.
    if private_network {
        cors.push_str("Access-Control-Allow-Private-Network: true\r\n");
    }
    let mut reply = |status: &str, body: &str, extra: &str| {
        let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n{cors}{extra}\r\n{body}", body.len());
        let _ = stream.flush();
    };
    if method == "OPTIONS" {
        reply(if allowed { "204 No Content" } else { "403 Forbidden" }, "", "Access-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\n");
        return None;
    }
    if method != "POST" || path != "/callback" || !allowed {
        reply("404 Not Found", "Not found", "");
        return None;
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            reply("400 Bad Request", "Bad request", "");
            return None;
        }
    };
    match (parsed["state"].as_str(), parsed["token"].as_str()) {
        (Some(s), Some(token)) if s == state && !token.is_empty() => {
            reply("200 OK", "Connected. You can close this tab and go back to Z3D.", "");
            Some(token.to_string())
        }
        _ => {
            reply("403 Forbidden", "State mismatch", "");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(port: u16, origin: &str, body: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "POST /callback HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: {origin}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut reply = String::new();
        let _ = s.read_to_string(&mut reply);
        reply
    }

    #[test]
    fn the_listener_takes_only_the_sites_token_with_its_state() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let site = "https://zetta3d.ai";
        let client = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            let refused = post(port, "https://evil.example", r#"{"token":"x","state":"s3cret"}"#);
            let wrong = post(port, site, r#"{"token":"x","state":"nope"}"#);
            let right = post(port, site, r#"{"token":"tok-123","state":"s3cret"}"#);
            (refused, wrong, right)
        });
        let token = wait_for_token(&listener, "s3cret", site, Duration::from_secs(10)).unwrap();
        let (refused, wrong, right) = client.join().unwrap();
        assert_eq!(token, "tok-123");
        assert!(refused.starts_with("HTTP/1.1 404"), "{refused}");
        assert!(wrong.starts_with("HTTP/1.1 403"), "{wrong}");
        assert!(right.starts_with("HTTP/1.1 200") && right.contains("Access-Control-Allow-Origin: https://zetta3d.ai"), "{right}");
    }

    #[test]
    fn the_connect_page_is_asked_for_z3d() {
        assert_eq!(connect_url("https://zetta3d.ai", 5000, "abc"), "https://zetta3d.ai/plugin-auth?port=5000&state=abc&client=z3d");
        assert_ne!(random_state(), random_state());
    }
}
