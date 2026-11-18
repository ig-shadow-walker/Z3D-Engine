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
}

/// Finds the game in or above the current folder and the engine, checks the Bevy fork,
/// and makes sure the game is linked to the engine. Shared by `run` and `build`.
pub fn prepare(json: bool) -> Result<(Project, Engine)> {
    let cwd = env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let engine = Engine::locate()?;
    if let Some(problem) = engine.fork_problem() {
        return Err(problem);
    }
    let linked = project.link(&engine)?;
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
    let profile = BuildProfile { release: options.release, target: None, extra_args: Vec::new(), env: Vec::new(), shared_library: false, final_args: Vec::new() };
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
    let manifest = project.dir.join("Cargo.toml");
    let mut command = cargo_command(engine, json)?;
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
    let show_progress = !json && io::stderr().is_terminal();
    let stderr = cargo.stderr.take().expect("stderr is piped");
    let stderr_reader = thread::spawn(move || read_cargo_stderr(stderr, show_progress));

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
    Ok(outcome)
}

/// Reads Cargo's stderr, showing one updating progress line on a terminal, and keeps
/// every line that isn't routine progress.
fn read_cargo_stderr(stderr: impl io::Read, show_progress: bool) -> Vec<String> {
    let mut kept = Vec::new();
    let mut err = io::stderr();
    for line in BufReader::new(stderr).lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim_start();
        let progress = ["Compiling", "Checking", "Building", "Fresh", "Downloading", "Downloaded",
            "Updating", "Locking", "Adding", "Blocking", "Finished", "Running"]
            .iter()
            .any(|word| trimmed.starts_with(word));
        if progress {
            if show_progress && trimmed.starts_with("Compiling") {
                let what: String = trimmed.chars().take(70).collect();
                let _ = write!(err, "\r\x1b[2K  {what}");
                let _ = err.flush();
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
            if let Some(diagnostic) = parse_diagnostic(&message["message"], from_game) {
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
    let notes = message["children"]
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
    Some(Diagnostic {
        level: level.to_string(),
        message: text,
        code: message["code"]["code"].as_str().map(str::to_string),
        file: primary.and_then(|s| s["file_name"].as_str()).map(str::to_string),
        line: primary.and_then(|s| s["line_start"].as_u64()),
        column: primary.and_then(|s| s["column_start"].as_u64()),
        notes,
        in_game,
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
        }));
        return;
    }

    for diagnostic in outcome.errors.iter().chain(&outcome.warnings) {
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
        .env("BEVY_ASSET_ROOT", &project.dir);
    if options.json {
        command.stdout(Stdio::from(io::stderr()));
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
        emit(json!({ "event": "game_started", "pid": game.id() }));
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

    Ok(report_exit(status.code(), options.json))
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
