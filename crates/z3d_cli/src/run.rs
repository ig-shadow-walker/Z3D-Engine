//! `z3d run`: build the game with the engine's pinned Rust version, report compiler
//! errors in a form that's easy to act on, then start the game.
//!
//! z3d's own messages go to stderr so the game's output is untouched. With `--json`,
//! stdout carries only z3d's events, one JSON object per line, and the game's own
//! output is sent to stderr instead.

use std::env;
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::engine::{Engine, Project, Result};

pub struct RunOptions {
    pub release: bool,
    pub json: bool,
    /// Run in the iOS Simulator instead of on this computer.
    pub ios: bool,
    /// Run on an Android phone or emulator instead of on this computer.
    pub android: bool,
    /// For iOS: the Simulator device to use, by name or UDID. For Android: `phone`,
    /// `emulator`, or a device's serial number.
    pub device: Option<String>,
    /// Run without a window (this computer only).
    pub headless: bool,
    /// Passed to the game after `--`.
    pub game_args: Vec<String>,
}

/// A compiler error or warning, reduced to what a person or an agent needs to act on it.
#[derive(Debug)]
pub struct Diagnostic {
    /// `error` or `warning`.
    pub level: String,
    pub message: String,
    /// The compiler's code for it, such as `E0308`.
    pub code: Option<String>,
    pub file: Option<String>,
    pub line: Option<u64>,
    pub column: Option<u64>,
    /// The compiler's follow-up notes, such as `help: consider borrowing here`.
    pub notes: Vec<String>,
    /// True when it's in the game's own code rather than in the engine or a library.
    pub in_game: bool,
    /// The crate it's in, when that's a pack's (`z3d_pack_<name>`).
    pub pack_crate: Option<String>,
    /// The compiler's own full text of it, with the code it's about.
    pub rendered: Option<String>,
}

/// What the build produced.
#[derive(Default)]
pub struct BuildOutcome {
    pub success: bool,
    pub executable: Option<PathBuf>,
    /// The game's shared library (`.so`), when built as one for Android.
    pub library: Option<PathBuf>,
    errors: Vec<Diagnostic>,
    warnings: Vec<Diagnostic>,
    /// Cargo's own error output, kept for failures that aren't compiler errors
    /// (a dependency that can't be resolved, for example).
    cargo_output: Vec<String>,
    /// The game's packs whose own code didn't build.
    pub broken_packs: Vec<crate::packs::Broken>,
}

/// How to build: optimised or not, and for which Rust target (`None` builds for this
/// computer).
pub struct BuildProfile {
    pub release: bool,
    pub target: Option<String>,
    /// More arguments for `cargo build`, such as `--config` overrides.
    pub extra_args: Vec<String>,
    /// Environment variables for the build, such as the oldest iOS to support.
    pub env: Vec<(String, String)>,
    /// Build the game's library (`src/lib.rs`) as a shared library, as Android loads
    /// games, instead of its program.
    pub shared_library: bool,
    /// Compiler arguments for the game's program only, not the engine or libraries (so
    /// they share compiled code with other builds), such as Windows linker settings.
    pub final_args: Vec<String>,
    /// Keep only the Bevy types the game uses registered for reflection, as exports do
    /// (`reflection.rs`; z3d.toml's `[export] reflection` can say "all").
    pub trim_reflection: bool,
}

/// Set (by `z3d playtest --exported`) to build the game the way exports are: only the Bevy
/// types it uses registered for reflection.
pub const TRIM_REFLECTION_VAR: &str = "Z3D_TRIM_REFLECTION";

/// Finds the game in or above the current folder and the engine, checks the Bevy fork,
/// and makes sure the game is linked to the engine. Shared by `run` and `build`.
pub fn prepare(json: bool) -> Result<(Project, Engine)> {
    let cwd = env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let engine = Engine::for_game(&project.dir)?;
    if let Some(problem) = engine.fork_problem() {
        return Err(problem);
    }
    // The game's packs: on this computer, and their crates in Cargo.toml (before linking,
    // which points Cargo at them).
    let packs = crate::packs::ensure_game(&project, json)?;
    let linked = project.link(&engine)?;
    if linked.changed {
        crate::packs::note_untested(&packs, json);
    }
    if linked.changed && !json {
        eprintln!(
            "Linked {} to z3d_engine {} at {}",
            project.name,
            engine.version,
            engine.root.display()
        );
    }
    Ok((project, engine))
}

