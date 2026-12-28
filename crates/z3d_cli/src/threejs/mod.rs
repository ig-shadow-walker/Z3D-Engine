//! Games made with three.js. A person starting a web game picks its engine: three.js (a small
//! download that starts at once, web only) or Z3D (the same game on the web, computers and
//! phones). A three.js game is a Vite + TypeScript project whose z3d.toml says
//! `engine = "threejs"`, with z3d's small runtime in `src/z3d/` (templates/threejs).
//!
//! z3d drives it the way it drives Z3D games: a host (host.mjs, in ~/.z3d/web) runs the game's
//! Vite server and Chromium, and answers z3d's JSON-RPC methods through the bridge the game
//! loads in development. Queries run here, over the world the bridge sends (see `world`).
//! `z3d build --target web` is Vite's production build, without the bridge.

pub mod world;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::json;

use crate::engine::{Project, Result};
use crate::run::emit;

/// The host z3d runs three.js games with.
const HOST: &str = include_str!("host.mjs");
const HOST_PACKAGE: &str = include_str!("host-package.json");
/// The Playwright version the host's package pins (its Chromium is installed to match).
const PLAYWRIGHT: &str = "1.65.1";

/// Whether `dir` holds a three.js game: its z3d.toml says `engine = "threejs"`.
pub fn is_game(dir: &Path) -> bool {
    fs::read_to_string(dir.join("z3d.toml"))
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .is_some_and(|table| table.get("engine").and_then(|e| e.as_str()) == Some("threejs"))
}

/// The three.js game in `dir` (which `is_game`).
pub fn project_at(dir: &Path) -> Project {
    let name = fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|v| v["name"].as_str().map(str::to_string))
        .unwrap_or_else(|| dir.file_name().map_or("game".into(), |n| n.to_string_lossy().to_string()));
    Project { dir: dir.to_path_buf(), name }
}

/// The game in or above the current folder, when it's a three.js game (the nearest game wins,
/// whichever kind: a Z3D game inside a three.js game's folder is a Z3D game).
pub fn current() -> Option<Project> {
    let cwd = std::env::current_dir().ok()?;
    Project::find(&cwd).ok().filter(|project| is_game(&project.dir))
}

// ---------------------------------------------------------------------------------------
// A new game

