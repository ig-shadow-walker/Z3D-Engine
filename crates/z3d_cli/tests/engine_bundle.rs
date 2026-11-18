//! Tests for engine bundles: `z3d engine pack` and `z3d engine install`, against a
//! separate, empty z3d home folder. Packing reads the engine and Bevy fork checkouts this
//! z3d was built from.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn z3d(args: &[&str], home: &Path, cwd: &Path, engine_dir: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_z3d"));
    command.args(args).current_dir(cwd).env("Z3D_HOME", home).env_remove("Z3D_BEVY_DIR").stdin(Stdio::null());
    match engine_dir {
        Some(dir) => command.env("Z3D_ENGINE_DIR", dir),
        None => command.env_remove("Z3D_ENGINE_DIR"),
    };
    command.output().expect("z3d should start")
}

fn scratch_dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-bundle-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn event(output: &Output, name: &str) -> Value {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap_or_else(|_| panic!("not JSON: {line}")))
        .find(|e| e["event"] == name)
        .unwrap_or_else(|| panic!("no {name} event: {}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
}

#[test]
fn packs_installs_and_links_games_to_the_installed_engine() {
    let dir = scratch_dir("roundtrip");
    let home = dir.join("home");
    let out = dir.join("bundles");

    let packed = z3d(&["engine", "pack", "--output", out.to_str().unwrap(), "--json"], &home, &dir, None);
    assert!(packed.status.success(), "{}", String::from_utf8_lossy(&packed.stderr));
    let packed = event(&packed, "engine_packed");
    let version = packed["version"].as_str().unwrap().to_string();
    let archive = PathBuf::from(packed["path"].as_str().unwrap());
    assert!(archive.is_file());
    assert!(packed["size_bytes"].as_u64().unwrap() < 30 << 20, "examples and assets stay out: {packed}");
    let sidecar = fs::read_to_string(format!("{}.sha256", archive.display())).unwrap();
    assert!(sidecar.starts_with(packed["sha256"].as_str().unwrap()));

    // A wrong checksum is refused, and nothing is installed.
    let refused = z3d(&["engine", "install", archive.to_str().unwrap(), "--sha256", &"0".repeat(64)], &home, &dir, None);
    assert!(!refused.status.success());
    assert!(!home.join("engines").join(&version).exists());

    let installed = z3d(&["engine", "install", archive.to_str().unwrap(), "--json"], &home, &dir, None);
    assert!(installed.status.success(), "{}", String::from_utf8_lossy(&installed.stderr));
    let engine = home.join("engines").join(&version);
    assert_eq!(event(&installed, "engine_installed")["path"].as_str().map(PathBuf::from), Some(engine.clone()));
    for needed in ["bundle.toml", "toolchain.toml", "crates/z3d_engine/Cargo.toml", "bevy/Cargo.toml", "bevy/src/lib.rs", "bevy/patches/winit/Cargo.toml"] {
        assert!(engine.join(needed).is_file(), "{needed} missing");
    }
    for left_out in ["bevy/assets", "bevy/examples", "crates/z3d_cli", "bevy/.git"] {
        assert!(!engine.join(left_out).exists(), "{left_out} shouldn't be packed");
    }
    // The bundle's workspace keeps the engine's settings but not its development patches.
    let workspace = fs::read_to_string(engine.join("Cargo.toml")).unwrap();
    assert!(workspace.contains("[workspace.package]") && !workspace.contains("[patch"), "{workspace}");

    // A game made with the installed engine points at it, not at the checkouts.
    let created = z3d(&["new", "bundled-game"], &home, &dir, Some(&engine));
    assert!(created.status.success(), "{}", String::from_utf8_lossy(&created.stderr));
    let config = fs::read_to_string(dir.join("bundled-game/.cargo/config.toml")).unwrap();
    let engine = engine.canonicalize().unwrap();
    assert!(config.contains(&format!("z3d_engine = {{ path = \"{}", engine.join("crates/z3d_engine").display())), "{config}");
    assert!(config.contains(&format!("winit = {{ path = \"{}", engine.join("bevy/patches/winit").display())), "{config}");
    assert!(config.contains("incremental = false"), "libraries go in the shared build cache: {config}");

    let doctor = z3d(&["doctor", "--json"], &home, &dir.join("bundled-game"), Some(&engine));
    let report: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    let engine_checks = report["sections"].as_array().unwrap().iter().find(|s| s["id"] == "engine").unwrap().to_string();
    assert!(engine_checks.contains("installed engine"), "{engine_checks}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn refuses_a_file_that_isnt_a_bundle() {
    let dir = scratch_dir("not-a-bundle");
    let fake = dir.join("fake.tar.gz");
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(fs::File::create(&fake).unwrap(), flate2::Compression::fast()));
    let mut header = tar::Header::new_gnu();
    header.set_size(5);
    header.set_mode(0o644);
    tar.append_data(&mut header, "something/README", &b"hello"[..]).unwrap();
    tar.into_inner().unwrap().finish().unwrap();
    let output = z3d(&["engine", "install", fake.to_str().unwrap()], &dir.join("home"), &dir, None);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("isn't an engine bundle"), "{}", String::from_utf8_lossy(&output.stderr));
    let _ = fs::remove_dir_all(&dir);
}
