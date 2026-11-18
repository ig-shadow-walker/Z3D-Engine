//! End-to-end tests for `z3d run`, against the real `z3d` binary and real projects.
//!
//! The tests that build a project are slow the first time (they compile the engine), so
//! they're ignored by default: `cargo test -p z3d_cli -- --ignored`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;

fn z3d(args: &[&str], cwd: &Path) -> Output {
    // Share the workspace's build cache so the engine isn't compiled from scratch.
    let workspace_target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    Command::new(env!("CARGO_BIN_EXE_z3d"))
        .args(args)
        .current_dir(cwd)
        .env("CARGO_TARGET_DIR", workspace_target)
        .env_remove("Z3D_ENGINE_DIR")
        .env_remove("Z3D_BEVY_DIR")
        .output()
        .expect("z3d should start")
}

fn scratch_dir(test: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "z3d-run-{test}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A new project named `name` whose `src/main.rs` is replaced with `main_rs`.
///
/// Each test needs its own project name: the tests share one build folder, and Cargo
/// tells projects in a shared build folder apart by name and version, not by location.
fn project_with(name: &str, main_rs: &str) -> (PathBuf, PathBuf) {
    let dir = scratch_dir(name);
    let created = z3d(&["new", name], &dir);
    assert!(created.status.success(), "z3d new failed: {}", text(&created.stderr));
    let game = dir.join(name);
    fs::write(game.join("src/main.rs"), main_rs).unwrap();
    (dir, game)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// z3d's JSON events from stdout. Every line must be JSON.
fn events(output: &Output) -> Vec<Value> {
    text(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("not JSON: {line}")))
        .collect()
}

fn event<'a>(events: &'a [Value], name: &str) -> &'a Value {
    events
        .iter()
        .find(|e| e["event"] == name)
        .unwrap_or_else(|| panic!("no {name} event in {events:?}"))
}

#[test]
fn explains_when_there_is_no_game() {
    let dir = scratch_dir("no-game");

    let output = z3d(&["run"], &dir);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("No Z3D game found"), "{}", text(&output.stderr));

    let output = z3d(&["run", "--json"], &dir);
    assert_eq!(output.status.code(), Some(1));
    let events = events(&output);
    assert!(event(&events, "error")["message"].as_str().unwrap().contains("No Z3D game found"));

    let _ = fs::remove_dir_all(&dir);
}

const BROKEN_GAME: &str = r#"use z3d_engine::prelude::*;

fn main() {
    let speed: u32 = "fast";
    let _ = (speed, App::new());
}
"#;

#[test]
#[ignore = "builds a project; run with `cargo test -p z3d_cli -- --ignored`"]
fn reports_compile_errors_with_their_location() {
    let (dir, game) = project_with("broken-game", BROKEN_GAME);

    let output = z3d(&["run", "--json"], &game);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", text(&output.stderr));
    let events = events(&output);
    let build = event(&events, "build_finished");
    assert_eq!(build["success"], false);
    let error = &build["errors"][0];
    assert_eq!(error["code"], "E0308", "{build}");
    assert_eq!(error["file"], "src/main.rs");
    assert_eq!(error["line"], 4);
    assert_eq!(error["in_game"], true);
    assert!(events.iter().all(|e| e["event"] != "game_started"));

    let output = z3d(&["run"], &game);
    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error[E0308]: mismatched types"), "{stderr}");
    assert!(stderr.contains("--> src/main.rs:4:"), "{stderr}");
    assert!(stderr.contains("Build failed: 1 error"), "{stderr}");

    let _ = fs::remove_dir_all(&dir);
}

const EXITING_GAME: &str = r#"use z3d_engine::prelude::*;

fn main() {
    let unused = App::new();
    let args: Vec<String> = std::env::args().skip(1).collect();
    println!("game says hello, args: {}", args.join(" "));
    println!("asset root: {}", std::env::var("BEVY_ASSET_ROOT").unwrap_or_default());
    std::process::exit(3);
}
"#;

#[test]
#[ignore = "builds a project; run with `cargo test -p z3d_cli -- --ignored`"]
fn runs_the_game_and_passes_on_its_exit_code() {
    let (dir, game) = project_with("exiting-game", EXITING_GAME);

    let output = z3d(&["run", "--json", "--", "--level", "2"], &game);
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "stderr: {stderr}");

    let events = events(&output);
    let build = event(&events, "build_finished");
    assert_eq!(build["success"], true);
    assert_eq!(build["warnings"][0]["message"], "unused variable: `unused`", "{build}");
    assert!(event(&events, "game_started")["pid"].is_u64());
    assert_eq!(event(&events, "game_exited")["code"], 3);

    // With --json the game's own output goes to stderr, keeping stdout pure JSON.
    assert!(stderr.contains("game says hello, args: --level 2"), "{stderr}");
    let asset_root = game.canonicalize().unwrap();
    assert!(stderr.contains(&format!("asset root: {}", asset_root.display())), "{stderr}");

    // Without --json the game's output is on stdout, and z3d reports the exit code.
    let output = z3d(&["run"], &game);
    assert_eq!(output.status.code(), Some(3));
    assert!(text(&output.stdout).contains("game says hello"));
    assert!(text(&output.stderr).contains("The game exited with code 3."));

    let _ = fs::remove_dir_all(&dir);
}
