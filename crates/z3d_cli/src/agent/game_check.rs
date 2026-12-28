//! `z3d check`: is the game in working order? Its settings file is valid, its code builds,
//! every scene file loads (with only components, fields and values the game has), and every
//! asset file the scenes name exists.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::running_game;
use crate::engine::{Project, Result};
use crate::run::{self, BuildProfile, emit};

/// A problem found, as `file:line:column: message` and help.
struct Problem {
    text: String,
    json: Value,
}

impl Problem {
    fn plain(kind: &str, file: &str, message: String) -> Self {
        Problem { text: message.clone(), json: json!({ "kind": kind, "file": file, "message": message }) }
    }
}

pub fn check(json: bool) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let mut problems: Vec<Problem> = Vec::new();
    let mut passed: Vec<String> = Vec::new();

    // 1. z3d.toml.
    let settings_ok = match crate::settings::Settings::read(&project) {
        Ok(settings) => {
            passed.push("z3d.toml is valid".into());
            // What the physics engine choice means for the game (PhysX: NVIDIA only).
            if let Some(physics) = &settings.physics {
                crate::physics::notices(physics, json);
            }
            // The fonts [text] names.
            let fonts = settings.font_files();
            let missing: Vec<&String> = fonts.iter().filter(|f| !project.dir.join("assets").join(f).is_file()).collect();
            for file in &missing {
                let message = format!("[text] names the font `{file}`, which isn't there (font paths are relative to the assets/ folder)");
                problems.push(Problem::plain("asset", crate::settings::FILE, message));
            }
            if missing.is_empty() && !fonts.is_empty() {
                passed.push(format!("{} font file{} named in [text] exist", fonts.len(), plural(fonts.len())));
            }
            // The game's own looks and their shaders.
            let (look_problems, notes, shaders) = crate::looks::check(&project, &settings);
            let own = settings.looks.iter().filter(|l| !l.preset).count();
            if look_problems.is_empty() && (own > 0 || shaders > 0) {
                passed.push(format!("{own} look file{} and {shaders} shader{} are valid", plural(own), plural(shaders)));
            }
            for note in notes {
                if !json {
                    eprintln!("Note: {note}");
                }
            }
            for p in look_problems {
                let place = match (p.line, p.column) {
                    (Some(line), Some(column)) => format!("{}:{line}:{column}", p.file),
                    (Some(line), None) => format!("{}:{line}", p.file),
                    _ => p.file.clone(),
                };
                problems.push(Problem { text: format!("{place}: {}", p.message), json: json!({ "kind": "look", "file": p.file, "line": p.line, "column": p.column, "message": p.message }) });
            }
            true
        }
        Err(message) => {
            problems.push(Problem::plain("settings", crate::settings::FILE, message));
            false
        }
    };

    // 2. Scene files' syntax, which needs no build.
    let mut scenes = Vec::new();
    scene_files(&project.dir.join("assets"), "", ".bsn", &mut scenes);
    scenes.sort();
    let mut syntax = Vec::new();
    for (path, source) in &scenes {
        if let Err(error) = z3d_bsn::parse(source) {
            let place = z3d_bsn::location(source, error.span.start);
            syntax.push(Problem {
                text: error.display(path, source),
                json: json!({ "kind": "scene", "file": path, "line": place.line, "column": place.column, "message": error.message, "help": error.help }),
            });
        }
    }

    // 3. The code builds (as `z3d run` builds it, so the next run starts at once).
    let mut built = false;
    if settings_ok {
        let (project, engine) = run::prepare(json)?;
        let profile = BuildProfile {
            release: false,
            target: None,
            extra_args: vec!["--features".into(), "z3d_engine/dev".into()],
            env: Vec::new(),
            shared_library: false,
            final_args: Vec::new(),
            trim_reflection: false,
        };
        let outcome = run::build(&project, &engine, &profile, json)?;
        if outcome.success {
            built = true;
            passed.push("the code builds".into());
        } else {
            run::report_build(&outcome, json);
            for pack in &outcome.broken_packs {
                problems.push(Problem { text: format!("The {} pack doesn't build with engine {} (what to do is above).", pack.name, pack.engine), json: json!({ "kind": "pack", "pack": pack.name, "message": pack.message }) });
            }
            if outcome.broken_packs.is_empty() {
                let message = "the code doesn't build (the compiler's errors are above)";
                problems.push(Problem { text: "The game's code doesn't build (the compiler's errors are above).".to_string(), json: json!({ "kind": "build", "message": message }) });
            }
        }
    }

    // The game reads the rest of z3d.toml itself as it starts ([input], [audio], [text],
    // [navigation]): a mistake there stops it, and is a settings problem.
    let mut game_ok = built;
    if built && let Err(error) = running_game() {
        if !error.starts_with("z3d.toml") {
            return Err(error);
        }
        game_ok = false;
        let line: Option<u64> = error.strip_prefix("z3d.toml:").and_then(|rest| rest.split(':').next()).and_then(|n| n.parse().ok());
        problems.push(Problem { text: error.clone(), json: json!({ "kind": "settings", "file": crate::settings::FILE, "line": line, "message": error }) });
    }

    // 4. Scene files load, in the game (it knows the components), and 5. their assets exist.
    if game_ok && !scenes.is_empty() {
        let (_, session) = running_game()?;
        let files: Vec<Value> = scenes.iter().map(|(path, source)| json!({ "path": path, "source": source })).collect();
        let result = session.call("z3d.check", Some(json!({ "files": files })))?;
        let mut seen = Vec::new();
        let mut failed = 0;
        for file in result["files"].as_array().into_iter().flatten() {
            let errors = file["errors"].as_array().cloned().unwrap_or_default();
            if !errors.is_empty() {
                failed += 1;
            }
            for error in &errors {
            // A broken file is reported once, not again for each file including it.
                let text = error["text"].as_str().unwrap_or("").to_string();
                if seen.contains(&text) {
                    continue;
                }
                seen.push(text.clone());
                let mut entry = error.clone();
                entry["kind"] = json!("scene");
                entry.as_object_mut().map(|o| o.remove("text"));
                problems.push(Problem { text, json: entry });
            }
        }
        if failed == 0 {
            passed.push(format!("{} scene file{} load{}", scenes.len(), plural(scenes.len()), if scenes.len() == 1 { "s" } else { "" }));
        }
        let mut missing = 0;
        let assets = result["assets"].as_array().cloned().unwrap_or_default();
        for asset in &assets {
            let path = asset["path"].as_str().unwrap_or("");
            if path.contains("://") {
                continue;
            }
            // `models/ship.glb#Scene0` is a part of models/ship.glb.
            let file = path.split('#').next().unwrap_or(path);
            if !project.dir.join("assets").join(file).is_file() {
                missing += 1;
                let (scene, line, column) = (asset["file"].as_str().unwrap_or("?"), &asset["line"], &asset["column"]);
                let message = format!("there's no asset file `{file}` (asset paths are relative to the assets/ folder)");
                problems.push(Problem {
                    text: format!("{scene}:{line}:{column}: {message}"),
                    json: json!({ "kind": "asset", "file": scene, "line": line, "column": column, "message": message, "asset": file }),
                });
            }
        }
        if missing == 0 && !assets.is_empty() {
            passed.push(format!("{} asset file{} named in scenes exist{}", assets.len(), plural(assets.len()), if assets.len() == 1 { "s" } else { "" }));
        }
    }

    // 6. Animation, effect and cloth files read, and the files they name exist.
    for (extension, method, what) in [(".anim.toml", "z3d.anim_check", "animation"), (".fx.toml", "z3d.fx_check", "effect"), (".cloth.toml", "z3d.cloth_check", "cloth")] {
    let mut animations = Vec::new();
    scene_files(&project.dir.join("assets"), "", extension, &mut animations);
    if game_ok && !animations.is_empty() {
        let (_, session) = running_game()?;
        let files: Vec<Value> = animations.iter().map(|(path, source)| json!({ "path": path, "source": source })).collect();
        let result = session.call(method, Some(json!({ "files": files })))?;
        let before = problems.len();
        for file in result["files"].as_array().into_iter().flatten() {
            let path = file["path"].as_str().unwrap_or("?");
            if let Some(error) = file["error"].as_str() {
                problems.push(Problem { text: format!("{path}: {error}"), json: json!({ "kind": what, "file": path, "message": error }) });
            }
            for named in file["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str()) {
                if !project.dir.join("assets").join(named).is_file() {
                    let message = format!("there's no file `{named}` (paths are relative to the assets/ folder)");
                    problems.push(Problem { text: format!("{path}: {message}"), json: json!({ "kind": "asset", "file": path, "message": message, "asset": named }) });
                }
            }
        }
        if problems.len() == before {
            passed.push(format!("{} {what} file{} read, with the files they name", animations.len(), plural(animations.len())));
        }
    }
    }
    if !game_ok {
        // Without the game, only the syntax could be checked.
        if syntax.is_empty() && !scenes.is_empty() {
            passed.push(format!("{} scene file{} read without syntax errors (their components weren't checked, as the code doesn't build)", scenes.len(), plural(scenes.len())));
        }
        problems.extend(syntax);
    }

    if json {
        emit(json!({
            "event": "check",
            "ok": problems.is_empty(),
            "passed": passed,
            "problems": problems.iter().map(|p| p.json.clone()).collect::<Vec<_>>(),
        }));
    } else {
        for line in &passed {
            println!("ok  {line}");
        }
        for problem in &problems {
            eprintln!("{}\n", problem.text);
        }
        if problems.is_empty() {
            println!("{} is in working order.", project.name);
        } else {
            println!("{} problem{} found.", problems.len(), plural(problems.len()));
        }
    }
    Ok(if problems.is_empty() { 0 } else { 1 })
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Every `.bsn` file under `dir`, as (asset path, text).
fn scene_files(dir: &Path, prefix: &str, extension: &str, found: &mut Vec<(String, String)>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let asset_path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        if path.is_dir() {
            scene_files(&path, &asset_path, extension, found);
        } else if name.ends_with(extension) {
            // A file that isn't text is reported as a problem by the parse.
            let text = fs::read_to_string(&path).unwrap_or_else(|_| "\u{0}".into());
            found.push((asset_path, text));
        }
    }
}