/// Builds and runs the game in or above the current folder. Returns the exit code
/// z3d should exit with: the game's own, or 1 if the build failed.
pub fn run(options: &RunOptions) -> Result<u8> {
    if options.ios {
        return run_ios(options);
    }
    if options.android {
        return crate::android::run(options);
    }
    if options.device.is_some() {
        return Err("--device only applies to --target ios and --target android.".into());
    }
    let (project, engine) = prepare(options.json)?;
    // Development features: changed scene files and other assets reload while the game
    // runs, and z3d's other commands can look into it (the engine's `dev` feature).
    let live_reload = vec!["--features".to_string(), "z3d_engine/dev".to_string()];
    let profile = BuildProfile {
        release: options.release,
        target: None,
        extra_args: live_reload,
        env: Vec::new(),
        shared_library: false,
        final_args: Vec::new(),
        trim_reflection: env::var_os(TRIM_REFLECTION_VAR).is_some(),
    };
    let outcome = build(&project, &engine, &profile, options.json)?;
    report_build(&outcome, options.json);
    if !outcome.success {
        return Ok(1);
    }
    let executable = outcome.executable.ok_or_else(|| {
        format!("The build finished, but Cargo didn't report a program for {}.", project.name)
    })?;
    launch(&project, &executable, options)
}

/// Cargo from z3d's own Rust (the engine's pinned version), installing it the first time.
pub fn cargo_command(engine: &Engine, json: bool) -> Result<Command> {
    let rust = crate::rust::PrivateRust::new(engine)?;
    rust.ensure(json)?;
    // This computer's linker and libraries, which every build uses for its build scripts
    // at least (see host.rs).
    crate::host::ensure(engine, false, json)?;
    let mut command = rust.command("cargo");
    command.envs(crate::host::cargo_env(engine)?);
    // The shared build cache, so libraries compiled for one game serve every game.
    command.envs(crate::cache::cargo_env(engine, json));
    Ok(command)
}

/// Installs the Rust targets a build needs into z3d's own Rust.
pub fn ensure_rust_targets(engine: &Engine, triples: &[&str], json: bool) -> Result<()> {
    crate::rust::PrivateRust::new(engine)?.ensure_targets(triples, json)
}

