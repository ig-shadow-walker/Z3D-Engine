//! End-to-end tests for iPhone and iPad: `z3d run --target ios` and
//! `z3d build --target ios`.
//!
//! The Simulator test builds three times and runs the game in the iOS Simulator, so it's
//! slow and ignored by default: `cargo test -p z3d_cli -- --ignored`. It needs Xcode, an
//! iOS Simulator runtime and the winit fork (see `z3d doctor --target ios`).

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
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-ios-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn events(output: &Output) -> Vec<Value> {
    text(&output.stdout).lines().map(|l| serde_json::from_str(l).expect("z3d prints JSON lines")).collect()
}

fn event<'a>(events: &'a [Value], name: &str) -> Option<&'a Value> {
    events.iter().find(|e| e["event"] == name)
}

#[test]
fn ios_flags_only_apply_to_ios() {
    let dir = scratch_dir("flags");
    assert!(z3d(&["new", "flag-game"], &dir).status.success());
    let game = dir.join("flag-game");

    let output = z3d(&["build", "--target", "macos", "--simulator"], &game);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("--simulator only applies to --target ios"));

    let output = z3d(&["run", "--device", "iPhone 17"], &game);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("--device only applies to --target ios"));

    let output = z3d(&["run", "--target", "windows", "--json"], &game);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).contains("not implemented yet"));

    let _ = fs::remove_dir_all(&dir);
}

/// A 1×1 PNG, for checking the app finds its assets.
const PROBE_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// Loads assets/probe.png, reports what it sees, then ends with `AppExit`: 0 if the asset
/// loaded, 2 if loading failed, 3 if it never finished. With the argument `crash` it
/// panics instead.
const PROBE_GAME: &str = r#"use z3d_engine::bevy::asset::LoadState;
use z3d_engine::bevy::window::PrimaryWindow;
use z3d_engine::prelude::*;

#[derive(Resource)]
struct Probe(Handle<Image>);

fn main() -> AppExit {
    App::new()
        .add_plugins(Z3dPlugins)
        .add_systems(Startup, |mut commands: Commands, assets: Res<AssetServer>| {
            commands.insert_resource(Probe(assets.load("probe.png")));
        })
        .add_systems(Update, check)
        .run()
}

fn check(
    probe: Res<Probe>,
    assets: Res<AssetServer>,
    window: Single<(&Window, Option<&SafeArea>), With<PrimaryWindow>>,
    mut exit: MessageWriter<AppExit>,
    mut frames: Local<u32>,
) {
    *frames += 1;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "crash") {
        panic!("probe crashed on purpose");
    }
    let (window, safe_area) = *window;
    match assets.load_state(&probe.0) {
        LoadState::Loaded if safe_area.is_some() => {
            println!("probe asset loaded");
            println!("probe args: {args:?}");
            println!("probe window: {}x{}", window.width(), window.height());
            println!("probe safe area: {safe_area:?}");
            exit.write(AppExit::Success);
        }
        LoadState::Failed(error) => {
            println!("probe asset failed: {error}");
            exit.write(AppExit::from_code(2));
        }
        _ if *frames > 600 => {
            exit.write(AppExit::from_code(3));
        }
        _ => {}
    }
}
"#;

