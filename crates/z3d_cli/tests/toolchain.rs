//! Tests for `z3d toolchain`, against a separate, empty z3d home folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn z3d(args: &[&str], home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_z3d"))
        .args(args)
        .env("Z3D_HOME", home)
        .env_remove("Z3D_ENGINE_DIR")
        .stdin(Stdio::null())
        .output()
        .expect("z3d should start")
}

fn scratch_dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-toolchain-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("JSON expected: {}", String::from_utf8_lossy(&output.stdout)))
}

#[test]
fn lists_every_group_and_whats_missing() {
    let home = scratch_dir("list");
    let output = z3d(&["toolchain", "list", "--json"], &home);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let report = json(&output);
    assert!(report["versions"].as_str().unwrap().ends_with("toolchain.toml"));
    let groups = report["groups"].as_array().unwrap();
    assert_eq!(groups.iter().map(|g| g["id"].as_str().unwrap()).collect::<Vec<_>>(), ["engines", "rust", "build", "cache", "android", "windows", "linux"]);
    for group in groups {
        assert_eq!(group["size_bytes"], 0, "nothing installed in a new home");
        assert!(group["tools"].as_array().unwrap().iter().all(|t| t["installed"] == false), "{group}");
    }
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn cleans_only_versions_the_engine_no_longer_uses() {
    let home = scratch_dir("clean");
    let make = |path: &str| {
        let dir = home.join(path);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("file"), vec![0u8; 4096]).unwrap();
    };
    // Current versions (from the engine's toolchain.toml) and old ones.
    for current in ["android/jdk/jdk-21.0.13+9", "android/gradle/gradle-9.9.1", "android/sdk/ndk/28.2.13676358", "linux/zig/zig-aarch64-macos-0.17.1", "engines/0.1.0"] {
        make(current);
    }
    for old in ["android/jdk/jdk-17.0.1", "android/sdk/ndk/27.0.1", "linux/zig/zig-aarch64-macos-0.15.0", "linux/downloads", "windows/xwin/0.9.0", "engines/0.0.9", "cache/sccache/sccache-v0.18.0-x"] {
        make(old);
    }

    let preview = json(&z3d(&["toolchain", "clean", "--dry-run", "--json"], &home));
    let mut listed: Vec<String> = preview["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| Path::new(r["path"].as_str().unwrap()).strip_prefix(&home).unwrap().to_string_lossy().into_owned())
        .collect();
    listed.sort();
    let mut expected = vec![
        "android/jdk/jdk-17.0.1",
        "android/sdk/ndk/27.0.1",
        "cache/sccache/sccache-v0.18.0-x",
        "engines/0.0.9",
        "linux/downloads",
        "windows/xwin/0.9.0",
    ];
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        expected.push("linux/zig/zig-aarch64-macos-0.15.0");
    }
    expected.sort();
    assert_eq!(listed, expected);
    assert!(home.join("android/jdk/jdk-17.0.1").exists(), "a dry run removes nothing");

    let cleaned = json(&z3d(&["toolchain", "clean", "--json"], &home));
    assert!(cleaned["freed_bytes"].as_u64().unwrap() >= 4 * 4096);
    assert!(!home.join("android/jdk/jdk-17.0.1").exists());
    assert!(!home.join("linux/downloads").exists());
    assert!(home.join("android/jdk/jdk-21.0.13+9").exists(), "the current version stays");
    assert!(home.join("android/sdk/ndk/28.2.13676358").exists());
    assert!(home.join("engines/0.1.0").exists(), "this z3d's own engine stays");
    let _ = fs::remove_dir_all(&home);
}