/// Builds the game with Cargo, collecting compiler errors and the program it produced.
pub fn build(project: &Project, engine: &Engine, profile: &BuildProfile, json: bool) -> Result<BuildOutcome> {
    // The game compiles z3d.toml in; a mistake there is clearer before the build.
    let settings = crate::settings::Settings::read(project)?;
    // Only the physics engine z3d.toml picks is built in (with its source, for engines built
    // from C++).
    crate::physics::sync_cargo_features(project, &settings, json)?;
    let physics_source = match &settings.physics {
        Some(physics) => crate::physics::ensure_source(engine, physics, json)?,
        None => None,
    };
    let manifest = project.dir.join("Cargo.toml");
    let mut command = cargo_command(engine, json)?;
    if let Some((var, dir)) = physics_source {
        command.env(var, dir);
    }
    // Game controllers: SDL's controller code, built with the game (Android's come through
    // its activity instead).
    if !profile.target.as_deref().is_some_and(|t| t.contains("android") || t.contains("wasm32")) {
        let (var, dir) = crate::input::ensure_sdl(engine, json)?;
        command.env(var, dir);
    }
    // Navigation: Recast, built with games that have [navigation].
    if settings.navigation.is_some() {
        let (var, dir) = crate::input::ensure_recast(engine, json)?;
        command.env(var, dir);
    }
    if let Some(target) = &profile.target {
        ensure_rust_targets(engine, &[target], json)?;
    }
    if profile.shared_library {
        command.args(["rustc", "--lib", "--crate-type", "cdylib"]);
    } else if !profile.final_args.is_empty() {
        command.args(["rustc", "--bin", &project.name]);
    } else {
        command.arg("build");
    }
    command
        .args(["--message-format=json", "--manifest-path"])
        .arg(&manifest)
        .current_dir(&project.dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if profile.release {
        command.arg("--release");
    }
    if let Some(target) = &profile.target {
        command.args(["--target", target]);
    }
    command.args(&profile.extra_args);
    if !profile.final_args.is_empty() {
        command.arg("--").args(&profile.final_args);
    }
    command.envs(profile.env.iter().map(|(key, value)| (key, value)));
    if profile.trim_reflection {
        let flags = crate::reflection::rustflags(project, &settings);
        if !flags.is_empty() {
            let (var, value) = with_rustflags(&profile.env, profile.target.as_deref(), &flags);
            command.env(var, value);
        }
    }
    // Compiled libraries go in the build folder every game shares (see build_folder.rs).
    let shared_dir = crate::build_folder::shared_build_dir(project, json);
    if let Some(dir) = &shared_dir {
        command.env("CARGO_BUILD_BUILD_DIR", dir);
    }
    let started = std::time::SystemTime::now();
    let mut usage = crate::build_folder::Usage::default();
    let mut cargo = command.spawn().map_err(|e| format!("Couldn't start Cargo: {e}"))?;

    // Cargo's progress and its own errors arrive on stderr; read them on a second thread
    // so neither pipe can fill up and stall the build.
    let progress = if json {
        Progress::Events
    } else if io::stderr().is_terminal() {
        Progress::Line
    } else {
        Progress::Every10Seconds
    };
    let stderr = cargo.stderr.take().expect("stderr is piped");
    let stderr_reader = thread::spawn(move || read_cargo_stderr(stderr, progress));

    let game_manifest = manifest.canonicalize().unwrap_or(manifest);
    let mut outcome = BuildOutcome::default();
    let stdout = cargo.stdout.take().expect("stdout is piped");
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        apply_message(&message, &game_manifest, &project.name, &mut outcome);
        if let Some(dir) = &shared_dir {
            usage.note(&message, dir);
        }
    }

    let status = cargo.wait().map_err(|e| format!("Cargo stopped unexpectedly: {e}"))?;
    // Marks what this build used and keeps the shared folder within its size limit.
    if let Some(dir) = &shared_dir {
        crate::build_folder::after_build(dir, &usage, started, json);
    }
    outcome.cargo_output = stderr_reader.join().unwrap_or_default();
    outcome.success = status.success();
    if !outcome.success {
        let crates: Vec<&str> = outcome.errors.iter().filter_map(|e| e.pack_crate.as_deref()).collect();
        outcome.broken_packs = crate::packs::broken(&project.dir, |name| crates.contains(&crate::packs::crate_name(name).as_str()));
    }
    Ok(outcome)
}

/// How a build shows that it's going.
#[derive(Clone, Copy, PartialEq)]
enum Progress {
    /// One updating line, on a terminal.
    Line,
    /// A plain line every 10 seconds, when the output goes to a file or another program, so a
    /// long build doesn't look like one that's stuck.
    Every10Seconds,
    /// A `build_progress` event every 10 seconds (`--json`).
    Events,
}

