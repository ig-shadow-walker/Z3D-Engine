//! End-to-end tests for `z3d build --target macos`.
//!
//! The export test builds two release apps, so it's slow and ignored by default:
//! `cargo test -p z3d_cli -- --ignored`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn z3d(args: &[&str], cwd: &Path) -> Output {
    let workspace_target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    Command::new(env!("CARGO_BIN_EXE_z3d"))
        .args(args)
        .current_dir(cwd)
        .env("CARGO_TARGET_DIR", workspace_target)
        .env_remove("Z3D_ENGINE_DIR")
        .env_remove("Z3D_BEVY_DIR")
        .stdin(Stdio::null())
        .output()
        .expect("z3d should start")
}

fn scratch_dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-export-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn asks_for_the_chip_flag_when_no_one_can_answer_a_prompt() {
    let dir = scratch_dir("no-chip");
    assert!(z3d(&["new", "chipless"], &dir).status.success());
    let game = dir.join("chipless");

    let output = z3d(&["build", "--target", "macos"], &game);
    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("--chip") && stderr.contains("apple-silicon") && stderr.contains("both"), "{stderr}");
    assert!(!game.join("dist").exists(), "nothing is built without a choice");

    let output = z3d(&["build", "--target", "ios", "--chip", "intel"], &game);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("--chip only applies to --target macos"));

    let _ = fs::remove_dir_all(&dir);
}

/// A 1×1 PNG, for checking the exported app finds its assets.
const PROBE_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// Loads assets/probe.png, then exits: 0 if it loaded, 2 if loading failed, 3 if it
/// never finished.
const PROBE_GAME: &str = r#"use z3d_engine::bevy::asset::LoadState;
use z3d_engine::prelude::*;

#[derive(Resource)]
struct Probe(Handle<Image>);

fn main() {
    App::new()
        .add_plugins(Z3dPlugins)
        .add_systems(Startup, |mut commands: Commands, assets: Res<AssetServer>| {
            commands.insert_resource(Probe(assets.load("probe.png")));
        })
        .add_systems(Update, check)
        .run();
}

fn check(probe: Res<Probe>, assets: Res<AssetServer>, mut frames: Local<u32>) {
    *frames += 1;
    match assets.load_state(&probe.0) {
        LoadState::Loaded => {
            println!("probe asset loaded");
            std::process::exit(0);
        }
        LoadState::Failed(error) => {
            eprintln!("probe asset failed: {error}");
            std::process::exit(2);
        }
        _ if *frames > 600 => std::process::exit(3),
        _ => {}
    }
}
"#;

#[test]
#[ignore = "builds two release apps; run with `cargo test -p z3d_cli -- --ignored`"]
fn exports_one_working_app_per_chip() {
    let dir = scratch_dir("both");
    assert!(z3d(&["new", "probe-game"], &dir).status.success());
    let game = dir.join("probe-game");
    fs::write(game.join("src/main.rs"), PROBE_GAME).unwrap();
    fs::create_dir_all(game.join("assets")).unwrap();
    fs::write(game.join("assets/probe.png"), PROBE_PNG).unwrap();
    let manifest = fs::read_to_string(game.join("Cargo.toml")).unwrap();
    let manifest = manifest.replace(
        "[dependencies]",
        "[package.metadata.z3d]\ndisplay_name = \"Probe Game\"\nbundle_id = \"com.zetta3d.probe-game\"\n\n[dependencies]",
    );
    fs::write(game.join("Cargo.toml"), manifest).unwrap();

    // The new project switches every optimisation on. Two are switched off for this build
    // (keeping the test quicker), which also checks that flags override the project.
    let output = z3d(
        &["build", "--target", "macos", "--chip", "both", "--lto", "off", "--codegen-units", "16", "--json"],
        &game,
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", text(&output.stderr));
    let events: Vec<Value> = text(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let exports: Vec<&Value> = events.iter().filter(|e| e["event"] == "export_finished").collect();
    let chips: Vec<&str> = exports.iter().map(|e| e["chip"].as_str().unwrap()).collect();
    assert_eq!(chips, ["apple-silicon", "intel"]);
    for export in &exports {
        assert_eq!(
            export["optimisations"],
            serde_json::json!({ "strip": true, "lto": "off", "codegen_units": 16, "panic": "abort" })
        );
        assert!(export["size_bytes"].as_u64().unwrap() > 1_000_000);
    }

    for (chip, arch) in [("apple-silicon", "arm64"), ("intel", "x86_64")] {
        let app = game.join("dist/macos").join(chip).join("Probe Game.app");
        let program = app.join("Contents/MacOS/probe-game");

        let plist = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains("<string>com.zetta3d.probe-game</string>"), "{plist}");
        assert!(plist.contains("<string>Probe Game</string>"), "{plist}");
        assert!(app.join("Contents/Resources/assets/probe.png").is_file());

        // One chip per app.
        let lipo = Command::new("lipo").arg("-archs").arg(&program).output().unwrap();
        assert_eq!(text(&lipo.stdout).trim(), arch, "{chip} app holds the wrong code");

        let verify = Command::new("codesign").args(["--verify", "--strict"]).arg(&app).output().unwrap();
        assert!(verify.status.success(), "{chip} signature: {}", text(&verify.stderr));

        // Run it from somewhere else, as a double-click would, and check it finds its asset.
        // The Intel app runs through Rosetta.
        let mut run = if arch == "x86_64" {
            let mut command = Command::new("arch");
            command.arg("-x86_64").arg(&program);
            command
        } else {
            Command::new(&program)
        };
        let ran = run.current_dir("/").env_remove("BEVY_ASSET_ROOT").env_remove("CARGO_MANIFEST_DIR").output().unwrap();
        assert_eq!(
            ran.status.code(),
            Some(0),
            "{chip} app didn't load its asset. stdout: {} stderr: {}",
            text(&ran.stdout),
            text(&ran.stderr)
        );
        assert!(text(&ran.stdout).contains("probe asset loaded"));
    }

    let _ = fs::remove_dir_all(&dir);
}
