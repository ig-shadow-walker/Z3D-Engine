//! `z3d engine upgrade`: moves one game to z3d's current engine.
//!
//! A game stays on the engine it was made with (its Cargo.toml says which; see
//! `engine::game_engine`), so a new z3d never breaks it. This tries the game with the new
//! engine: its packs that have a newer version for that engine move too (a pack's fix for an
//! engine often needs that engine), and the game is built. When it doesn't build, z3d says
//! whether it's a pack or the game's own code, and puts everything back. Afterwards
//! `--undo` goes back too, for a game that builds but doesn't look or play right.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;
use toml_edit::DocumentMut;

use crate::engine::{self, Engine, GameEngine, Project, Result};
use crate::packs::{self, Listed};
use crate::run::{self, emit};

/// Files the move changes, besides the packs' own.
const FILES: [&str; 6] = ["Cargo.toml", "Cargo.lock", "z3d.toml", ".cargo/config.toml", "src/lib.rs", packs::PACKS_RS];

/// What the game had before its last upgrade, for `--undo` (written before anything changes,
/// so it's there after an interrupted one too).
#[derive(Serialize, Deserialize)]
struct Before {
    engine: String,
    packs: BTreeMap<String, Listed>,
    /// Cargo.lock's text: the exact version of every library.
    lock: Option<String>,
}

fn before_file(dir: &Path) -> PathBuf {
    dir.join(".z3d/engine-before.json")
}

fn here() -> Result<Project> {
    let cwd = env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    if crate::threejs::is_game(&project.dir) {
        return Err("A three.js game has its own copy of z3d's runtime (src/z3d/), which changes only with `z3d skills update`.".into());
    }
    Ok(project)
}

fn set_engine(dir: &Path, version: &str) -> Result<()> {
    let path = dir.join("Cargo.toml");
    let text = fs::read_to_string(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("Cargo.toml isn't valid TOML: {e}"))?;
    packs::set_engine_version(&mut doc, version);
    fs::write(&path, doc.to_string()).map_err(|e| format!("Couldn't write {}: {e}", path.display()))
}

/// `z3d engine upgrade`. With `keep`, a game that doesn't build stays on the new engine.
pub fn upgrade(keep: bool, json: bool) -> Result<u8> {
    let project = here()?;
    let dir = &project.dir;
    let own = engine::own_version()?;
    let from = match engine::game_engine_for_upgrade(dir)? {
        GameEngine::Older(version) => version,
        GameEngine::Own(_) => {
            if json {
                emit(json!({ "event": "engine_upgrade", "engine": own.to_string(), "changed": false }));
            } else {
                println!("{} is already built with this z3d's engine ({own}). `z3d upgrade` looks for a newer z3d.", project.name);
            }
            return Ok(0);
        }
    };
    let before = Before { engine: from.to_string(), packs: packs::listed(dir)?, lock: fs::read_to_string(dir.join("Cargo.lock")).ok() };
    let files: Vec<(PathBuf, Option<Vec<u8>>)> = FILES.iter().map(|f| dir.join(f)).map(|f| (f.clone(), fs::read(&f).ok())).collect();
    let note = before_file(dir);
    let _ = fs::create_dir_all(note.parent().unwrap());
    fs::write(&note, serde_json::to_string_pretty(&before).unwrap()).map_err(|e| format!("Couldn't write {}: {e}", note.display()))?;
    if !json {
        eprintln!("Trying {} with engine {own} (it's on {from})...", project.name);
    }

    let tried = try_engine(&project, &own.to_string(), json);
    let (updated, broken, problem) = match tried {
        Ok((updated, outcome)) if outcome.success => (updated, Vec::new(), None),
        Ok((updated, outcome)) => {
            run::report_build(&outcome, json);
            let problem = if outcome.broken_packs.is_empty() {
                format!("{}'s own code doesn't build with engine {own} (the errors are above)", project.name)
            } else {
                let names: Vec<&str> = outcome.broken_packs.iter().map(|p| p.name.as_str()).collect();
                format!("{} doesn't build with engine {own}, because of {} ({})", project.name, if names.len() == 1 { "a pack" } else { "its packs" }, names.join(", "))
            };
            (updated, outcome.broken_packs, Some(problem))
        }
        Err(problem) => (Vec::new(), Vec::new(), Some(problem)),
    };
    let restored = problem.is_some() && !keep;
    if restored {
        put_back(&project, &before, json)?;
        // Exactly as they were, their layout and Cargo.lock included.
        for (path, bytes) in &files {
            let done = match bytes {
                Some(bytes) => fs::write(path, bytes),
                None if path.exists() => fs::remove_file(path),
                None => Ok(()),
            };
            done.map_err(|e| format!("Couldn't put {} back: {e}", path.display()))?;
        }
        let _ = fs::remove_file(&note);
    }
    if json {
        emit(json!({
            "event": "engine_upgrade", "from": from.to_string(), "to": own.to_string(), "changed": !restored, "builds": problem.is_none(),
            "problem": problem, "broken_packs": broken, "packs_updated": updated,
            "packs_untested": if restored { Vec::new() } else { packs::ensure_game(&project, true)?.iter().filter(|p| !p.tested()).map(|p| p.name().to_string()).collect() },
        }));
    } else if let Some(problem) = &problem {
        eprintln!("\n{problem}.");
        if restored {
            eprintln!("{} is back on engine {from}, as it was.", project.name);
            if broken.is_empty() {
                eprintln!("`z3d engine upgrade --keep` moves it anyway, to fix the code there.");
            }
        } else {
            eprintln!("{} stays on engine {own} (--keep). `z3d engine upgrade --undo` goes back to {from}.", project.name);
        }
    } else {
        println!("{} now builds with engine {own} (it was on {from}).", project.name);
        for pack in &updated {
            println!("  pack: {pack}");
        }
        packs::note_untested(&packs::ensure_game(&project, false)?, false);
        println!("Building isn't everything: play it (`z3d check`, `z3d run`). `z3d engine upgrade --undo` goes back to {from}.");
    }
    Ok(if problem.is_none() { 0 } else { 1 })
}