/// Reads Cargo's stderr, showing progress as `progress` says, and keeps every line that
/// isn't routine progress.
fn read_cargo_stderr(stderr: impl io::Read, progress: Progress) -> Vec<String> {
    let show_progress = progress == Progress::Line;
    let mut kept = Vec::new();
    let mut err = io::stderr();
    let mut compiled = 0u32;
    let mut last_report = std::time::Instant::now();
    for line in BufReader::new(stderr).lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim_start();
        let routine = ["Compiling", "Checking", "Building", "Fresh", "Downloading", "Downloaded",
            "Updating", "Locking", "Adding", "Blocking", "Finished", "Running"]
            .iter()
            .any(|word| trimmed.starts_with(word));
        if routine {
            if trimmed.starts_with("Compiling") {
                compiled += 1;
            }
            if show_progress && trimmed.starts_with("Compiling") {
                let what: String = trimmed.chars().take(70).collect();
                let _ = write!(err, "\r\x1b[2K  {what}");
                let _ = err.flush();
            } else if !show_progress && trimmed.starts_with("Compiling") && last_report.elapsed() >= std::time::Duration::from_secs(10) {
                last_report = std::time::Instant::now();
                let now: String = trimmed.split_whitespace().nth(1).unwrap_or("").chars().take(40).collect();
                if progress == Progress::Events {
                    emit(json!({ "event": "build_progress", "compiled": compiled, "now": now }));
                } else {
                    let _ = writeln!(err, "  still building: {compiled} libraries compiled so far (now {now})");
                }
            }
        } else {
            kept.push(line);
        }
    }
    if show_progress {
        let _ = write!(err, "\r\x1b[2K");
        let _ = err.flush();
    }
    kept
}

/// Folds one of Cargo's JSON messages into the build outcome.
fn apply_message(message: &Value, game_manifest: &Path, game_name: &str, outcome: &mut BuildOutcome) {
    let from_game = message["manifest_path"]
        .as_str()
        .map(|path| Path::new(path).canonicalize().unwrap_or_else(|_| PathBuf::from(path)))
        .is_some_and(|path| path == game_manifest);
    match message["reason"].as_str() {
        Some("compiler-message") => {
            if let Some(mut diagnostic) = parse_diagnostic(&message["message"], from_game) {
                diagnostic.pack_crate = message["target"]["name"].as_str().filter(|n| n.starts_with("z3d_pack_")).map(str::to_string);
                match diagnostic.level.as_str() {
                    "error" => outcome.errors.push(diagnostic),
                    // Warnings from the engine and libraries aren't the game's to fix.
                    "warning" if diagnostic.in_game => outcome.warnings.push(diagnostic),
                    _ => {}
                }
            }
        }
        Some("compiler-artifact") if from_game => {
            let library = message["filenames"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f.as_str())
                .find(|f| f.ends_with(".so"));
            if let Some(library) = library {
                outcome.library = Some(PathBuf::from(library));
            }
            let is_bin = message["target"]["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k == "bin"));
            if let (true, Some(exe)) = (is_bin, message["executable"].as_str()) {
                // Prefer the program named after the game if there are several.
                if outcome.executable.is_none() || message["target"]["name"] == game_name {
                    outcome.executable = Some(PathBuf::from(exe));
                }
            }
        }
        _ => {}
    }
}

/// Turns one of rustc's JSON diagnostics into a [`Diagnostic`]. Skips the compiler's
/// summary lines ("aborting due to 2 previous errors", "3 warnings emitted").
pub fn parse_diagnostic(message: &Value, in_game: bool) -> Option<Diagnostic> {
    let level = message["level"].as_str()?;
    let text = message["message"].as_str()?.to_string();
    let spans = message["spans"].as_array().cloned().unwrap_or_default();
    let is_summary = spans.is_empty()
        && (text.starts_with("aborting due to")
            || text.ends_with("warnings emitted")
            || text.ends_with("warning emitted"));
    if is_summary {
        return None;
    }
    let primary = spans.iter().find(|span| span["is_primary"] == true);
    // What the compiler says at each place: `expected `bool`, found `f32``. The primary
    // place's first, then the others with where they are.
    let mut labels: Vec<String> = Vec::new();
    for span in primary.into_iter().chain(spans.iter().filter(|s| s["is_primary"] != true)) {
        let Some(label) = span["label"].as_str().filter(|l| !l.is_empty()) else { continue };
        if span["is_primary"] == true {
            labels.push(format!("here: {label}"));
        } else if let (Some(file), Some(line)) = (span["file_name"].as_str(), span["line_start"].as_u64()) {
            labels.push(format!("{file}:{line}: {label}"));
        }
    }
    let notes: Vec<String> = message["children"]
        .as_array()
        .map(|children| {
            children
                .iter()
                .filter_map(|child| {
                    let level = child["level"].as_str()?;
                    let text = child["message"].as_str()?;
                    let suggestion = child["spans"]
                        .as_array()
                        .and_then(|spans| spans.iter().find_map(|s| s["suggested_replacement"].as_str()))
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(": `{}`", s.trim()))
                        .unwrap_or_default();
                    Some(format!("{level}: {text}{suggestion}"))
                })
                .collect()
        })
        .unwrap_or_default();
    labels.extend(notes);
    let notes = labels;
    Some(Diagnostic {
        level: level.to_string(),
        message: text,
        code: message["code"]["code"].as_str().map(str::to_string),
        file: primary.and_then(|s| s["file_name"].as_str()).map(str::to_string),
        line: primary.and_then(|s| s["line_start"].as_u64()),
        column: primary.and_then(|s| s["column_start"].as_u64()),
        notes,
        in_game,
        pack_crate: None,
        rendered: message["rendered"].as_str().map(str::to_string),
    })
}

