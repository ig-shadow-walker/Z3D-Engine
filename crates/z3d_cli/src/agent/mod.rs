//! Talking to a running game: the agent layer's connection.
//!
//! `z3d run` starts the game with a port for it to answer on (see the engine's `agent`
//! module), and writes `.z3d/session.json` in the game's folder while it runs. Other z3d
//! commands read that file to find the game, then send requests: JSON-RPC 2.0 over HTTP on
//! 127.0.0.1, Bevy's remote protocol plus z3d's own `z3d.*` methods.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::engine::{Project, Result};
use crate::run::emit;

mod anim;
mod audio;
mod cape;
mod cloth;
mod fx;
mod light;
mod nav;
pub(crate) mod terrain;
mod picture;
mod change;
mod check;
mod game_check;
mod input;
pub(crate) mod physics;
mod render;
mod saves;
mod text;
pub(crate) mod playtest;
pub use audio::{Action as AudioAction, audio};
pub use change::{Change, change, split_target, undo};
pub use check::{STEP_SECONDS, click, clock, press, profile, shot};
pub use game_check::check;
pub use input::{Action as InputAction, input};
pub use physics::{Action as PhysicsAction, Filter as PhysicsFilter, physics};
pub use playtest::playtest;
pub use render::{Action as RenderAction, render};
pub use saves::{Action as SavesAction, saves};
pub use text::text;
pub use anim::{Action as AnimAction, anim};
pub use fx::{Action as FxAction, fx};
pub use cloth::{Action as ClothAction, Cape as ClothCape, cloth};
pub use light::{Action as LightAction, light};
pub use nav::{Action as NavAction, nav};
pub use terrain::{Action as TerrainAction, terrain};

/// The port the game answers on, passed to it by `z3d run`.
pub const PORT_VAR: &str = "Z3D_AGENT_PORT";
/// Asks the game to run without a window.
pub const HEADLESS_VAR: &str = "Z3D_HEADLESS";

/// Set when z3d starts a game in the background for its own commands.
pub const BACKGROUND_VAR: &str = "Z3D_BACKGROUND";
/// How long a background game waits for requests before quitting, in seconds.
const BACKGROUND_IDLE_SECONDS: u64 = 600;

/// A game started by `z3d run`, as recorded in `.z3d/session.json`.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Session {
    pub pid: u32,
    pub port: u16,
    pub headless: bool,
    /// Started by z3d for its own commands (and stopped when idle), not by a person.
    #[serde(default)]
    pub background: bool,
    /// When it started, in seconds since 1970.
    #[serde(default)]
    pub started: u64,
    /// The game's program, to notice when it's been rebuilt since (by `z3d check`, say).
    #[serde(default)]
    pub program: Option<PathBuf>,
    /// "threejs" for a three.js game (run by z3d's web host); none for a Z3D game.
    #[serde(default)]
    pub engine: Option<String>,
}

/// Seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn session_file(project: &Path) -> PathBuf {
    project.join(".z3d").join("session.json")
}

impl Session {
    /// A free port pair for a new game (Bevy's render world takes the next port too).
    pub fn free_port() -> Result<u16> {
        for _ in 0..20 {
            let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Couldn't find a free port: {e}"))?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            drop(listener);
            if port < u16::MAX && TcpListener::bind(("127.0.0.1", port + 1)).is_ok() {
                return Ok(port);
            }
        }
        Err("Couldn't find two free ports for the game to answer on.".into())
    }