macro_rules! template {
    ($($path:literal => $file:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../../../../templates/threejs/", $file)))),*]
    };
}

/// The new game's files: (path in the game, contents with {{name}} and {{display_name}}).
const FILES: &[(&str, &str)] = template![
    "package.json" => "package.json.tmpl",
    "z3d.toml" => "z3d.toml.tmpl",
    "index.html" => "index.html.tmpl",
    ".gitignore" => "gitignore.tmpl",
    "vite.config.ts" => "vite.config.ts",
    "tsconfig.json" => "tsconfig.json",
    "src/style.css" => "src/style.css",
    "src/main.ts" => "src/main.ts",
    "src/game/game.ts" => "src/game/game.ts",
    "playtests/hop.toml" => "playtests/hop.toml",
];

/// z3d's runtime in the game (src/z3d/), which `z3d skills update` keeps in step with z3d.
pub const RUNTIME: &[(&str, &str)] = template![
    "src/z3d/index.ts" => "src/z3d/index.ts",
    "src/z3d/game.ts" => "src/z3d/game.ts",
    "src/z3d/clock.ts" => "src/z3d/clock.ts",
    "src/z3d/input.ts" => "src/z3d/input.ts",
    "src/z3d/random.ts" => "src/z3d/random.ts",
    "src/z3d/feel.ts" => "src/z3d/feel.ts",
    "src/z3d/world.ts" => "src/z3d/world.ts",
    "src/z3d/bridge.ts" => "src/z3d/bridge.ts",
    "src/z3d/dispose.ts" => "src/z3d/dispose.ts",
    "src/z3d/textures.ts" => "src/z3d/textures.ts",
    "src/z3d/sky.ts" => "src/z3d/sky.ts",
    "src/z3d/vfx/index.ts" => "src/z3d/vfx/index.ts",
    "src/z3d/vfx/timeline.ts" => "src/z3d/vfx/timeline.ts",
    "src/z3d/vfx/textures.ts" => "src/z3d/vfx/textures.ts",
    "src/z3d/vfx/geometry.ts" => "src/z3d/vfx/geometry.ts",
    "src/z3d/vfx/materials.ts" => "src/z3d/vfx/materials.ts",
    "src/z3d/vfx/post.ts" => "src/z3d/vfx/post.ts",
    "src/z3d/terrain/index.ts" => "src/z3d/terrain/index.ts",
    "src/z3d/terrain/toml.ts" => "src/z3d/terrain/toml.ts",
    "src/z3d/terrain/settings.ts" => "src/z3d/terrain/settings.ts",
    "src/z3d/terrain/control.ts" => "src/z3d/terrain/control.ts",
    "src/z3d/terrain/png.ts" => "src/z3d/terrain/png.ts",
    "src/z3d/terrain/data.ts" => "src/z3d/terrain/data.ts",
    "src/z3d/terrain/mesher.ts" => "src/z3d/terrain/mesher.ts",
    "src/z3d/terrain/textures.ts" => "src/z3d/terrain/textures.ts",
    "src/z3d/terrain/material.ts" => "src/z3d/terrain/material.ts",
    "src/z3d/terrain/physics.ts" => "src/z3d/terrain/physics.ts",
    "src/z3d/terrain/instancer.ts" => "src/z3d/terrain/instancer.ts",
    "src/z3d/navigation/index.ts" => "src/z3d/navigation/index.ts",
    "src/z3d/navigation/config.ts" => "src/z3d/navigation/config.ts",
    "src/z3d/navigation/sources.ts" => "src/z3d/navigation/sources.ts",
    "src/z3d/navigation/build.ts" => "src/z3d/navigation/build.ts",
    "src/z3d/navigation/draw.ts" => "src/z3d/navigation/draw.ts",
    "src/z3d/physics/index.ts" => "src/z3d/physics/index.ts",
    "src/z3d/physics/components.ts" => "src/z3d/physics/components.ts",
    "src/z3d/physics/geometry.ts" => "src/z3d/physics/geometry.ts",
    "src/z3d/physics/jolt.ts" => "src/z3d/physics/jolt.ts",
    "src/z3d/physics/agent.ts" => "src/z3d/physics/agent.ts",
    "src/z3d/cloth/index.ts" => "src/z3d/cloth/index.ts",
    "src/z3d/cloth/def.ts" => "src/z3d/cloth/def.ts",
    "src/z3d/cloth/model.ts" => "src/z3d/cloth/model.ts",
    "src/z3d/cloth/wind.ts" => "src/z3d/cloth/wind.ts",
    "src/z3d/cloth/colliders.ts" => "src/z3d/cloth/colliders.ts",
    "src/z3d/cloth/jolt.ts" => "src/z3d/cloth/jolt.ts",
    "src/z3d/cloth/solver.ts" => "src/z3d/cloth/solver.ts",
    "src/z3d/cloth/gpu.ts" => "src/z3d/cloth/gpu.ts",
    "src/z3d/cloth/wrap.ts" => "src/z3d/cloth/wrap.ts",
    // The shader both engines run, as the engine has it.
    "src/z3d/cloth/solver.wgsl" => "../../crates/z3d_engine/src/cloth/solver.wesl",
    "src/z3d/cloth/draw.ts" => "src/z3d/cloth/draw.ts",
    "src/z3d/cloth/agent.ts" => "src/z3d/cloth/agent.ts",
    "src/z3d/cloth/check.ts" => "src/z3d/cloth/check.ts",
    // Characters dressed on Zetta 3D: their garments' cloth, by Zetta's own solver.
    "src/z3d/outfit/index.ts" => "src/z3d/outfit/index.ts",
    "src/z3d/outfit/agent.ts" => "src/z3d/outfit/agent.ts",
    "src/z3d/outfit/runtime.ts" => "src/z3d/outfit/runtime.ts",
    "src/z3d/outfit/config.ts" => "src/z3d/outfit/config.ts",
    "src/z3d/outfit/cloth-runtime.ts" => "src/z3d/outfit/cloth-runtime.ts",
    "src/z3d/outfit/cloth-rig.ts" => "src/z3d/outfit/cloth-rig.ts",
    "src/z3d/outfit/cloth-sim.ts" => "src/z3d/outfit/cloth-sim.ts",
    "src/z3d/outfit/cloth-xpbd.ts" => "src/z3d/outfit/cloth-xpbd.ts",
    "src/z3d/outfit/cloth-arms.ts" => "src/z3d/outfit/cloth-arms.ts",
    "src/z3d/outfit/cloth-freedom.ts" => "src/z3d/outfit/cloth-freedom.ts",
    "src/z3d/outfit/cloth-draw.ts" => "src/z3d/outfit/cloth-draw.ts",
    "src/z3d/outfit/cloth-draw-choice.ts" => "src/z3d/outfit/cloth-draw-choice.ts",
    "src/z3d/outfit/cloth-skin.ts" => "src/z3d/outfit/cloth-skin.ts",
    "src/z3d/outfit/cloth-worn-on.ts" => "src/z3d/outfit/cloth-worn-on.ts",
    "src/z3d/outfit/cloth-layers.ts" => "src/z3d/outfit/cloth-layers.ts",
    "src/z3d/outfit/cloth-cover.ts" => "src/z3d/outfit/cloth-cover.ts",
    "src/z3d/outfit/cloth-faces.ts" => "src/z3d/outfit/cloth-faces.ts",
    "src/z3d/outfit/surface-points.ts" => "src/z3d/outfit/surface-points.ts",
    "src/z3d/outfit/weld.ts" => "src/z3d/outfit/weld.ts",
    "src/z3d/outfit/flags.ts" => "src/z3d/outfit/flags.ts",
];

/// `z3d new <path> --target web --engine threejs`.
pub fn new_game(path: &Path, json: bool) -> Result<u8> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).ok_or("Give the new game a folder name, such as `my-game`.")?;
    crate::new::check_name(&name)?;
    if path.exists() {
        return Err(format!("{} already exists. Pick a new folder name.", path.display()));
    }
    let display = crate::export::title_case(&name);
    let fill = |text: &str| text.replace("{{name}}", &name).replace("{{display_name}}", &display);
    for (file, contents) in FILES {
        write(&path.join(file), &fill(contents))?;
    }
    for (file, contents) in RUNTIME {
        write(&path.join(file), &crate::skills::runtime_file(contents))?;
    }
    crate::skills::write_new_kind(path, &display, crate::skills::Kind::Threejs)?;
    if !json {
        println!("Created {name} at {}: a three.js game (TypeScript, Vite, three.js 0.187).", path.display());
        println!("Coding agents: AGENTS.md, the z3d-threejs skills and the game-making sets (in .agents/skills and .claude/skills).");
    }
    let installed = match node_major() {
        Ok(_) => {
            if !json {
                println!("Installing its packages (npm install)...");
            }
            npm(path, &["install", "--no-audit", "--no-fund"], json).map(|()| true)
        }
        Err(e) => {
            eprintln!("{e}");
            Ok(false)
        }
    }?;
    if json {
        emit(json!({ "event": "created", "path": path, "name": name, "engine": "threejs", "packages_installed": installed }));
    } else {
        println!();
        println!("Next:");
        println!("  cd {}", path.display());
        println!("  z3d run      (opens it in a browser window; z3d installs its browser tools the first time)");
    }
    Ok(0)
}