pub fn report_build(outcome: &BuildOutcome, json: bool) {
    // Cargo's own errors only matter when there's no compiler error explaining the failure.
    let cargo_errors: Vec<&String> = if !outcome.success && outcome.errors.is_empty() {
        outcome.cargo_output.iter().collect()
    } else {
        Vec::new()
    };

    if json {
        emit(json!({
            "event": "build_finished",
            "success": outcome.success,
            "errors": outcome.errors.iter().map(diagnostic_json).collect::<Vec<_>>(),
            "warnings": outcome.warnings.iter().map(diagnostic_json).collect::<Vec<_>>(),
            "cargo_errors": cargo_errors,
            "broken_packs": outcome.broken_packs,
        }));
        return;
    }

    // A pack's own errors aren't the game maker's to fix: the first says enough, unless it's
    // the pack's maker who's looking (`z3d pack check`).
    let brief = !outcome.broken_packs.is_empty() && !crate::packs::checking();
    let mut shown: Vec<&str> = Vec::new();
    for diagnostic in outcome.errors.iter().chain(&outcome.warnings) {
        if brief && let Some(krate) = &diagnostic.pack_crate {
            if shown.contains(&krate.as_str()) {
                continue;
            }
            shown.push(krate);
        }
        eprintln!("{}", format_diagnostic(diagnostic));
    }
    for line in &cargo_errors {
        eprintln!("{line}");
    }
    let count = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    if outcome.success {
        if !outcome.warnings.is_empty() {
            eprintln!("Built with {}.", count(outcome.warnings.len(), "warning"));
        }
    } else if outcome.errors.is_empty() {
        eprintln!("Build failed (Cargo's output is above).");
    } else {
        eprintln!(
            "Build failed: {}, {}.",
            count(outcome.errors.len(), "error"),
            count(outcome.warnings.len(), "warning")
        );
    }
    if brief {
        for pack in &outcome.broken_packs {
            eprintln!("{}", pack.message);
        }
    }
}

/// `error[E0308]: mismatched types`, then `  --> src/main.rs:12:18` and the notes.
pub fn format_diagnostic(d: &Diagnostic) -> String {
    let code = d.code.as_ref().map(|c| format!("[{c}]")).unwrap_or_default();
    let mut text = format!("{}{code}: {}", d.level, d.message);
    if let (Some(file), Some(line), Some(column)) = (&d.file, d.line, d.column) {
        text.push_str(&format!("\n  --> {file}:{line}:{column}"));
    }
    for note in &d.notes {
        text.push_str(&format!("\n  = {note}"));
    }
    text.push('\n');
    text
}

fn diagnostic_json(d: &Diagnostic) -> Value {
    json!({
        "level": d.level,
        "message": d.message,
        "code": d.code,
        "file": d.file,
        "line": d.line,
        "column": d.column,
        "notes": d.notes,
        "in_game": d.in_game,
        "rendered": d.rendered,
    })
}