    /// Records the running game for other z3d commands.
    pub fn save(&self, project: &Path) -> Result<()> {
        let path = session_file(project);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        }
        fs::write(&path, serde_json::to_string_pretty(self).unwrap_or_default())
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))
    }

    /// Forgets the game, when it has ended (only if the file is still this game's).
    pub fn remove(&self, project: &Path) {
        let path = session_file(project);
        let current = fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Session>(&t).ok());
        if current.is_some_and(|s| s.pid == self.pid) {
            let _ = fs::remove_file(path);
        }
    }

    /// The game running for `project`, if there is one that answers.
    pub fn find(project: &Project) -> Option<Session> {
        let text = fs::read_to_string(session_file(&project.dir)).ok()?;
        let session: Session = serde_json::from_str(&text).ok()?;
        let hello = session.call("z3d.hello", None).ok()?;
        // The game that answers must be this project's: the one z3d started (its process)
        // and running in this project's folder. Another game could have taken the port.
        let dir = project.dir.canonicalize().ok();
        let same_dir = match hello["dir"].as_str() {
            Some(answered) => dir.is_some_and(|d| Path::new(answered) == d),
            None => true, // a game from before games reported their folder
        };
        (hello["pid"] == json!(session.pid) && same_dir).then_some(session)
    }

    /// Sends one request and returns its result, or the game's error. A three.js game's
    /// queries, descriptions and snapshots are worked out here from its world (see
    /// `crate::threejs::world`), so they mean the same as in a Z3D game.
    pub fn call(&self, method: &str, params: Option<Value>) -> Result<Value> {
        if self.engine.as_deref() == Some("threejs") && matches!(method, "z3d.query" | "z3d.describe" | "z3d.snapshot") {
            let world = self.call_game("z3d.world", None)?;
            let params = params.unwrap_or(Value::Null);
            return match method {
                "z3d.query" => {
                    let show: Vec<String> = params["show"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
                    crate::threejs::world::query(&world, params["query"].as_str().unwrap_or(""), &show)
                }
                "z3d.describe" => crate::threejs::world::describe(&world, params["address"].as_str().unwrap_or("")),
                _ => Ok(crate::threejs::world::snapshot(&world)),
            }
            .map_err(|e| format!("The game couldn't do `{method}`: {e}"));
        }
        self.call_game(method, params)
    }

    /// Sends one request to the game itself.
    fn call_game(&self, method: &str, params: Option<Value>) -> Result<Value> {
        let mut request = json!({ "jsonrpc": "2.0", "method": method, "id": 1 });
        if let Some(params) = params {
            request["params"] = params;
        }
        let url = format!("http://127.0.0.1:{}/", self.port);
        let body = ureq::post(&url)
            .header("content-type", "application/json")
            .send(request.to_string())
            .map_err(|e| format!("The game didn't answer on port {}: {e}", self.port))?
            .into_body()
            .read_to_string()
            .map_err(|e| format!("Couldn't read the game's answer: {e}"))?;
        let response: Value = serde_json::from_str(&body).map_err(|e| format!("The game's answer wasn't JSON: {e}"))?;
        if let Some(error) = response.get("error") {
            let message = error["message"].as_str().unwrap_or("unknown error");
            return Err(format!("The game couldn't do `{method}`: {message}"));
        }
        Ok(response.get("result").cloned().unwrap_or(Value::Null))
    }
}

/// The running game for the project in or above the current folder. When it isn't running,
/// z3d starts it in the background without a window (building it first if needed), and
/// restarts a background game whose code changed since it started.
pub(crate) fn running_game() -> Result<(Project, Session)> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    if let Some(session) = Session::find(&project) {
        let rebuilt = session.program.as_deref().is_some_and(|program| modified(program) > session.started);
        if !(session.background && (rebuilt || code_changed_since(&project.dir, session.started))) {
            return Ok((project, session));
        }
        eprintln!("{} changed since its background game started; restarting it.", project.name);
        let _ = session.call("z3d.quit", None);
        let start = std::time::Instant::now();
        while Session::find(&project).is_some() && start.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    let session = start_background(&project, false)?;
    Ok((project, session))
}

/// Starts the project's game afresh in the background with its clock paused from the first
/// frame, so nothing has moved yet: for playtests that must start the same way every time.
/// Stops the background game that runs now, if any. Its random numbers start from `seed` (the
/// engine's `Z3D_SEED`), so what the game draws while it starts, before a playtest can seed
/// it, is the same every time; and it has no player data yet (saves, volumes, bindings).
/// With `keep_data`, the player data the last fresh game left (saves, volumes, bindings)
/// stays: a playtest's `restart`, to check that what's saved survives the game closing.
pub(crate) fn fresh_paused_game_seeded(seed: Option<u64>, keep_data: bool) -> Result<(Project, Session)> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    // The game running now (if any) makes way, unless a person started it.
    if let Some(session) = Session::find(&project) {
        if !session.background {
            return Err("This starts the game afresh, which needs z3d to start it: stop the running game first (`z3d stop`).".into());
        }
        let _ = session.call("z3d.quit", None);
        let start = std::time::Instant::now();
        while Session::find(&project).is_some() && start.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    let session = start_background_seeded(&project, true, seed, keep_data)?;
    Ok((project, session))
}

