//! The agent layer's commands, end to end, on a new game: z3d starts the game in the
//! background, queries and changes it, undoes, and stops it. Builds a game, so it's slow the
//! first time: `cargo test -p z3d_cli --test agent_commands -- --ignored`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn z3d(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_z3d"))
        .args(args)
        .current_dir(cwd)
        .env_remove("Z3D_ENGINE_DIR")
        .env_remove("Z3D_BEVY_DIR")
        .stdin(Stdio::null())
        .output()
        .expect("z3d should start")
}

fn event(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(text.lines().last().unwrap_or("")).unwrap_or_else(|_| {
        panic!("expected a JSON event; stdout: {text}\nstderr: {}", String::from_utf8_lossy(&output.stderr))
    })
}

/// A fresh folder for one test. The same each run, so the test's game owns its name in the
/// shared build folder and later runs reuse what earlier ones built.
fn scratch_dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-agent-{test}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore = "builds and runs a game in the background; run with `cargo test -p z3d_cli -- --ignored`"]
fn queries_changes_and_undoes_a_background_game() {
    let dir = scratch_dir("queries");
    assert!(z3d(&["new", "agent-probe"], &dir).status.success());
    let game = dir.join("agent-probe");
    let scene_path = game.join("assets/scenes/main.bsn");
    let original = fs::read_to_string(&scene_path).unwrap();

    // No game is running: z3d starts it in the background.
    let found = event(&z3d(&["query", "Spin", "--show", "Spin.speed", "--json"], &game));
    assert_eq!(found["count"], 1, "{found}");
    assert_eq!(found["entities"][0]["address"], "scenes/main.bsn#Cube");
    assert_eq!(found["entities"][0]["values"]["Spin.speed"], "0.8");

    let cube = event(&z3d(&["describe", "Cube", "--json"], &game));
    assert_eq!(cube["written_in"]["file"], "assets/scenes/main.bsn");

    // A change goes into the file, and the running game has it.
    let changed = event(&z3d(&["set", "Cube", "Spin.speed", "2.5", "--json"], &game));
    assert_eq!(changed["file"], "assets/scenes/main.bsn", "{changed}");
    assert!(fs::read_to_string(&scene_path).unwrap().contains("Spin { speed: 2.5 }"));
    let found = event(&z3d(&["query", "Spin", "--show", "Spin.speed", "--json"], &game));
    assert_eq!(found["entities"][0]["values"]["Spin.speed"], "2.5");

    // A change the game can't load is put back, with the game's error.
    let refused = z3d(&["set", "Cube", "Spin.speed", "\"fast\""], &game);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("expected a number"));
    assert!(fs::read_to_string(&scene_path).unwrap().contains("Spin { speed: 2.5 }"), "the file was put back");

    // Undo returns the file to how it was.
    assert!(z3d(&["undo"], &game).status.success());
    assert_eq!(fs::read_to_string(&scene_path).unwrap(), original);

    let stopped = event(&z3d(&["stop", "--json"], &game));
    assert_eq!(stopped["was_running"], true);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "builds and runs a game in the background; run with `cargo test -p z3d_cli -- --ignored`"]
fn checks_a_game_by_itself() {
    let dir = scratch_dir("self-check");
    assert!(z3d(&["new", "check-probe"], &dir).status.success());
    let game = dir.join("check-probe");

    // A new game is in working order.
    let checked = z3d(&["check", "--json"], &game);
    let result = event(&checked);
    assert_eq!(result["ok"], true, "{}\n{}", String::from_utf8_lossy(&checked.stdout), String::from_utf8_lossy(&checked.stderr));
    assert!(checked.status.success());

    // A picture of the game, without a window.
    let shot = event(&z3d(&["shot", "-o", "shot.png", "--json"], &game));
    let picture = fs::read(game.join("shot.png")).unwrap_or_else(|_| panic!("no picture: {shot}"));
    assert!(picture.starts_with(b"\x89PNG") && picture.len() > 2000, "{shot}");

    // A playtest that passes, run twice in fresh games, ending the same both times.
    fs::create_dir_all(game.join("playtests")).unwrap();
    fs::write(
        game.join("playtests/spin.toml"),
        "seed = 3\n\n[[steps]]\nexpect = \"Spin.speed == 0.8\"\ncount = 1\n\n[[steps]]\nseconds = 0.5\n\n[[steps]]\nexpect = \"name:Ball && LinearVelocity.y < -1.0 && Transform.translation.y < 2.5\"\nmessage = \"physics drops the ball\"\n\n[[steps]]\nexpect_none = \"tag:enemy\"\n\n[[steps]]\npress = \"Space\"\n\n[[steps]]\nwait = 10\n\n[[steps]]\nshot = \"spin.png\"\n",
    )
    .unwrap();
    let passed = z3d(&["playtest", "playtests/spin.toml", "--twice", "--json"], &game);
    let summary = event(&passed);
    assert_eq!((summary["passed"].as_bool(), summary["deterministic"].as_bool()), (Some(true), Some(true)), "{summary}");
    assert!(passed.status.success());
    assert!(game.join("playtests/spin.png").is_file());

    // One that fails, at the step that fails.
    fs::write(game.join("playtests/fails.toml"), "[[steps]]\nwait = 2\n\n[[steps]]\nexpect = \"Spin.speed > 5.0\"\nmessage = \"too slow\"\n").unwrap();
    let failed = z3d(&["playtest", "playtests/fails.toml", "--json"], &game);
    let summary = event(&failed);
    assert_eq!((summary["passed"].as_bool(), summary["steps_run"].as_u64()), (Some(false), Some(2)), "{summary}");
    assert_eq!(failed.status.code(), Some(1));

    // Frame times.
    let profile = event(&z3d(&["profile", "--seconds", "1", "--json"], &game));
    assert!(profile["frames"].as_u64().unwrap_or(0) > 10, "{profile}");
    assert!(profile["update_ms"]["p95"].as_f64().is_some(), "{profile}");
    // World, Floor and its collider, Ball, Cube, Light and Camera.
    assert_eq!(profile["scene_entities"], 7, "{profile}");

    // A broken scene file, and a missing model: found, with where.
    fs::write(game.join("assets/scenes/extra.bsn"), "#Extra\nChildren [\n    Spinn { speed: 1.0 }\n    --\n    WorldAssetRoot(\"models/ship.glb#Scene0\")\n]\n").unwrap();
    let checked = z3d(&["check", "--json"], &game);
    let result = event(&checked);
    assert_eq!(checked.status.code(), Some(1), "{result}");
    let problems: Vec<(String, String, u64)> = result["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["kind"].as_str().unwrap().to_string(), p["file"].as_str().unwrap().to_string(), p["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(problems, [("scene".to_string(), "scenes/extra.bsn".to_string(), 3), ("asset".to_string(), "scenes/extra.bsn".to_string(), 5)], "{result}");

    assert!(z3d(&["stop"], &game).status.success());
}