/// Prints one JSON event as a line on stdout.
pub fn emit(event: Value) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{event}");
    let _ = out.flush();
}

/// How long the game gets to close by itself after Ctrl+C before z3d stops it.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

fn launch(project: &Project, executable: &Path, options: &RunOptions) -> Result<u8> {
    let mut command = Command::new(executable);
    command
        .args(&options.game_args)
        .current_dir(&project.dir)
        // Bevy loads assets relative to this folder, so the game finds `assets/`.
        .env("BEVY_ASSET_ROOT", &project.dir)
        // What players would keep (their own bindings, save games) stays in the project
        // while it's being made (playtests run twice set their own, empty one).
        .env("Z3D_DATA_DIR", std::env::var_os("Z3D_DATA_DIR").map_or_else(|| project.dir.join(".z3d").join("data"), std::path::PathBuf::from));
    // On a Windows PC, where NVIDIA's GPU library for PhysX is, so a PhysX game can run physics
    // on an NVIDIA graphics card (exported games have the library next to them instead).
    if cfg!(windows)
        && std::env::var_os("Z3D_PHYSX_GPU_DLL").is_none()
        && let Some(library) = crate::physics::physx_gpu_library()
    {
        command.env("Z3D_PHYSX_GPU_DLL", library);
    }
    // The port the game answers z3d's other commands on.
    let port = crate::agent::Session::free_port()?;
    command.env(crate::agent::PORT_VAR, port.to_string());
    if options.headless {
        command.env(crate::agent::HEADLESS_VAR, "1");
    }
    if options.json {
        // The game's own output goes to stderr, keeping stdout for z3d's events, which
        // include the game's scene events (see `forward_game_output`).
        command.stdout(Stdio::from(io::stderr())).stderr(Stdio::piped()).env(GAME_EVENTS_VAR, "1");
    }

    // Ctrl+C reaches the game directly from the terminal. z3d keeps running so it can
    // report how the game ended, and stops the game itself if it doesn't close in time.
    let interrupts = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&interrupts);
    let _ = ctrlc::set_handler(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    let mut game = command
        .spawn()
        .map_err(|e| format!("Couldn't start {}: {e}", executable.display()))?;
    if options.json {
        emit(json!({ "event": "game_started", "pid": game.id(), "port": port, "headless": options.headless }));
    }
    let forwarder = game.stderr.take().map(|stderr| thread::spawn(move || forward_game_output(stderr)));
    let session = crate::agent::Session {
        pid: game.id(),
        port,
        headless: options.headless,
        background: std::env::var_os(crate::agent::BACKGROUND_VAR).is_some(),
        started: crate::agent::now(),
        program: Some(executable.to_path_buf()),
        engine: None,
    };
    if let Err(e) = session.save(&project.dir) {
        eprintln!("{e}");
    }

    let mut first_interrupt: Option<Instant> = None;
    let status = loop {
        if let Some(status) = game.try_wait().map_err(|e| format!("Lost track of the game: {e}"))? {
            break status;
        }
        let count = interrupts.load(Ordering::SeqCst);
        if count > 0 {
            let since = *first_interrupt.get_or_insert_with(Instant::now);
            if count > 1 || since.elapsed() > SHUTDOWN_GRACE {
                let _ = game.kill();
            }
        }
        thread::sleep(Duration::from_millis(50));
    };
    session.remove(&project.dir);
    if let Some(forwarder) = forwarder {
        let _ = forwarder.join();
    }

    Ok(report_exit(status.code(), options.json))
}

/// Asks the game for its scene events (see `z3d_engine::scene::report`).
const GAME_EVENTS_VAR: &str = "Z3D_EVENTS";
/// What the game's event lines start with.
const GAME_EVENT_MARKER: &str = "z3d:event:";