/// Whether the game's code or settings changed after `since` (seconds since 1970).
/// When a file was last changed, in seconds since 1970 (0 if it can't be read).
fn modified(path: &Path) -> u64 {
    fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

fn code_changed_since(project: &Path, since: u64) -> bool {
    fn newest(path: &Path) -> u64 {
        if path.is_dir() {
            return fs::read_dir(path).map(|entries| entries.flatten().map(|e| newest(&e.path())).max().unwrap_or(0)).unwrap_or(0);
        }
        modified(path)
    }
    ["src", "Cargo.toml", "z3d.toml"].iter().map(|p| newest(&project.join(p))).max().unwrap_or(0) > since
}

/// Starts the game in the background, without a window, and waits until it answers. With
/// `paused`, its clock is paused from the first frame (the engine's `Z3D_PAUSED`).
fn start_background(project: &Project, paused: bool) -> Result<Session> {
    start_background_seeded(project, paused, None, false)
}

fn start_background_seeded(project: &Project, paused: bool, seed: Option<u64>, keep_data: bool) -> Result<Session> {
    eprintln!("Starting {} in the background, without a window (building it first if needed)...", project.name);
    let log_path = project.dir.join(".z3d").join("background.log");
    fs::create_dir_all(project.dir.join(".z3d")).map_err(|e| format!("Couldn't create .z3d: {e}"))?;
    let log = fs::File::create(&log_path).map_err(|e| format!("Couldn't write {}: {e}", log_path.display()))?;
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't find z3d itself: {e}"))?;
    let mut command = std::process::Command::new(exe);
    command
        .args(["run", "--headless", "--json"])
        .current_dir(&project.dir)
        .env(BACKGROUND_VAR, "1")
        .env("Z3D_IDLE_EXIT", BACKGROUND_IDLE_SECONDS.to_string())
        .env_remove("Z3D_PAUSED")
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    // Its own process group, so it outlives this command and a Ctrl+C meant for it.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    if paused {
        command.env("Z3D_PAUSED", "1");
    }
    command.env_remove("Z3D_SEED").env_remove("Z3D_DATA_DIR");
    if let Some(seed) = seed {
        command.env("Z3D_SEED", seed.to_string());
        // And no player data from before (saves, volumes, bindings): each run starts as a
        // new player's first, so both runs start the same.
        let data = project.dir.join(".z3d").join("playtest-data");
        if !keep_data {
            let _ = fs::remove_dir_all(&data);
        }
        command.env("Z3D_DATA_DIR", &data);
    }
    // Up to two tries: a game that starts but never answers has usually lost its port to
    // another program between z3d picking it and the game taking it; it gets a new one.
    for attempt in 1..=3 {
        let mut child = command.spawn().map_err(|e| format!("Couldn't start the game in the background: {e}"))?;
        let start = std::time::Instant::now();
        let mut started_at: Option<std::time::Instant> = None;
        // (The log is shared by both tries: this try's start is the next `game_started`.)
        let starts = |log: &str| log.matches("\"event\":\"game_started\"").count();
        let started_before = fs::read_to_string(&log_path).map_or(0, |log| starts(&log));
        let log_start = fs::read_to_string(&log_path).map_or(0, |log| log.len());
        loop {
            if let Some(session) = Session::find(project) {
                return Ok(session);
            }
            if let Ok(Some(_)) = child.try_wait() {
                return Err(background_failure(&log_path));
            }
            // Another program took the game's port between z3d picking it and the game
            // listening on it: start again on another port at once.
            let lost_port = fs::read_to_string(&log_path)
                .is_ok_and(|log| log.get(log_start..).is_some_and(|new| new.contains("remote server couldn't listen on")));
            if lost_port && attempt < 3 {
                stop_group(&mut child);
                eprintln!("The game's port was taken by another program; starting it again on another port...");
                break;
            }
            if started_at.is_none() && fs::read_to_string(&log_path).is_ok_and(|log| starts(&log) > started_before) {
                started_at = Some(std::time::Instant::now());
            }
            if started_at.is_some_and(|t| t.elapsed() > std::time::Duration::from_secs(30)) {
                stop_group(&mut child);
                if attempt < 3 {
                    eprintln!("The game started but didn't answer on its port within 30 seconds; starting it again on another port...");
                    break;
                }
                return Err(format!(
                    "The game started twice but never answered z3d on its port (another program may be taking the ports z3d picks). Its output is in {}.",
                    log_path.display()
                ));
            }
            if start.elapsed() > std::time::Duration::from_secs(20 * 60) {
                stop_group(&mut child);
                return Err(format!("The game didn't start within 20 minutes. Its output is in {}.", log_path.display()));
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    unreachable!("the second try returns")
}

/// Stops a background `z3d run` and the game it started (its process group).
fn stop_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill").args(["-TERM", &format!("-{}", child.id())]).status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Why the background game stopped before answering: its build errors, or the end of its log.
fn background_failure(log_path: &Path) -> String {
    let log = fs::read_to_string(log_path).unwrap_or_default();
    // The game refused z3d.toml as it started (the sections it reads itself: [input],
    // [audio], [text], [navigation]): said as a z3d.toml problem, at its section's line.
    if let Some(message) = log.lines().find_map(|l| l.trim().strip_prefix("z3d.toml: ")) {
        let project_dir = log_path.parent().and_then(Path::parent);
        let line = project_dir.and_then(|dir| settings_line(&dir.join("z3d.toml"), message));
        return match line {
            Some(line) => format!("z3d.toml:{line}: {message}"),
            None => format!("z3d.toml: {message}"),
        };
    }
    for line in log.lines() {
        if let Ok(event) = serde_json::from_str::<Value>(line)
            && event["event"] == "build_finished"
            && event["success"] == json!(false)
        {
            let errors: Vec<String> = event["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .take(5)
                .map(|e| format!("  {}:{}:{}: {}", e["file"].as_str().unwrap_or("?"), e["line"], e["column"], e["message"].as_str().unwrap_or("")))
                .collect();
            return format!("The game doesn't build, so z3d can't look into it:\n{}", errors.join("\n"));
        }
    }
    // z3d's own events read as words; the game's output as it is; blank lines left out.
    let lines: Vec<String> = log
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|line| match serde_json::from_str::<Value>(line) {
            Ok(event) if event["event"] == "game_exited" => match event["code"].as_i64() {
                Some(code) => format!("(the game exited with code {code})"),
                None => "(the game was stopped by a signal)".to_string(),
            },
            Ok(event) if event["event"] == "game_started" => "(the game started)".to_string(),
            Ok(event) if event["event"] == "build_finished" => "(it built)".to_string(),
            Ok(event) if event["event"].is_string() => format!("({})", event["event"].as_str().unwrap_or("")),
            _ => line.to_string(),
        })
        .collect();
    let mut tail: Vec<String> = lines.iter().rev().take(12).cloned().collect();
    tail.reverse();
    tail.dedup();
    format!(
        "The game stopped before it could answer. The end of its output, in {}:\n  {}",
        log_path.display(),
        tail.join("\n  ")
    )
}

/// The line of z3d.toml with the section a message names (`[input.actions] jump: ...` → the
/// `[input.actions]` line, or the nearest section above it that's there, such as `[input]`).
fn settings_line(path: &Path, message: &str) -> Option<usize> {
    let text = fs::read_to_string(path).ok()?;
    let start = message.find('[')?;
    let end = start + message[start..].find(']')?;
    let mut section = &message[start + 1..end];
    // The setting named after the section, if any: `[input.actions] jump: ...`.
    let key: String = message[end + 1..].trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect();
    let lines: Vec<&str> = text.lines().collect();
    loop {
        let header = format!("[{section}]");
        if let Some(index) = lines.iter().position(|l| l.trim().starts_with(&header)) {
            let setting = lines[index + 1..]
                .iter()
                .take_while(|l| !l.trim_start().starts_with('['))
                .position(|l| !key.is_empty() && l.trim_start().strip_prefix(key.as_str()).is_some_and(|rest| rest.trim_start().starts_with('=')));
            return Some(setting.map_or(index + 1, |i| index + 2 + i));
        }
        section = &section[..section.rfind('.')?];
    }
}

/// `z3d stop`: ends the running game.
pub fn stop(json: bool) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let Some(session) = Session::find(&project) else {
        if json {
            emit(json!({ "event": "stopped", "was_running": false }));
        } else {
            println!("{} isn't running.", project.name);
        }
        return Ok(0);
    };
    session.call("z3d.quit", None)?;
    // Until it has really gone, so the next command starts a new game rather than reaching
    // the one closing.
    let start = std::time::Instant::now();
    while Session::find(&project).is_some() && start.elapsed() < std::time::Duration::from_secs(15) {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if json {
        emit(json!({ "event": "stopped", "was_running": true, "pid": session.pid }));
    } else {
        println!("Stopped {}.", project.name);
    }
    Ok(0)
}

/// `z3d call <method> [params]`: one raw request to the running game.
pub fn call(method: &str, params: Option<&str>, json: bool) -> Result<u8> {
    let params = match params {
        Some(text) => Some(serde_json::from_str::<Value>(text).map_err(|e| format!("The params aren't valid JSON: {e}"))?),
        None => None,
    };
    let (_, session) = running_game()?;
    let result = session.call(method, params)?;
    if json {
        emit(json!({ "event": "result", "method": method, "result": result }));
    } else {
        println!("{}", serde_json::to_string_pretty(&result).unwrap_or_default());
    }
    Ok(0)
}

/// `z3d describe <address>`: an entity's components, in BSN, and where it's written.
pub fn describe(address: &str, all: bool, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let result = session.call("z3d.describe", Some(json!({ "address": address, "all": all })))?;
    if json {
        let mut event = result;
        event["event"] = json!("entity");
        emit(event);
        return Ok(0);
    }
    println!("{}  (entity {})", result["address"].as_str().unwrap_or(address), result["entity"].as_str().unwrap_or("?"));
    if let Some(written) = result["written_in"].as_object() {
        let path = written["path"].as_str().unwrap_or("");
        println!(
            "  written in {}:{}{}",
            written["file"].as_str().unwrap_or("?"),
            written["line"],
            if path.is_empty() { String::new() } else { format!(" ({path})") }
        );
    }
    if let Some(prefab) = result["prefab"].as_str() {
        println!("  prefab: {prefab}");
    }
    let list = |key: &str| result[key].as_array().map(|items| items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    if !list("tags").is_empty() {
        println!("  tags: {}", list("tags"));
    }
    if let Some(parent) = result["parent"].as_str() {
        println!("  parent: {parent}");
    }
    if !list("children").is_empty() {
        println!("  children: {}", list("children"));
    }
    println!();
    for component in result["components"].as_array().into_iter().flatten() {
        println!("{}", component["bsn"].as_str().unwrap_or("?"));
    }
    if let Some(hidden) = result["physics_engine_components"].as_u64().filter(|&n| n > 0) {
        println!();
        println!("(and {hidden} of the physics engine's own components, which z3d keeps in step with its own; --all shows them)");
    }
    Ok(0)
}

/// `z3d types [filter]`: the component types the game knows, with their fields.
pub fn types(filter: Option<&str>, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let result = session.call("z3d.types", Some(json!({ "filter": filter })))?;
    if json {
        let mut event = result;
        event["event"] = json!("types");
        emit(event);
        return Ok(0);
    }
    let all_types = result["types"].as_array().cloned().unwrap_or_default();
    // A type named exactly as asked: that one in full, the others that contain the words by
    // name only (`z3d types Camera` is about Camera, not the 30 types with "camera" in them).
    let exact: Vec<Value> = match filter {
        Some(f) => all_types.iter().filter(|t| t["type"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(f))).cloned().collect(),
        None => Vec::new(),
    };
    let types = if exact.is_empty() { all_types.clone() } else { exact.clone() };
    for ty in &types {
        let name = ty["type"].as_str().unwrap_or("?");
        let fields: Vec<String> = ty["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| format!("{}: {}", f["name"].as_str().unwrap_or("?"), f["type"].as_str().unwrap_or("?")))
            .collect();
        let variants: Vec<&str> = ty["variants"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let shape = match ty["kind"].as_str() {
            Some("struct") if !fields.is_empty() => format!(" {{ {} }}", fields.join(", ")),
            Some("tuple struct") => format!("({})", fields.iter().map(|f| f.split(": ").nth(1).unwrap_or("?").to_string()).collect::<Vec<_>>().join(", ")),
            Some("enum") => format!(": {}", variants.join(" | ")),
            _ => String::new(),
        };
        let default = if ty["has_default"] == json!(false) { "  (no default: give every field)" } else { "" };
        println!("{name}{shape}{default}");
    }
    if !exact.is_empty() {
        let others: Vec<&str> = all_types.iter().filter_map(|t| t["type"].as_str()).filter(|n| !exact.iter().any(|e| e["type"].as_str() == Some(n))).collect();
        if !others.is_empty() {
            eprintln!(
                "{} more contain `{}`: {}{}",
                others.len(),
                filter.unwrap_or(""),
                others.iter().take(12).copied().collect::<Vec<_>>().join(", "),
                if others.len() > 12 { ", ..." } else { "" }
            );
        }
        return Ok(0);
    }
    eprintln!("{} component types{}", types.len(), filter.map(|f| format!(" matching `{f}`")).unwrap_or_default());
    Ok(0)
}

/// `z3d query "<expression>"`: the running game's entities that match, with any values asked
/// for with `--show`.
pub fn query(expression: &str, show: &[String], all: bool, json: bool) -> Result<u8> {
    // Read here first, so a mistake points at the query even before the game is asked.
    if let Err(e) = z3d_bsn::parse_query(expression) {
        return Err(e.display("query", expression));
    }
    let (_, session) = running_game()?;
    let result = session.call("z3d.query", Some(json!({ "query": expression, "show": show, "all": all })))?;
    if json {
        let mut event = result;
        event["event"] = json!("query");
        emit(event);
        return Ok(0);
    }
    let entities = result["entities"].as_array().cloned().unwrap_or_default();
    for entity in &entities {
        let values: Vec<String> = entity["values"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(spec, value)| format!("{spec} = {}", value.as_str().unwrap_or("(none)")))
            .collect();
        let address = entity["address"].as_str().unwrap_or("?");
        if values.is_empty() {
            println!("{address}");
        } else {
            println!("{address}  {}", values.join("  "));
        }
    }
    eprintln!("{} {}", entities.len(), if entities.len() == 1 { "entity" } else { "entities" });
    Ok(0)
}

/// `z3d set --live`: changes the running game only. Undo it with `z3d reload`, keep it by
/// running the same `z3d set` without `--live`.
pub fn set_live(address: &str, target: &str, value: Option<&str>, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let (component, field, value) = match value {
        Some(value) => {
            let (component, field) = change::split_target(target);
            (component, field.join("."), value.to_string())
        }
        None => {
            // A whole component: its name is the first part of its text.
            let parsed = z3d_bsn::parse_component(target).map_err(|e| e.0)?;
            let name = z3d_bsn::component_name(&parsed).ok_or_else(|| format!("`{target}` isn't a component"))?;
            (name, String::new(), target.to_string())
        }
    };
    let result = session.call("z3d.set_live", Some(json!({ "address": address, "component": component, "field": field, "value": value })))?;
    if json {
        let mut event = result;
        event["event"] = json!("live_change");
        emit(event);
    } else {
        println!("Changed {} in the running game (not its file):", result["address"].as_str().unwrap_or(address));
        if session.engine.as_deref() == Some("threejs") {
            let field = result["field"].as_str().filter(|f| !f.is_empty()).map(|f| format!(".{f}")).unwrap_or_default();
            println!("{}{field} = {}", result["component"].as_str().unwrap_or("?"), result["value"].as_str().unwrap_or("?"));
            eprintln!("It lasts until the game restarts; keep it by changing the code in src/.");
        } else {
            println!("{}", result["component"].as_str().unwrap_or("?"));
            eprintln!("Drop live changes with `z3d reload`; keep one by running the same `z3d set` without --live.");
        }
    }
    Ok(0)
}

/// `z3d reload [scene]`: reloads scenes from their files, dropping live changes.
/// `z3d open <scene>`: plays a scene in place of the start scene (a system's sandbox scene);
/// with no scene, back to the start scene.
pub fn open(scene: Option<&str>, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let opened = session.call("z3d.open_scene", Some(json!({ "scene": scene })))?;
    let name = opened["scene"].as_str().unwrap_or_default().to_string();
    let changed = opened["changed"].as_bool() == Some(true);
    if changed {
        playtest::wait_for_open(&session, &name)?;
    }
    if json {
        emit(json!({ "event": "opened", "scene": name, "changed": changed, "start_scene": opened["start_scene"] }));
    } else if !changed {
        println!("{name} is already open.");
    } else if opened["start_scene"].as_str() == Some(name.as_str()) {
        println!("Back to the start scene, {name}.");
    } else {
        println!("Opened {name} in place of the start scene (`z3d open` with no scene goes back; restarting the game does too).");
    }
    Ok(0)
}

pub fn reload(scene: Option<&str>, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let before = session.call("z3d.scene_status", Some(json!({})))?;
    let result = session.call("z3d.reload", Some(json!({ "scene": scene })))?;
    // Back only once the files are loaded and their entities rebuilt, so what comes next
    // (`z3d set --live`, a query) sees the reloaded scenes.
    playtest::wait_for_reload(&session, &before, &result)?;
    let scenes: Vec<&str> = result["reloaded"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if json {
        emit(json!({ "event": "reloaded", "scenes": scenes }));
    } else {
        println!("Reloaded {} from {}.", if scenes.len() == 1 { "the scene" } else { "the scenes" }, scenes.join(", "));
    }
    Ok(0)
}