fn try_engine(project: &Project, version: &str, json: bool) -> Result<(Vec<String>, run::BuildOutcome)> {
    set_engine(&project.dir, version)?;
    let updated = packs::follow_engine(project, json)?;
    // Linked here, so `prepare` doesn't also say which packs aren't tested with it: that's
    // said at the end, once it's known whether they build.
    project.link(&Engine::for_game(&project.dir)?)?;
    let (project, engine) = run::prepare(json)?;
    let profile = run::BuildProfile {
        release: false,
        target: None,
        // As `z3d run` builds it, so the next run starts at once.
        extra_args: vec!["--features".into(), "z3d_engine/dev".into()],
        env: Vec::new(),
        shared_library: false,
        final_args: Vec::new(),
        trim_reflection: false,
    };
    Ok((updated, run::build(&project, &engine, &profile, json)?))
}

/// The engine and packs the game had, with the packs' files.
fn put_back(project: &Project, before: &Before, json: bool) -> Result<()> {
    set_engine(&project.dir, &before.engine)?;
    packs::set_all(project, &before.packs, json)?;
    if let Some(lock) = &before.lock {
        fs::write(project.dir.join("Cargo.lock"), lock).map_err(|e| format!("Couldn't put Cargo.lock back: {e}"))?;
    }
    Ok(())
}

/// `z3d engine upgrade --undo`.
pub fn undo(json: bool) -> Result<u8> {
    let project = here()?;
    let note = before_file(&project.dir);
    let text = fs::read_to_string(&note).map_err(|_| format!("{} hasn't been moved to another engine on this computer, so there's nothing to undo.", project.name))?;
    let before: Before = serde_json::from_str(&text).map_err(|e| format!("{} can't be read: {e}", note.display()))?;
    put_back(&project, &before, json)?;
    let _ = fs::remove_file(&note);
    if json {
        emit(json!({ "event": "engine_upgrade_undone", "engine": before.engine, "packs": before.packs }));
    } else {
        println!("{} is back on engine {}, with the packs it had.", project.name, before.engine);
    }
    Ok(0)
}