/// Passes the game's stderr on, turning its event lines into z3d events: `scene_loaded`
/// when a scene file loads (also after a change), `scene_error` with the file, line,
/// column, message and help when one can't. File paths are made relative to the game's
/// folder (`assets/scenes/main.bsn`), like compile errors.
fn forward_game_output(stderr: impl io::Read) {
    for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
        if let Some(event) = line.strip_prefix(GAME_EVENT_MARKER).and_then(|json| serde_json::from_str::<Value>(json).ok()) {
            let mut event = event;
            if let Some(file) = event["file"].as_str() {
                event["file"] = json!(format!("assets/{file}"));
            }
            emit(event);
            continue;
        }
        eprintln!("{line}");
    }
}

/// Reports how the game ended and returns the exit code z3d passes on: the game's own,
/// or 1 when it was stopped or crashed.
pub fn report_exit(code: Option<i32>, json: bool) -> u8 {
    if json {
        emit(json!({ "event": "game_exited", "code": code }));
    } else if let Some(code) = code.filter(|&c| c != 0) {
        eprintln!("The game exited with code {code}.");
    } else if code.is_none() {
        eprintln!("The game was stopped.");
    }
    code.and_then(|c| u8::try_from(c).ok()).unwrap_or(1)
}

/// `z3d run --target ios`: builds the game for the Simulator, installs it on a Simulator
/// device and runs it there, showing its output.
fn run_ios(options: &RunOptions) -> Result<u8> {
    use crate::export::ios;
    use crate::simulator;

    ios::require_mac()?;
    let (project, engine) = prepare(options.json)?;
    let target = &ios::SIMULATOR;
    let info = ios::check_ready(&project, &engine, target, options.json)?;
    // Pick the device before building, so a wrong --device fails fast.
    let device = simulator::choose(&simulator::available()?, options.device.as_deref())?;
    let profile = BuildProfile {
        release: options.release,
        target: Some(target.triple.to_string()),
        extra_args: Vec::new(),
        env: ios::build_env(&ios::min_ios(&engine)?),
        shared_library: false,
        final_args: Vec::new(),
        trim_reflection: env::var_os(TRIM_REFLECTION_VAR).is_some(),
    };
    let Some(program) = ios::build_program(&project, &engine, &profile, options.json)? else {
        return Ok(1);
    };
    // The app goes next to the program in Cargo's build folder; dist/ is for exports.
    let out_dir = program.parent().unwrap_or(&project.dir).to_path_buf();
    let app = ios::bundle(&project, &info, target, &ios::min_ios(&engine)?, &program, &out_dir, true)?;
    crate::export::macos::sign(&app)?;

    if !options.json {
        eprintln!("Starting {} on the {} Simulator ({})...", info.display_name, device.name, device.runtime);
    }
    simulator::boot(&device)?;
    if !options.json {
        simulator::show(&device);
    }
    simulator::install(&device, &app)?;
    let ended = simulator::launch(&device, &info.bundle_id, &info.executable, &options.game_args, options.json)?;
    if ended.crashed() {
        if options.json {
            emit(json!({ "event": "game_crashed", "crash_report": ended.crash_report }));
        } else {
            match &ended.crash_report {
                Some(report) => eprintln!("The game crashed. Crash report: {}", report.display()),
                None => eprintln!("The game crashed."),
            }
        }
    }
    if ended.stopped && !options.json {
        eprintln!("Stopped the game.");
        return Ok(1);
    }
    Ok(report_exit(ended.code, options.json))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error_json() -> Value {
        json!({
            "level": "error",
            "message": "mismatched types",
            "code": { "code": "E0308" },
            "spans": [
                { "file_name": "src/main.rs", "line_start": 12, "column_start": 18, "is_primary": true }
            ],
            "children": [
                { "level": "help", "message": "try using a conversion method",
                  "spans": [ { "suggested_replacement": ".to_string()" } ] },
                { "level": "note", "message": "expected `u32`, found `&str`", "spans": [] }
            ]
        })
    }

    #[test]
    fn reads_an_error_with_location_code_and_notes() {
        let d = parse_diagnostic(&error_json(), true).unwrap();
        assert_eq!(d.level, "error");
        assert_eq!(d.code.as_deref(), Some("E0308"));
        assert_eq!((d.file.as_deref(), d.line, d.column), (Some("src/main.rs"), Some(12), Some(18)));
        assert_eq!(d.notes, ["help: try using a conversion method: `.to_string()`", "note: expected `u32`, found `&str`"]);
        assert_eq!(
            format_diagnostic(&d),
            "error[E0308]: mismatched types\n  --> src/main.rs:12:18\n  = help: try using a conversion method: `.to_string()`\n  = note: expected `u32`, found `&str`\n"
        );
    }

    #[test]
    fn skips_compiler_summaries() {
        for text in ["aborting due to 2 previous errors", "3 warnings emitted", "1 warning emitted"] {
            let summary = json!({ "level": "error", "message": text, "spans": [], "children": [] });
            assert!(parse_diagnostic(&summary, true).is_none(), "{text}");
        }
    }

    #[test]
    fn keeps_only_the_games_own_warnings() {
        let game = Path::new("/games/demo/Cargo.toml");
        let warning = |manifest: &str| json!({
            "reason": "compiler-message",
            "manifest_path": manifest,
            "message": { "level": "warning", "message": "unused variable: `x`", "spans": [], "children": [] }
        });
        let mut outcome = BuildOutcome::default();
        apply_message(&warning("/games/demo/Cargo.toml"), game, "demo", &mut outcome);
        apply_message(&warning("/engine/crates/z3d_engine/Cargo.toml"), game, "demo", &mut outcome);
        assert_eq!(outcome.warnings.len(), 1);
    }

    #[test]
    fn finds_the_games_program() {
        let game = Path::new("/games/demo/Cargo.toml");
        let artifact = |manifest: &str, kind: &str, exe: Option<&str>| json!({
            "reason": "compiler-artifact",
            "manifest_path": manifest,
            "target": { "name": "demo", "kind": [kind] },
            "executable": exe
        });
        let mut outcome = BuildOutcome::default();
        apply_message(&artifact("/engine/Cargo.toml", "bin", Some("/target/debug/other")), game, "demo", &mut outcome);
        apply_message(&artifact("/games/demo/Cargo.toml", "lib", None), game, "demo", &mut outcome);
        assert!(outcome.executable.is_none());
        apply_message(&artifact("/games/demo/Cargo.toml", "bin", Some("/target/debug/demo")), game, "demo", &mut outcome);
        assert_eq!(outcome.executable, Some(PathBuf::from("/target/debug/demo")));
    }
}

