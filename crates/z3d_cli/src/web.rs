//! Z3D games exported to the web (`z3d build --target web`): the game compiled to WebAssembly
//! (wasm32-unknown-unknown), joined to the browser by wasm-bindgen, drawn with WebGPU, with a
//! page that starts it and the game's assets beside it, in dist/web. Any static web host
//! serves it.
//!
//! What the export can't build is refused before building: Jolt and PhysX (C++), and
//! navigation (Recast, C++). Saves and players' settings last for the browser session only.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::json;

use crate::engine::{Engine, Project, Result};
use crate::export::{OptimisationFlags, copy_dir, release_profile, size_on_disk};
use crate::run::{self, BuildProfile, emit};

const TARGET: &str = "wasm32-unknown-unknown";

/// The page that starts the game: a canvas filling the window, and the game's script.
const PAGE: &str = r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
    <title>{{title}}</title>
    <link rel="icon" href="data:," />
    <style>
      html, body { margin: 0; height: 100%; overflow: hidden; background: #000; }
      #z3d { display: block; width: 100%; height: 100%; outline: none; }
      #note { position: fixed; inset: 0; display: grid; place-items: center; color: #ccc; font: 16px system-ui, sans-serif; text-align: center; padding: 24px; }
    </style>
  </head>
  <body>
    <canvas id="z3d" tabindex="0"></canvas>
    <div id="note">Loading…</div>
    <script type="module">
      // Browsers hold sound back until the player's first input: start every sound context then.
      const contexts = [];
      const Original = window.AudioContext;
      if (Original) {
        window.AudioContext = class extends Original {
          constructor(...options) {
            super(...options);
            contexts.push(this);
          }
        };
      }
      const resume = () => contexts.forEach((c) => c.state !== "running" && c.resume());
      for (const event of ["pointerdown", "keydown", "touchend", "gamepadconnected"]) addEventListener(event, resume);
      const note = document.getElementById("note");
      if (!navigator.gpu) {
        note.textContent = "This game needs WebGPU: a recent Chrome, Edge or Safari, or Firefox with WebGPU on.";
      } else {
        import("./game.js")
          .then((game) => game.default())
          .catch((error) => {
            // Bevy hands the page back to the browser by throwing this: the game is running.
            if (!String(error).includes("Using exceptions for control flow")) {
              note.textContent = "The game couldn't start: " + error;
              throw error;
            }
          });
        const started = setInterval(() => {
          if (document.getElementById("z3d").width > 300) {
            note.remove();
            clearInterval(started);
          }
        }, 100);
      }
    </script>
  </body>
</html>
"#;

/// Where z3d keeps wasm-bindgen's tool, one folder per version.
fn bindgen_dir(version: &str) -> Result<PathBuf> {
    Ok(crate::download::z3d_home()?.join("web").join(format!("wasm-bindgen-{version}")))
}

fn bindgen_program(version: &str) -> Result<PathBuf> {
    let name = if cfg!(windows) { "wasm-bindgen.exe" } else { "wasm-bindgen" };
    Ok(bindgen_dir(version)?.join("bin").join(name))
}

/// Whether some version of wasm-bindgen's tool is installed in z3d's tools.
pub fn bindgen_installed() -> bool {
    crate::download::z3d_home()
        .ok()
        .and_then(|home| fs::read_dir(home.join("web")).ok())
        .is_some_and(|entries| entries.flatten().any(|e| e.file_name().to_string_lossy().starts_with("wasm-bindgen-")))
}

/// The wasm-bindgen version the game's Cargo.lock has: its tool must be the same version.
fn bindgen_version(project: &Project) -> Result<String> {
    let lock = fs::read_to_string(project.dir.join("Cargo.lock")).map_err(|e| format!("Couldn't read Cargo.lock: {e}"))?;
    let mut lines = lock.lines();
    while let Some(line) = lines.next() {
        if line.trim() == "name = \"wasm-bindgen\"" {
            if let Some(version) = lines.next().and_then(|l| l.trim().strip_prefix("version = \"")).map(|v| v.trim_end_matches('"')) {
                return Ok(version.to_string());
            }
        }
    }
    Err("The build used no wasm-bindgen (Cargo.lock doesn't list it), so it can't run in a browser.".into())
}

/// wasm-bindgen's tool at `version`, built with z3d's Rust the first time.
fn ensure_bindgen(engine: &Engine, version: &str, json: bool) -> Result<PathBuf> {
    let program = bindgen_program(version)?;
    if program.is_file() {
        return Ok(program);
    }
    if !json {
        eprintln!("Building wasm-bindgen {version} for web exports (once, a few minutes)...");
    }
    let mut command = run::cargo_command(engine, json)?;
    let status = command
        .args(["install", "wasm-bindgen-cli", "--version", &format!("={version}"), "--locked", "--root"])
        .arg(bindgen_dir(version)?)
        .stdout(Stdio::from(std::io::stderr()))
        .status()
        .map_err(|e| format!("Couldn't run cargo install: {e}"))?;
    if !status.success() || !program.is_file() {
        return Err(format!("Building wasm-bindgen {version} failed (Cargo's output is above)."));
    }
    Ok(program)
}

/// What a browser can't run, said before building.
fn check_web_settings(settings: &crate::settings::Settings) -> Result<()> {
    if let Some(physics) = &settings.physics {
        if matches!(physics.engine, crate::physics::PhysicsEngine::Jolt | crate::physics::PhysicsEngine::Physx) {
            return Err(format!(
                "{} is C++, which Z3D's web export doesn't build: a web build needs a game without [physics] (or a 2D game, on Rapier). For 3D physics on the web, three.js games have Jolt built in.",
                physics.engine.name()
            ));
        }
    }
    if settings.navigation.is_some() {
        return Err("Navigation (Recast) is C++ and doesn't run in web browsers yet: a web build needs a game without [navigation].".into());
    }
    Ok(())
}

/// The size of a file compressed as a web server would send it (gzip).
fn gzipped_size(path: &Path) -> u64 {
    let Ok(data) = fs::read(path) else { return 0 };
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    if encoder.write_all(&data).is_err() {
        return 0;
    }
    encoder.finish().map_or(0, |out| out.len() as u64)
}

/// `z3d build --target web` for a Z3D game.
pub fn export(flags: OptimisationFlags, json: bool) -> Result<u8> {
    let (project, engine) = run::prepare(json)?;
    let settings = crate::settings::Settings::read(&project)?;
    check_web_settings(&settings)?;
    let info = crate::export::AppInfo::read(&project)?;
    let optimisations = flags.resolve(release_profile(&project)?.as_ref());
    if !json {
        eprintln!("Optimisations: {}", optimisations.summary());
        eprintln!("Building {} for the web (WebAssembly)...", info.display_name);
    }
    let profile = BuildProfile {
        release: true,
        target: Some(TARGET.into()),
        extra_args: flags.cargo_args(),
        // getrandom's browser backend (Bevy and its libraries draw random numbers through it).
        env: vec![("CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS".into(), "--cfg getrandom_backend=\"wasm_js\"".into())],
        shared_library: false,
        final_args: Vec::new(),
        trim_reflection: true,
    };
    let outcome = run::build(&project, &engine, &profile, json)?;
    run::report_build(&outcome, json);
    if !outcome.success {
        return Ok(1);
    }
    let program = outcome.executable.clone().ok_or_else(|| format!("The build finished, but Cargo didn't report a program for {}.", project.name))?;
    let bindgen = ensure_bindgen(&engine, &bindgen_version(&project)?, json)?;

    let out = project.dir.join("dist").join("web");
    if out.exists() {
        fs::remove_dir_all(&out).map_err(|e| format!("Couldn't replace {}: {e}", out.display()))?;
    }
    fs::create_dir_all(&out).map_err(|e| format!("Couldn't create {}: {e}", out.display()))?;
    let status = std::process::Command::new(&bindgen)
        .args(["--target", "web", "--no-typescript", "--out-name", "game", "--out-dir"])
        .arg(&out)
        .arg(&program)
        .stdout(Stdio::from(std::io::stderr()))
        .status()
        .map_err(|e| format!("Couldn't run wasm-bindgen: {e}"))?;
    if !status.success() {
        return Err("wasm-bindgen couldn't join the game to the browser (its output is above).".into());
    }
    let title = info.display_name.replace('<', "&lt;").replace('>', "&gt;");
    fs::write(out.join("index.html"), PAGE.replace("{{title}}", &title)).map_err(|e| format!("Couldn't write index.html: {e}"))?;
    let assets = project.dir.join("assets");
    if assets.is_dir() {
        copy_dir(&assets, &out.join("assets"))?;
    }

    let wasm = out.join("game_bg.wasm");
    let wasm_size = fs::metadata(&wasm).map_or(0, |m| m.len());
    let wasm_gzipped = gzipped_size(&wasm);
    let total = size_on_disk(&out);
    if json {
        emit(json!({
            "event": "export_finished",
            "target": "web",
            "folder": out,
            "size_bytes": total,
            "wasm_bytes": wasm_size,
            "wasm_gzip_bytes": wasm_gzipped,
            "optimisations": optimisations.to_json(),
        }));
    } else {
        eprintln!(
            "Built {} ({:.1} MB in all; the game itself {:.1} MB, {:.1} MB as a web server sends it compressed).",
            out.display(),
            total as f64 / 1_048_576.0,
            wasm_size as f64 / 1_048_576.0,
            wasm_gzipped as f64 / 1_048_576.0
        );
        eprintln!("It needs WebGPU: recent Chrome, Edge and Safari have it; Firefox where it's turned on.");
        eprintln!("Host the folder's contents on any static web host that serves .wasm as application/wasm (itch.io: zip the folder; Netlify, GitHub Pages, your own server).");
        eprintln!("Try it here first: `python3 -m http.server -d dist/web 8000`, then open http://localhost:8000.");
    }
    Ok(0)
}