fn write(path: &Path, contents: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
    }
    fs::write(path, contents).map_err(|e| format!("Couldn't write {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------------------
// Node, npm and the host

/// Node.js's major version, or how to get it.
fn node_major() -> Result<u32> {
    let output = Command::new("node").arg("--version").output().map_err(|_| {
        "three.js games need Node.js 20.19 or later, which isn't installed. Ask the person to install it \
         (https://nodejs.org, or their package manager), then run the command again."
            .to_string()
    })?;
    let version = String::from_utf8_lossy(&output.stdout).trim().trim_start_matches('v').to_string();
    let major: u32 = version.split('.').next().and_then(|m| m.parse().ok()).unwrap_or(0);
    if major < 20 {
        return Err(format!("three.js games need Node.js 20.19 or later; this computer has {version}. Ask the person to update it."));
    }
    Ok(major)
}

/// Node.js's version (`v24.1.0`), if it's installed.
pub fn node_version() -> Option<String> {
    let output = Command::new("node").arg("--version").output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Whether z3d's tools for three.js games (the host, Playwright, its Chromium) are installed.
pub fn tools_installed() -> bool {
    web_home().is_ok_and(|home| home.join("node_modules/playwright").is_dir() && home.join(format!(".chromium-{PLAYWRIGHT}")).is_file())
}

fn npm_program() -> &'static str {
    if cfg!(windows) { "npm.cmd" } else { "npm" }
}

fn npx_program() -> &'static str {
    if cfg!(windows) { "npx.cmd" } else { "npx" }
}

/// Runs npm in `dir`; its output goes to stderr (stdout stays z3d's).
fn npm(dir: &Path, args: &[&str], _json: bool) -> Result<()> {
    let status = Command::new(npm_program())
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::from(std::io::stderr()))
        .status()
        .map_err(|e| format!("Couldn't run npm: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("`npm {}` failed in {} (its output is above).", args.join(" "), dir.display())) }
}

/// The folder z3d keeps its web tools in: ~/.z3d/web.
fn web_home() -> Result<PathBuf> {
    Ok(crate::download::z3d_home()?.join("web"))
}

/// The host, its Playwright and Playwright's Chromium, installed (once) and up to date.
/// Returns the host's path.
pub fn ensure_host(json: bool) -> Result<PathBuf> {
    node_major()?;
    let home = web_home()?;
    fs::create_dir_all(&home).map_err(|e| format!("Couldn't create {}: {e}", home.display()))?;
    let host = home.join("host.mjs");
    if fs::read_to_string(&host).ok().as_deref() != Some(HOST) {
        write(&host, HOST)?;
    }
    let package = home.join("package.json");
    let package_changed = fs::read_to_string(&package).ok().as_deref() != Some(HOST_PACKAGE);
    if package_changed {
        write(&package, HOST_PACKAGE)?;
    }
    if package_changed || !home.join("node_modules/playwright").is_dir() {
        if !json {
            eprintln!("Installing Playwright {PLAYWRIGHT} for z3d's three.js tools in {} (once)...", home.display());
        }
        npm(&home, &["install", "--no-audit", "--no-fund"], json)?;
    }
    let marker = home.join(format!(".chromium-{PLAYWRIGHT}"));
    if !marker.is_file() {
        if !json {
            eprintln!("Installing Playwright's Chromium (about 150 MB, once)...");
        }
        let status = Command::new(npx_program())
            .args(["--no-install", "playwright", "install", "chromium"])
            .current_dir(&home)
            .stdout(Stdio::from(std::io::stderr()))
            .status()
            .map_err(|e| format!("Couldn't run npx: {e}"))?;
        if !status.success() {
            return Err("Installing Playwright's Chromium failed (its output is above).".into());
        }
        write(&marker, "")?;
    }
    Ok(host)
}

/// `z3d setup web`: the tools three.js games need, installed now rather than on first use.
pub fn setup(json: bool) -> Result<u8> {
    let host = ensure_host(json)?;
    if json {
        emit(json!({ "event": "setup", "platform": "web", "host": host }));
    } else {
        println!("Ready for three.js games: Node.js, Playwright {PLAYWRIGHT} and its Chromium (in {}).", web_home()?.display());
    }
    Ok(0)
}

/// Packages z3d's runtime (src/z3d/) imports besides three: navigation's Recast and physics's
/// Jolt (JoltPhysics.js). A game made before the runtime needed one gets it added to its
/// package.json. Only a game that imports that part of the runtime bundles it.
pub const RUNTIME_PACKAGES: &[(&str, &str)] = &[("@recast-navigation/core", "0.44.0"), ("jolt-physics", "1.1.2")];

/// package.json's text with the runtime's packages its `dependencies` lack, or None when it has
/// them all (a line each, so the file keeps its layout).
fn with_runtime_packages(text: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(text).ok()?;
    let missing: Vec<&(&str, &str)> = RUNTIME_PACKAGES.iter().filter(|(name, _)| parsed["dependencies"].get(name).is_none() && parsed["devDependencies"].get(name).is_none()).collect();
    if missing.is_empty() {
        return None;
    }
    let at = text.find("\"dependencies\"")?;
    let open = at + text[at..].find('{')? + 1;
    let after = &text[open..];
    let indent = after.trim_start_matches(['\r', '\n']).chars().take_while(|c| *c == ' ' || *c == '\t').collect::<String>();
    let empty = after.trim_start().starts_with('}');
    let indent = if indent.is_empty() { "    ".to_string() } else { indent };
    let lines: Vec<String> = missing.iter().map(|(name, version)| format!("\n{indent}\"{name}\": \"{version}\"")).collect();
    let insert = if empty { format!("{}\n", lines.join(",")) } else { format!("{},", lines.join(",")) };
    let out = format!("{}{insert}{}", &text[..open], after);
    serde_json::from_str::<serde_json::Value>(&out).ok().map(|_| out)
}

/// The game's packages, installed when they aren't.
pub(crate) fn ensure_packages(project: &Project, json: bool) -> Result<()> {
    node_major()?;
    let package = project.dir.join("package.json");
    let added = match fs::read_to_string(&package).ok().as_deref().and_then(with_runtime_packages) {
        Some(text) => {
            write(&package, &text)?;
            if !json {
                eprintln!("Added z3d's runtime packages to package.json ({}).", RUNTIME_PACKAGES.iter().map(|(n, v)| format!("{n} {v}")).collect::<Vec<_>>().join(", "));
            }
            true
        }
        None => false,
    };
    let installed = RUNTIME_PACKAGES.iter().all(|(name, _)| project.dir.join("node_modules").join(name).is_dir());
    if !added && installed && project.dir.join("node_modules/vite").is_dir() && project.dir.join("node_modules/three").is_dir() {
        return Ok(());
    }
    if !json {
        eprintln!("Installing {}'s packages (npm install)...", project.name);
    }
    npm(&project.dir, &["install", "--no-audit", "--no-fund"], json)
}

/// Whether z3d.toml's `[web] renderer` asks for the WebGL2 fallback while developing.
fn webgl_only(project: &Project) -> bool {
    let table = fs::read_to_string(project.dir.join("z3d.toml")).ok().and_then(|t| t.parse::<toml::Table>().ok()).unwrap_or_default();
    table.get("web").and_then(|w| w.get("renderer")).and_then(|r| r.as_str()) == Some("webgl2")
}

/// The window size z3d.toml gives.
fn window_size(project: &Project) -> (u32, u32) {
    let table = fs::read_to_string(project.dir.join("z3d.toml")).ok().and_then(|t| t.parse::<toml::Table>().ok()).unwrap_or_default();
    let window = table.get("window").and_then(|w| w.as_table());
    let get = |key: &str, default: u32| window.and_then(|w| w.get(key)).and_then(|v| v.as_integer()).map_or(default, |v| v as u32);
    (get("width", 1280), get("height", 720))
}

// ---------------------------------------------------------------------------------------
// Commands

/// `z3d run` for a three.js game: its Vite server and Chromium (a window, or headless for
/// z3d's own commands), answering z3d's commands until it's closed.
pub fn run(project: &Project, headless: bool, json: bool) -> Result<u8> {
    let host = ensure_host(json)?;
    ensure_packages(project, json)?;
    let port = crate::agent::Session::free_port()?;
    let (width, height) = window_size(project);
    let mut command = Command::new("node");
    command
        .arg(&host)
        .current_dir(&project.dir)
        .env("Z3D_GAME_DIR", &project.dir)
        .env("Z3D_PORT", port.to_string())
        .env("Z3D_WIDTH", width.to_string())
        .env("Z3D_HEIGHT", height.to_string())
        .env("NODE_PATH", web_home()?.join("node_modules"))
        .stdout(Stdio::from(std::io::stderr()));
    if webgl_only(project) {
        command.env("Z3D_WEBGL", "1");
    } else {
        command.env_remove("Z3D_WEBGL");
    }
    if headless {
        command.env("Z3D_HEADLESS", "1");
    } else {
        command.env_remove("Z3D_HEADLESS");
    }
    if std::env::var_os("Z3D_DATA_DIR").is_none() {
        command.env("Z3D_DATA_DIR", project.dir.join(".z3d").join("data"));
    }
    let mut child = command.spawn().map_err(|e| format!("Couldn't start z3d's web host (node): {e}"))?;
    if json {
        emit(json!({ "event": "game_started", "pid": child.id(), "port": port, "headless": headless, "engine": "threejs" }));
    } else if !headless {
        eprintln!("Opening {} in a browser window...", project.name);
    }
    let session = crate::agent::Session {
        pid: child.id(),
        port,
        headless,
        background: std::env::var_os(crate::agent::BACKGROUND_VAR).is_some(),
        started: crate::agent::now(),
        program: None,
        engine: Some("threejs".into()),
    };
    if let Err(e) = session.save(&project.dir) {
        eprintln!("{e}");
    }
    let status = child.wait().map_err(|e| format!("Lost track of the game: {e}"))?;
    session.remove(&project.dir);
    if json {
        emit(json!({ "event": "game_exited", "code": status.code() }));
    }
    Ok(if status.success() { 0 } else { 1 })
}

/// One TypeScript error: `src/game/game.ts(12,5): error TS2322: Type ...`.
fn typescript_problems(output: &str) -> Vec<(String, u64, u64, String)> {
    let mut problems: Vec<(String, u64, u64, String)> = Vec::new();
    for line in output.lines() {
        let Some((place, message)) = line.split_once("): error ") else {
            if let Some(last) = problems.last_mut().filter(|_| line.starts_with("  ")) {
                last.3.push('\n');
                last.3.push_str(line.trim_end());
            }
            continue;
        };
        let Some((file, position)) = place.rsplit_once('(') else { continue };
        let mut numbers = position.split(',').map(|n| n.trim().parse::<u64>().unwrap_or(0));
        problems.push((file.trim().to_string(), numbers.next().unwrap_or(0), numbers.next().unwrap_or(0), message.trim().to_string()));
    }
    problems
}

/// Typechecks the game; Err with its problems.
pub(crate) fn typecheck(project: &Project) -> std::result::Result<(), Vec<serde_json::Value>> {
    let output = Command::new(npx_program()).args(["--no-install", "tsc", "--noEmit", "--pretty", "false"]).current_dir(&project.dir).output();
    let output = match output {
        Ok(output) => output,
        Err(e) => return Err(vec![json!({ "kind": "build", "file": "", "message": format!("Couldn't run the TypeScript compiler: {e}") })]),
    };
    if output.status.success() {
        return Ok(());
    }
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let problems = typescript_problems(&text);
    if problems.is_empty() {
        return Err(vec![json!({ "kind": "build", "file": "", "message": text.trim() })]);
    }
    Err(problems.into_iter().map(|(file, line, column, message)| json!({ "kind": "build", "file": file, "line": line, "column": column, "message": message })).collect())
}

/// `z3d check` for a three.js game: z3d.toml, the TypeScript code, and the game starting in a
/// browser without errors.
pub fn check(project: &Project, json: bool) -> Result<u8> {
    let mut passed: Vec<String> = Vec::new();
    let mut problems: Vec<serde_json::Value> = Vec::new();
    let mut wind = None;
    match fs::read_to_string(project.dir.join("z3d.toml")).map_err(|e| e.to_string()).and_then(|t| t.parse::<toml::Table>().map_err(|e| e.to_string())) {
        Ok(settings) => {
            wind = settings.get("wind").cloned();
            passed.push("z3d.toml is valid".into());
        }
        Err(e) => problems.push(json!({ "kind": "settings", "file": "z3d.toml", "message": e })),
    }
    ensure_packages(project, json)?;
    match typecheck(project) {
        Ok(()) => passed.push("the code typechecks".into()),
        Err(found) => {
            let packs = broken_packs(project, &found);
            problems.extend(found);
            problems.extend(packs.iter().map(|p| json!({ "kind": "pack", "file": "", "pack": p.name, "message": p.message })));
        }
    }
    if problems.is_empty() {
        // Start it afresh and look for errors while it loads and plays a moment.
        let (_, session) = crate::agent::fresh_paused_game_seeded(None, true)?;
        let _ = session.call("z3d.clock", Some(json!({ "action": "step", "steps": 30 })));
        let log = fs::read_to_string(project.dir.join(".z3d").join("background.log")).unwrap_or_default();
        let errors: Vec<&str> = log.lines().filter(|l| l.starts_with("browser error: ")).collect();
        // Cloth files and the wind read as the game reads them (whether or not it has cloth yet).
        let cloth_files: Vec<(String, String)> = files_in(&project.dir.join("public"))
            .into_iter()
            .filter(|f| f.file_name().is_some_and(|n| n.to_string_lossy().ends_with(".cloth.toml")))
            .map(|f| (f.strip_prefix(&project.dir).unwrap_or(&f).to_string_lossy().replace('\\', "/"), fs::read_to_string(&f).unwrap_or_else(|_| "\u{0}".into())))
            .collect();
        if !cloth_files.is_empty() || wind.is_some() {
            let sent: Vec<serde_json::Value> = cloth_files.iter().map(|(path, source)| json!({ "path": path, "source": source })).collect();
            match session.call("z3d.cloth_check", Some(json!({ "files": sent, "wind": wind }))) {
                Ok(read) => {
                    let mut bad = 0;
                    for file in read["files"].as_array().into_iter().flatten() {
                        if let Some(error) = file["error"].as_str() {
                            bad += 1;
                            problems.push(json!({ "kind": "cloth", "file": "", "message": format!("{}: {error}", file["path"].as_str().unwrap_or("?")) }));
                        }
                    }
                    // The game says so itself when it has cloth (it reads the wind as it loads).
                    match read["wind"].as_str() {
                        Some(error) if !errors.iter().any(|logged| logged.contains(error)) => problems.push(json!({ "kind": "settings", "file": "", "message": format!("z3d.toml: {error}") })),
                        Some(_) => {}
                        None if wind.is_some() => passed.push("the wind is one the game can have".into()),
                        None => {}
                    }
                    if !cloth_files.is_empty() && bad == 0 {
                        passed.push(if cloth_files.len() == 1 { "its cloth file reads".to_string() } else { format!("its {} cloth files read", cloth_files.len()) });
                    }
                }
                Err(e) => problems.push(json!({ "kind": "cloth", "file": "", "message": format!("the game's cloth files couldn't be checked: {e}") })),
            }
        }
        if errors.is_empty() {
            let backend = session.call("z3d.hello", None).ok().and_then(|h| h["backend"].as_str().map(str::to_string)).unwrap_or_else(|| "?".into());
            passed.push(format!("the game starts and plays 30 steps without errors (drawing with {backend})"));
        } else {
            for error in errors {
                problems.push(json!({ "kind": "runtime", "file": "", "message": error.trim_start_matches("browser error: ") }));
            }
        }
        let _ = session.call("z3d.clock", Some(json!({ "action": "resume" })));
    }
    if json {
        emit(json!({ "event": "check", "ok": problems.is_empty(), "passed": passed, "problems": problems }));
    } else {
        for line in &passed {
            println!("ok  {line}");
        }
        for problem in &problems {
            let place = match (problem["file"].as_str(), problem["line"].as_u64()) {
                (Some(file), Some(line)) if !file.is_empty() => format!("{file}:{line}:{}: ", problem["column"].as_u64().unwrap_or(0)),
                _ => String::new(),
            };
            eprintln!("{place}{}\n", problem["message"].as_str().unwrap_or(""));
        }
        if problems.is_empty() {
            println!("{} is in working order.", project.name);
        } else {
            println!("{} problem{} found.", problems.len(), if problems.len() == 1 { "" } else { "s" });
        }
    }
    Ok(if problems.is_empty() { 0 } else { 1 })
}

/// The game's packs with typecheck problems in their own code (src/packs/<name>/).
fn broken_packs(project: &Project, problems: &[serde_json::Value]) -> Vec<crate::packs::Broken> {
    crate::packs::broken(&project.dir, |name| {
        let own = format!("src/packs/{name}/");
        problems.iter().any(|p| p["file"].as_str().is_some_and(|f| f.starts_with(&own)))
    })
}

/// Every file under `dir`.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(files_in(&path));
            } else {
                out.push(path);
            }
        }
    }
    out
}