/// The rustflags variable a build already uses (its profile's, or the environment's), with
/// `flags` added: `CARGO_ENCODED_RUSTFLAGS` when set (Windows builds), else the target's own
/// (`CARGO_TARGET_<TRIPLE>_RUSTFLAGS`, as Android's), else `CARGO_ENCODED_RUSTFLAGS` with
/// `RUSTFLAGS` in it. Cargo reads only one of them, so they're added to, not replaced.
fn with_rustflags(profile_env: &[(String, String)], target: Option<&str>, flags: &[String]) -> (String, String) {
    let current = |name: &str| profile_env.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.clone()).or_else(|| env::var(name).ok());
    if let Some(encoded) = current("CARGO_ENCODED_RUSTFLAGS") {
        let mut parts: Vec<String> = encoded.split('\u{1f}').filter(|p| !p.is_empty()).map(str::to_string).collect();
        parts.extend(flags.iter().cloned());
        return ("CARGO_ENCODED_RUSTFLAGS".into(), parts.join("\u{1f}"));
    }
    if let Some(target) = target {
        let name = format!("CARGO_TARGET_{}_RUSTFLAGS", target.to_uppercase().replace(['-', '.'], "_"));
        let mut value = current(&name).unwrap_or_default();
        for flag in flags {
            if !value.is_empty() {
                value.push(' ');
            }
            value.push_str(flag);
        }
        return (name, value);
    }
    let mut parts: Vec<String> = current("RUSTFLAGS").map(|r| r.split_whitespace().map(str::to_string).collect()).unwrap_or_default();
    parts.extend(flags.iter().cloned());
    ("CARGO_ENCODED_RUSTFLAGS".into(), parts.join("\u{1f}"))
}
