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
    // The physics engine z3d.toml picks (Jolt for a 3D game unless told otherwise), and 3D
    // drawing, are the engine's features.
    assert!(manifest.contains(r#"z3d_engine = { version = "0.1.0", features = ["jolt", "3d"] }"#), "{manifest}");
    assert!(!manifest.contains("{{"), "unfilled placeholder: {manifest}");

    assert!(game.join("src/main.rs").is_file());
    // The world is a scene file; the settings say to start with it.
    let settings = fs::read_to_string(game.join("z3d.toml")).unwrap();
    assert!(settings.contains(r#"start_scene = "scenes/main.bsn""#) && settings.contains(r#"display_name = "Demo Game""#), "{settings}");
    assert!(!settings.contains("{{"), "unfilled placeholder: {settings}");
    assert!(settings.contains("[physics]") && settings.contains(r#"engine = "jolt""#), "{settings}");
    assert!(settings.contains("[render]") && settings.contains(r#"look = "realistic""#), "{settings}");
    let scene = fs::read_to_string(game.join("assets/scenes/main.bsn")).unwrap();
    assert!(scene.contains("#Cube") && scene.contains("Spin { speed: 0.8 }"), "{scene}");
    assert!(scene.contains("PointLight") && !scene.contains("{{"), "{scene}");
    let gitignore = fs::read_to_string(game.join(".gitignore")).unwrap();
    assert!(gitignore.contains("/target") && gitignore.contains("/.cargo/config.toml"));

    let config = fs::read_to_string(game.join(".cargo/config.toml")).unwrap();
    assert!(config.starts_with("# Written by z3d."), "{config}");
    assert!(config.contains("z3d_engine = { path ="), "{config}");
    assert!(config.contains("bevy_ecs = { path ="), "{config}");

    // Instructions for coding agents, which `z3d skills` finds up to date.
    let agents = fs::read_to_string(game.join("AGENTS.md")).unwrap();
    assert!(agents.starts_with("# Demo Game") && agents.contains("<!-- z3d:start") && !agents.contains("{{"), "{agents}");
    assert!(fs::read_to_string(game.join(".gemini/settings.json")).unwrap().contains("AGENTS.md"));
    for folder in [".agents/skills", ".claude/skills"] {
        let skill = fs::read_to_string(game.join(folder).join("z3d-physics/SKILL.md")).unwrap();
        assert!(skill.starts_with("---\nname: z3d-physics\n") && skill.contains("z3d-hash: \""), "{skill}");
    }
    let skills = z3d(&["skills", "--json"], &game);
    assert!(skills.status.success(), "{}", stderr(&skills));
    let report: serde_json::Value = serde_json::from_slice(&skills.stdout).unwrap();
    assert!(report["files"].as_array().unwrap().iter().all(|f| f["state"] == "current"), "{report}");
    // The game-making sets, from the skills repository (its checkout beside the engine's, when
    // there; otherwise GitHub).
    if Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../agentSkils").is_dir() {
        assert!(game.join(".claude/skills/z3d-aaa-director/SKILL.md").is_file());
        assert!(game.join(".agents/skills/z3d-concept-prop/SKILL.md").is_file());
        let added = report["repository_skills"].as_array().unwrap();
        assert!(added.len() >= 11 && added.iter().all(|s| s["edited"] == false), "{report}");
    }
    // An edited skill is kept by `update`, and replaced with --force.
    let edited = game.join(".claude/skills/z3d-physics/SKILL.md");
    fs::write(&edited, "---\nname: z3d-physics\ndescription: mine\n---\nMine.\n").unwrap();
    let update: serde_json::Value = serde_json::from_slice(&z3d(&["skills", "update", "--json"], &game).stdout).unwrap();
    assert_eq!(update["kept"], 1, "{update}");
    assert!(fs::read_to_string(&edited).unwrap().contains("Mine."));
    let update: serde_json::Value = serde_json::from_slice(&z3d(&["skills", "update", "--force", "--json"], &game).stdout).unwrap();
    assert_eq!(update["changed"], 1, "{update}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn picks_the_physics_engine() {
    let dir = scratch_dir("physics");
    assert!(z3d(&["new", "jolt-game", "--physics", "jolt"], &dir).status.success());
    let manifest = fs::read_to_string(dir.join("jolt-game/Cargo.toml")).unwrap();
    assert!(manifest.contains(r#"features = ["jolt", "3d"]"#), "{manifest}");
    assert!(fs::read_to_string(dir.join("jolt-game/z3d.toml")).unwrap().contains(r#"engine = "jolt""#));

    // Rapier is for 2D games, Avian is gone.
    let rapier = z3d(&["new", "rapier-game", "--physics", "rapier"], &dir);
    assert!(!rapier.status.success() && stderr(&rapier).contains("Rapier is for 2D games"), "{}", stderr(&rapier));
    assert!(!dir.join("rapier-game").exists());
    assert!(!z3d(&["new", "avian-game", "--physics", "avian"], &dir).status.success());

    let physx = z3d(&["new", "physx-game", "--physics", "physx"], &dir);
    assert!(physx.status.success());
    assert!(String::from_utf8_lossy(&physx.stderr).contains("NVIDIA"), "picking PhysX says it's NVIDIA's");
    let manifest = fs::read_to_string(dir.join("physx-game/Cargo.toml")).unwrap();
    assert!(manifest.contains(r#"features = ["physx", "3d"]"#), "{manifest}");

    assert!(z3d(&["new", "still-game", "--physics", "none"], &dir).status.success());
    let manifest = fs::read_to_string(dir.join("still-game/Cargo.toml")).unwrap();
    assert!(manifest.contains(r#"z3d_engine = { version = "0.1.0", features = ["3d"] }"#), "{manifest}");
    assert!(!fs::read_to_string(dir.join("still-game/z3d.toml")).unwrap().contains("\n[physics]\n"), "no [physics] section");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn picks_the_look() {
    let dir = scratch_dir("look");
    assert!(z3d(&["new", "toon-game", "--look", "toon"], &dir).status.success());
    assert!(fs::read_to_string(dir.join("toon-game/z3d.toml")).unwrap().contains(r#"look = "toon""#));
    assert!(fs::read_to_string(dir.join("toon-game/Cargo.toml")).unwrap().contains(r#"features = ["jolt", "3d"]"#));

    // Raytracing is one setting of the realistic look: built in only when it's on, and its
    // starter scene is lit by a sun (point lights don't light raytraced scenes).
    assert!(z3d(&["new", "rt-game", "--raytracing"], &dir).status.success());
    let settings = fs::read_to_string(dir.join("rt-game/z3d.toml")).unwrap();
    assert!(settings.contains("look = \"realistic\"") && settings.contains("\nraytracing = true\n"), "{settings}");
    let manifest = fs::read_to_string(dir.join("rt-game/Cargo.toml")).unwrap();
    assert!(manifest.contains(r#"features = ["jolt", "3d", "raytraced"]"#), "{manifest}");
    let scene = fs::read_to_string(dir.join("rt-game/assets/scenes/main.bsn")).unwrap();
    assert!(scene.contains("DirectionalLight") && !scene.contains("PointLight"), "{scene}");
    // Raytracing is set apart from the look: a toon game takes it too, but the toon look
    // doesn't draw it, so it isn't built in. The look named after raytracing is gone.
    assert!(z3d(&["new", "rt-toon", "--look", "toon", "--raytracing"], &dir).status.success());
    let settings = fs::read_to_string(dir.join("rt-toon/z3d.toml")).unwrap();
    assert!(settings.contains("look = \"toon\"") && settings.contains("\nraytracing = true\n"), "{settings}");
    let manifest = fs::read_to_string(dir.join("rt-toon/Cargo.toml")).unwrap();
    assert!(manifest.contains(r#"features = ["jolt", "3d"]"#), "{manifest}");
    assert!(!z3d(&["new", "rt-old", "--look", "raytraced"], &dir).status.success());
    // Without it, a realistic game has the line commented out, and isn't built with it.
    let plain = fs::read_to_string(dir.join("toon-game/z3d.toml")).unwrap();
    assert!(!plain.contains("raytracing"), "only the realistic look mentions it: {plain}");

    // The 2D looks make 2D games: a 2D camera, 2D physics in pixels, spinning in the plane.
    assert!(z3d(&["new", "flat-game", "--look", "hd2d"], &dir).status.success());
    let settings = fs::read_to_string(dir.join("flat-game/z3d.toml")).unwrap();
    assert!(settings.contains("dimensions = 2") && settings.contains("length_unit = 100.0"), "{settings}");
    // Without 3D drawing, which makes 2D games smaller.
    assert!(settings.contains("\n3d = false\n"), "{settings}");
    assert!(fs::read_to_string(dir.join("flat-game/Cargo.toml")).unwrap().contains(r#"features = ["rapier2d"]"#));
    let scene = fs::read_to_string(dir.join("flat-game/assets/scenes/main.bsn")).unwrap();
    assert!(scene.contains("Camera2d") && scene.contains("Collider::Circle") && !scene.contains("{{"), "{scene}");
    assert!(fs::read_to_string(dir.join("flat-game/src/lib.rs")).unwrap().contains("rotate_z"));
    let jolt = z3d(&["new", "flat-jolt", "--look", "pixel", "--physics", "jolt"], &dir);
    assert!(!jolt.status.success() && stderr(&jolt).contains("3D only"), "{}", stderr(&jolt));
    assert!(!dir.join("flat-jolt").exists());

    assert!(!z3d(&["new", "odd-game", "--look", "watercolour"], &dir).status.success(), "an unknown look is refused");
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
