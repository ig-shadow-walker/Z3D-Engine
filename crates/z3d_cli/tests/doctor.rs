//! End-to-end tests for `z3d doctor`, against the real `z3d` binary on this machine.
//! They check the report's shape and consistency, not what this machine has installed.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn z3d(args: &[&str], cwd: &Path) -> Output {
    z3d_with(args, cwd, &[])
}

fn z3d_with(args: &[&str], cwd: &Path, vars: &[(&str, &Path)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_z3d"));
    command
        .args(args)
        .current_dir(cwd)
        .env_remove("Z3D_ENGINE_DIR")
        .env_remove("Z3D_BEVY_DIR");
    for (name, value) in vars {
        command.env(name, value);
    }
    command.output().expect("z3d should start")
}

fn scratch_dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-doctor-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn parse_report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).expect("doctor --json prints one JSON object")
}

fn section<'a>(report: &'a Value, id: &str) -> Option<&'a Value> {
    report["sections"].as_array().unwrap().iter().find(|s| s["id"] == id)
}

#[test]
fn reports_every_area_with_a_status_for_each_check() {
    let dir = scratch_dir("all");
    let output = z3d(&["doctor", "--json"], &dir);
    let report = parse_report(&output);

    for id in ["engine", "rust", "macos", "ios", "android", "windows", "linux"] {
        let section = section(&report, id).unwrap_or_else(|| panic!("no {id} section: {report}"));
        for check in section["checks"].as_array().unwrap() {
            let status = check["status"].as_str().unwrap();
            assert!(["ok", "missing", "optional", "not_checked", "needs_mac"].contains(&status), "{check}");
            if status == "missing" {
                assert!(check["fix"].is_string(), "a missing item needs a fix: {check}");
            }
        }
    }
    assert!(section(&report, "game").is_none(), "not inside a game, so no game section");

    // This test runs from the engine checkout, so the engine is always found.
    assert_eq!(section(&report, "engine").unwrap()["ready"], true);

    // The exit code follows the engine and Rust.
    let basics = ["engine", "rust"].iter().all(|id| section(&report, id).unwrap()["ready"] == true);
    assert_eq!(output.status.code(), Some(if basics { 0 } else { 1 }));

    // Ready and not-ready targets together cover all six.
    let mut targets: Vec<String> = ["ready_targets", "not_ready_targets"]
        .iter()
        .flat_map(|key| report[key].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_string()))
        .collect();
    targets.sort();
    assert_eq!(targets, ["android", "ios", "linux", "macos", "web", "windows"]);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn target_flag_checks_one_target_and_sets_the_exit_code() {
    let dir = scratch_dir("one");
    let output = z3d(&["doctor", "--target", "ios", "--json"], &dir);
    let report = parse_report(&output);
    let targets: Vec<&str> = report["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .filter(|id| !["engine", "rust", "computer"].contains(id))
        .collect();
    assert_eq!(targets, ["ios"]);

    let ios_ready = report["ready_targets"].as_array().unwrap().iter().any(|t| t == "ios");
    assert_eq!(output.status.code(), Some(if ios_ready { 0 } else { 1 }));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn shows_the_game_when_run_inside_one() {
    let dir = scratch_dir("game");
    let created = z3d(&["new", "doctor-game"], &dir);
    assert!(created.status.success());
    let game = dir.join("doctor-game");

    let report = parse_report(&z3d(&["doctor", "--json"], &game));
    let game_section = section(&report, "game").expect("a game section");
    assert_eq!(game_section["title"], "Game: doctor-game");
    assert_eq!(game_section["checks"][0]["status"], "ok", "{game_section}");

    // Remove the link: the doctor reports it, and still never changes anything.
    fs::remove_file(game.join(".cargo/config.toml")).unwrap();
    let report = parse_report(&z3d(&["doctor", "--json"], &game));
    let check = &section(&report, "game").unwrap()["checks"][0];
    assert_eq!(check["status"], "optional");
    assert_eq!(check["fix"], "z3d link");
    assert!(!game.join(".cargo/config.toml").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_fork_on_the_wrong_bevy_version_blocks_the_engine() {
    let dir = scratch_dir("fork");
    let fork = dir.join("fake-fork");
    fs::create_dir_all(fork.join("crates")).unwrap();
    fs::create_dir_all(fork.join(".git")).unwrap();
    fs::write(fork.join("Cargo.toml"), "[package]\nname = \"bevy\"\nversion = \"0.20.0-dev\"\n").unwrap();
    fs::write(fork.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();

    let output = z3d_with(&["doctor", "--json"], &dir, &[("Z3D_BEVY_DIR", &fork)]);
    assert_eq!(output.status.code(), Some(1));
    let report = parse_report(&output);
    let engine = section(&report, "engine").unwrap();
    assert_eq!(engine["ready"], false);
    let fix = engine["checks"][1]["fix"].as_str().unwrap();
    assert!(fix.contains("branch `main`") && fix.contains("checkout dev"), "{fix}");

    // `z3d run` refuses too, instead of building against the wrong Bevy.
    let created = z3d(&["new", "fork-game"], &dir);
    assert!(created.status.success());
    let run = z3d_with(&["run"], &dir.join("fork-game"), &[("Z3D_BEVY_DIR", &fork)]);
    assert_eq!(run.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&run.stderr).contains("but the engine needs Bevy"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reports_the_android_tools_z3d_installs() {
    let dir = scratch_dir("android");
    let home = dir.join("z3d-home");

    // Nothing installed yet: every piece is missing, and says z3d installs it.
    let output = z3d_with(&["doctor", "--target", "android", "--json"], &dir, &[("Z3D_HOME", &home)]);
    let report = parse_report(&output);
    let checks = section(&report, "android").unwrap()["checks"].as_array().unwrap().clone();
    let find = |checks: &[Value], name: &str| {
        checks.iter().find(|c| c["name"].as_str().unwrap().starts_with(name)).unwrap_or_else(|| panic!("{name}")).clone()
    };
    for name in ["Java", "Android command-line tools", "Android SDK terms accepted", "Android ndk", "Gradle"] {
        let check = find(&checks, name);
        assert_eq!(check["status"], "missing", "{name}");
        assert!(check["fix"].as_str().unwrap().contains("z3d setup android"), "{name}");
    }
    assert_eq!(find(&checks, "Where to test")["status"], "optional");

    // A remembered choice is reported.
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("config.toml"), "[android]\ntest_on = \"phone\"\n").unwrap();
    let output = z3d_with(&["doctor", "--target", "android", "--json"], &dir, &[("Z3D_HOME", &home)]);
    let report = parse_report(&output);
    let checks = section(&report, "android").unwrap()["checks"].as_array().unwrap().clone();
    assert_eq!(find(&checks, "Testing on: phone")["status"], "ok");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn text_report_ends_with_a_summary() {
    let dir = scratch_dir("text");
    let output = z3d(&["doctor"], &dir);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.starts_with("Engine"), "{text}");
    assert!(text.contains("Ready to export for:"), "{text}");

    let _ = fs::remove_dir_all(&dir);
}