#[test]
#[ignore = "builds three times and uses the iOS Simulator; run with `cargo test -p z3d_cli -- --ignored`"]
fn runs_in_the_simulator_and_exports_for_devices_and_the_simulator() {
    let dir = scratch_dir("probe");
    assert!(z3d(&["new", "ios-probe"], &dir).status.success());
    let game = dir.join("ios-probe");
    fs::write(game.join("src/main.rs"), PROBE_GAME).unwrap();
    fs::create_dir_all(game.join("assets")).unwrap();
    fs::write(game.join("assets/probe.png"), PROBE_PNG).unwrap();
    let icon = Command::new("sips")
        .args(["-z", "1024", "1024"])
        .arg(game.join("assets/probe.png"))
        .arg("--out")
        .arg(game.join("icon.png"))
        .output()
        .unwrap();
    assert!(icon.status.success(), "couldn't make a test icon");
    let manifest = fs::read_to_string(game.join("Cargo.toml")).unwrap();
    let manifest = manifest.replace(
        "[dependencies]",
        "[package.metadata.z3d]\ndisplay_name = \"iOS Probe\"\nbundle_id = \"com.zetta3d.ios-probe\"\n\
         orientation = \"portrait\"\n\n[dependencies]",
    );
    fs::write(game.join("Cargo.toml"), manifest).unwrap();

    // Running: the game's output, its arguments, its exit code and the safe area come back.
    let output = z3d(&["run", "--target", "ios", "--json", "--", "hello"], &game);
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    let run = events(&output);
    assert_eq!(event(&run, "build_finished").unwrap()["success"], true);
    assert!(event(&run, "game_started").unwrap()["device"].is_string());
    assert_eq!(event(&run, "game_exited").unwrap()["code"], 0);
    assert!(stderr.contains("probe asset loaded"), "{stderr}");
    assert!(stderr.contains("probe args: [\"hello\"]"), "{stderr}");
    assert!(stderr.contains("probe safe area: Some(SafeArea"), "{stderr}");
    assert!(!stderr.contains("z3d:exit-code:"), "the exit marker is z3d's, not the game's: {stderr}");
    assert!(!stderr.contains(" ERROR "), "a clean start logs no errors: {stderr}");

    // A crash is reported as one, with the Simulator's crash report when macOS wrote one
    // (it skips reports for an app that keeps crashing).
    let output = z3d(&["run", "--target", "ios", "--json", "--", "crash"], &game);
    let crashed = events(&output);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", text(&output.stderr));
    assert!(text(&output.stderr).contains("probe crashed on purpose"));
    assert_eq!(event(&crashed, "game_exited").unwrap()["code"], Value::Null);
    let report = &event(&crashed, "game_crashed").expect("a game_crashed event")["crash_report"];
    if let Some(report) = report.as_str() {
        assert!(Path::new(report).is_file());
    }

    // Exporting: one build for the Simulator (signed) and one for devices (not yet).
    for (simulator, destination, platform) in [(true, "simulator", "IOSSIMULATOR"), (false, "device", "IOS")] {
        let mut args = vec!["build", "--target", "ios", "--lto", "off", "--codegen-units", "16", "--json"];
        if simulator {
            args.push("--simulator");
        }
        let output = z3d(&args, &game);
        assert_eq!(output.status.code(), Some(0), "stderr: {}", text(&output.stderr));
        let built = events(&output);
        let export = event(&built, "export_finished").unwrap();
        assert_eq!(export["destination"], destination);
        assert_eq!(export["signed"], simulator);
        assert_eq!(export["bundle_id"], "com.zetta3d.ios-probe");

        let app = game.join("dist/ios").join(destination).join("iOS Probe.app");
        assert!(app.join("assets/probe.png").is_file());
        assert!(app.join("Assets.car").is_file(), "icon and launch screen are compiled");
        let lint = Command::new("plutil").arg("-lint").arg(app.join("Info.plist")).output().unwrap();
        assert!(lint.status.success(), "{}", text(&lint.stdout));
        let plist = Command::new("plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(app.join("Info.plist"))
            .output()
            .unwrap();
        let plist: Value = serde_json::from_slice(&plist.stdout).unwrap();
        assert_eq!(plist["CFBundleIdentifier"], "com.zetta3d.ios-probe");
        assert_eq!(plist["MinimumOSVersion"], "15.0");
        assert_eq!(plist["UISupportedInterfaceOrientations"], serde_json::json!(["UIInterfaceOrientationPortrait"]));
        assert_eq!(plist["CFBundleIcons"]["CFBundlePrimaryIcon"]["CFBundleIconName"], "AppIcon");

        let build = Command::new("vtool").arg("-show-build").arg(app.join("ios-probe")).output().unwrap();
        let build = text(&build.stdout);
        assert!(build.contains(&format!("platform {platform}\n")), "{destination}: {build}");
        assert!(build.contains("minos 15.0"), "{destination}: {build}");

        if simulator {
            let verify = Command::new("codesign").args(["--verify", "--strict"]).arg(&app).output().unwrap();
            assert!(verify.status.success(), "signature: {}", text(&verify.stderr));
        }
    }

    let _ = fs::remove_dir_all(&dir);
}
