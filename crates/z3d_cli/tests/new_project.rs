//! End-to-end tests for `z3d new`, run against the real `z3d` binary.
//!
//! The full compile check is slow (it builds the engine), so it's ignored by default:
//! `cargo test -p z3d_cli -- --ignored`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

fn z3d(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_z3d"))
        .args(args)
        .current_dir(cwd)
        .env_remove("Z3D_ENGINE_DIR")
        .env_remove("Z3D_BEVY_DIR")
        .output()
        .expect("z3d should start")
}

/// A fresh, empty folder for one test.
fn scratch_dir(test: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "z3d-new-{test}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn creates_a_linked_project() {
    let dir = scratch_dir("creates");
    let output = z3d(&["new", "demo-game"], &dir);
    assert!(output.status.success(), "z3d new failed: {}", stderr(&output));

    let game = dir.join("demo-game");
    let manifest = fs::read_to_string(game.join("Cargo.toml")).unwrap();
    assert!(manifest.contains(r#"name = "demo-game""#), "{manifest}");
    assert!(manifest.contains(r#"z3d_engine = "0.1.0""#), "{manifest}");
    assert!(!manifest.contains("{{"), "unfilled placeholder: {manifest}");

    assert!(game.join("src/main.rs").is_file());
    let gitignore = fs::read_to_string(game.join(".gitignore")).unwrap();
    assert!(gitignore.contains("/target") && gitignore.contains("/.cargo/config.toml"));

    let config = fs::read_to_string(game.join(".cargo/config.toml")).unwrap();
    assert!(config.starts_with("# Written by z3d."), "{config}");
    assert!(config.contains("z3d_engine = { path ="), "{config}");
    assert!(config.contains("bevy_ecs = { path ="), "{config}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn refuses_an_existing_folder() {
    let dir = scratch_dir("existing");
    let game = dir.join("taken");
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join("notes.txt"), "keep me").unwrap();

    let output = z3d(&["new", "taken"], &dir);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("already exists"), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(game.join("notes.txt")).unwrap(), "keep me");
    assert!(!game.join("Cargo.toml").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_a_bad_name_without_creating_anything() {
    let dir = scratch_dir("bad-name");
    let output = z3d(&["new", "2fast"], &dir);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("must start with a letter"), "{}", stderr(&output));
    assert!(!dir.join("2fast").exists());

    let _ = fs::remove_dir_all(&dir);
}

/// The template check: a new project must compile against the engine and the Bevy fork.
#[test]
#[ignore = "builds the engine; run with `cargo test -p z3d_cli -- --ignored`"]
fn new_project_compiles() {
    let dir = scratch_dir("compiles");
    let output = z3d(&["new", "compile-check"], &dir);
    assert!(output.status.success(), "z3d new failed: {}", stderr(&output));

    // Share the workspace's build cache so the engine isn't compiled from scratch.
    let workspace_target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let build = Command::new(env!("CARGO"))
        .arg("build")
        .current_dir(dir.join("compile-check"))
        .env("CARGO_TARGET_DIR", workspace_target)
        .output()
        .expect("cargo should start");
    assert!(build.status.success(), "the new project didn't compile:\n{}", stderr(&build));

    let _ = fs::remove_dir_all(&dir);
}
