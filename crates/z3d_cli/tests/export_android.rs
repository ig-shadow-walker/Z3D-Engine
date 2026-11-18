//! End-to-end tests for Android: `z3d run --target android` and
//! `z3d build --target android`.
//!
//! The device test builds twice and runs the game on a connected Android phone, so it's
//! ignored by default: `cargo test -p z3d_cli --test export_android -- --ignored`. It needs
//! the Android tools (`z3d setup android`) and a phone with USB debugging allowed.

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
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-android-{test}-{}", std::process::id()));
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
fn agents_are_told_how_to_choose_where_to_test() {
    let dir = scratch_dir("choice");
    assert!(z3d(&["new", "choice-game"], &dir).status.success());
    let game = dir.join("choice-game");
    let home = dir.join("z3d-home");
    let output = Command::new(env!("CARGO_BIN_EXE_z3d"))
        .args(["run", "--target", "android", "--json"])
        .current_dir(&game)
        .env("Z3D_HOME", &home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let message = text(&output.stdout);
    assert!(message.contains("--device") && message.contains("phone") && message.contains("emulator"), "{message}");
    assert!(!home.join("android").exists(), "nothing is downloaded before the choice");

    let output = Command::new(env!("CARGO_BIN_EXE_z3d"))
        .args(["run", "--target", "android", "--json", "--", "an-argument"])
        .current_dir(&game)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(text(&output.stdout).contains("isn't supported on Android yet"));

    let _ = fs::remove_dir_all(&dir);
}

/// A 1×1 PNG, for checking the app finds its assets inside the APK.
const PROBE_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// Loads assets/probe.png, reports what it sees, then ends with `AppExit`: 0 if the asset
/// loaded, 2 if loading failed, 3 if it never finished.
const PROBE_GAME: &str = r#"use z3d_engine::bevy::asset::LoadState;
use z3d_engine::bevy::window::PrimaryWindow;
use z3d_engine::prelude::*;

#[derive(Resource)]
struct Probe(Handle<Image>);

#[z3d_engine::main]
pub fn main() -> AppExit {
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
    let (window, safe_area) = *window;
    match assets.load_state(&probe.0) {
        // Wait a moment, so the activity has reported the safe area.
        LoadState::Loaded if *frames > 90 => {
            println!("probe asset loaded");
            println!("probe window: {}x{}", window.width(), window.height());
            println!("probe safe area: {safe_area:?}");
            exit.write(AppExit::Success);
        }
        LoadState::Failed(error) => {
            println!("probe asset failed: {error}");
            exit.write(AppExit::from_code(2));
        }
        _ if *frames > 1200 => {
            exit.write(AppExit::from_code(3));
        }
        _ => {}
    }
}
"#;

fn adb() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    home.join(".z3d/android/sdk/platform-tools/adb")
}

fn phone_connected() -> bool {
    let output = Command::new(adb()).args(["devices"]).output();
    output.is_ok_and(|o| {
        text(&o.stdout).lines().skip(1).any(|l| l.ends_with("\tdevice") && !l.starts_with("emulator-"))
    })
}

#[test]
#[ignore = "builds twice and runs on a connected Android phone; run with `cargo test -p z3d_cli --test export_android -- --ignored`"]
fn runs_on_a_phone_and_exports_an_apk_and_app_bundle() {
    assert!(phone_connected(), "connect an Android phone with USB debugging allowed (and run `z3d setup android`)");
    let dir = scratch_dir("probe");
    assert!(z3d(&["new", "android-probe"], &dir).status.success());
    let game = dir.join("android-probe");
    fs::write(game.join("src/lib.rs"), PROBE_GAME).unwrap();
    fs::create_dir_all(game.join("assets")).unwrap();
    fs::write(game.join("assets/probe.png"), PROBE_PNG).unwrap();
    let manifest = fs::read_to_string(game.join("Cargo.toml")).unwrap();
    let manifest = manifest.replace(
        "[dependencies]",
        "[package.metadata.z3d]\ndisplay_name = \"Android Probe\"\nbundle_id = \"com.zetta3d.android-probe\"\n\
         orientation = \"landscape\"\n\n[dependencies]",
    );
    fs::write(game.join("Cargo.toml"), manifest).unwrap();

    // Running on the phone: the game's output and exit code come back.
    let output = z3d(&["run", "--target", "android", "--device", "phone", "--json"], &game);
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stdout: {}\nstderr: {stderr}", text(&output.stdout));
    let run = events(&output);
    assert_eq!(event(&run, "build_finished").unwrap()["success"], true);
    assert!(event(&run, "game_started").unwrap()["device"].is_string());
    assert_eq!(event(&run, "game_exited").unwrap()["code"], 0);
    assert!(stderr.contains("probe asset loaded"), "{stderr}");
    assert!(stderr.contains("probe safe area: Some(SafeArea"), "{stderr}");
    assert!(!stderr.contains("z3d:exit-code:"), "the exit marker is z3d's, not the game's: {stderr}");

    // Exporting: an APK and an app bundle, for 64-bit ARM phones from Android 10 on.
    let output = z3d(&["build", "--target", "android", "--lto", "off", "--codegen-units", "16", "--json"], &game);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", text(&output.stderr));
    let built = events(&output);
    let export = event(&built, "export_finished").unwrap();
    assert_eq!(export["package"], "com.zetta3d.android_probe");
    let apk = game.join("dist/android/Android Probe.apk");
    assert!(apk.is_file());
    assert!(game.join("dist/android/Android Probe.aab").is_file());

    let aapt2 = adb().parent().unwrap().parent().unwrap().join("build-tools/36.0.0/aapt2");
    let badging = Command::new(aapt2).args(["dump", "badging"]).arg(&apk).output().unwrap();
    let badging = text(&badging.stdout);
    assert!(badging.contains("package: name='com.zetta3d.android_probe'"), "{badging}");
    assert!(badging.contains("minSdkVersion:'29'"), "{badging}");
    assert!(badging.contains("native-code: 'arm64-v8a'"), "{badging}");
    assert!(badging.contains("application-label:'Android Probe'"), "{badging}");

    let _ = fs::remove_dir_all(&dir);
}