/// `z3d build --target web` for a three.js game: Vite's production build into dist/web,
/// checked to have none of z3d's development bridge.
pub fn build(project: &Project, json: bool) -> Result<u8> {
    ensure_packages(project, json)?;
    if let Err(problems) = typecheck(project) {
        if let Some(pack) = broken_packs(project, &problems).first() {
            return Err(pack.message.clone());
        }
        let first = problems.first().and_then(|p| p["message"].as_str()).unwrap_or("").to_string();
        return Err(format!("The code doesn't typecheck ({} problem{}; `z3d check` lists them). First: {first}", problems.len(), if problems.len() == 1 { "" } else { "s" }));
    }
    if !json {
        eprintln!("Building {} for the web (vite build)...", project.name);
    }
    let status = Command::new(npx_program())
        .args(["--no-install", "vite", "build", "--outDir", "dist/web", "--emptyOutDir"])
        .current_dir(&project.dir)
        .stdout(Stdio::from(std::io::stderr()))
        .status()
        .map_err(|e| format!("Couldn't run Vite: {e}"))?;
    if !status.success() {
        return Err("The web build failed (Vite's output is above).".into());
    }
    let out = project.dir.join("dist").join("web");
    let files = files_in(&out);
    let leaked: Vec<String> = files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "js"))
        .filter(|f| fs::read_to_string(f).is_ok_and(|t| t.contains("z3d-bridge")))
        .map(|f| f.strip_prefix(&project.dir).unwrap_or(f).display().to_string())
        .collect();
    if !leaked.is_empty() {
        return Err(format!(
            "z3d's development bridge ended up in the web build ({}): it must only be loaded under `import.meta.env.DEV` (src/z3d/game.ts does). Import nothing from src/z3d/bridge.ts in the game's own code.",
            leaked.join(", ")
        ));
    }
    let bytes: u64 = files.iter().filter_map(|f| fs::metadata(f).ok()).map(|m| m.len()).sum();
    if json {
        emit(json!({ "event": "exported", "target": "web", "engine": "threejs", "path": out, "files": files.len(), "bytes": bytes }));
    } else {
        println!("Exported {} for the web to {} ({} files, {:.1} MB; without z3d's development bridge).", project.name, out.display(), files.len(), bytes as f64 / 1_000_000.0);
        println!("Host the folder's contents on any static web host (itch.io: zip the folder; Netlify, GitHub Pages, your own server).");
        println!("Try it here first: `npx vite preview --outDir dist/web` in the game's folder.");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_typescript_errors() {
        let out = "src/game/game.ts(12,5): error TS2322: Type 'string' is not assignable to type 'number'.\n  more detail\nsrc/main.ts(3,1): error TS1005: ';' expected.\n";
        let problems = typescript_problems(out);
        assert_eq!(problems.len(), 2);
        assert_eq!(problems[0].0, "src/game/game.ts");
        assert_eq!((problems[0].1, problems[0].2), (12, 5));
        assert!(problems[0].3.contains("TS2322") && problems[0].3.contains("more detail"));
    }

    #[test]
    fn adds_the_runtime_packages_to_an_older_game() {
        let old = "{\n  \"name\": \"g\",\n  \"dependencies\": {\n    \"three\": \"0.187.0\"\n  }\n}\n";
        let new = with_runtime_packages(old).unwrap();
        assert!(new.starts_with("{\n  \"name\": \"g\""), "keeps its layout: {new}");
        let parsed: serde_json::Value = serde_json::from_str(&new).unwrap();
        for (name, version) in RUNTIME_PACKAGES {
            assert_eq!(parsed["dependencies"][name], *version);
        }
        assert_eq!(parsed["dependencies"]["three"], "0.187.0");
        assert!(with_runtime_packages(&new).is_none(), "nothing to add twice");
        let empty = with_runtime_packages("{\"dependencies\": {}}").unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&empty).is_ok());
        let template = include_str!("../../../../templates/threejs/package.json.tmpl").replace("{{name}}", "g");
        assert!(with_runtime_packages(&template).is_none(), "new games have them");
    }

    #[test]
    fn the_template_has_no_unknown_placeholders() {
        for (file, contents) in FILES.iter().chain(RUNTIME) {
            let filled = contents.replace("{{name}}", "x").replace("{{display_name}}", "X");
            assert!(!filled.contains("{{"), "{file} has a placeholder z3d doesn't fill");
        }
    }
}
