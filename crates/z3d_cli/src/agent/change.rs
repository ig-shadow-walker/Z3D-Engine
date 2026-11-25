//! Changing scene files from the command line: `z3d set`, `z3d remove` and `z3d spawn`,
//! with `--dry-run`, and `z3d undo` / `z3d redo`.
//!
//! A change goes into the file the entity is written in (the running game says which: a
//! prefab's own parts are written in the prefab), edited in place so the rest of the file
//! stays as it was. The game reloads the file; if it can't load the changed version, the
//! file is put back and the game's error is reported. Each change is recorded in
//! `.z3d/history.json`, for `z3d undo` and `z3d redo`.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use z3d_bsn::Document;

use super::{Session, running_game};
use crate::engine::{Project, Result};
use crate::run::emit;

/// What to change about an entity.
pub enum Change {
    /// `z3d set <address> Component.field.path <value>`.
    SetField { component: String, field: Vec<String>, value: String },
    /// `z3d set <address> "<component>"`: a whole component, replaced or added.
    SetComponent(String),
    /// `z3d remove <address> <Component>`.
    RemoveComponent(String),
    /// `z3d remove <address>`.
    RemoveEntity,
    /// `z3d spawn <parent> "<entity>"`.
    Spawn(String),
}

impl Change {
    fn describe(&self, address: &str) -> String {
        match self {
            Change::SetField { component, field, value } => format!("set {address} {component}.{} {value}", field.join(".")),
            Change::SetComponent(text) => format!("set {address} {text}"),
            Change::RemoveComponent(name) => format!("remove {address} {name}"),
            Change::RemoveEntity => format!("remove {address}"),
            Change::Spawn(text) => format!("spawn {address} {}", text.lines().next().unwrap_or("")),
        }
    }
}

/// `Component.field.path` → (`Component`, [`field`, `path`]). The component part can use
/// `::` (`bevy::prelude::Transform.scale`).
pub fn split_target(target: &str) -> (String, Vec<String>) {
    match target.split_once('.') {
        Some((component, field)) => (component.to_string(), field.split('.').map(str::to_string).collect()),
        None => (target.to_string(), Vec::new()),
    }
}

/// Makes one change. Returns z3d's exit code.
pub fn change(address: &str, change: Change, dry_run: bool, json: bool) -> Result<u8> {
    let (project, session) = running_game()?;
    let described = session.call("z3d.describe", Some(json!({ "address": address })))?;
    let resolved = described["address"].as_str().unwrap_or(address).to_string();
    let written = described["written_in"].as_object().ok_or_else(|| {
        format!("{resolved} wasn't made by a scene file, so there's no file to change. Change it in the game's code.")
    })?;
    let file = written["file"].as_str().unwrap_or_default().to_string();
    let entity_path: Vec<String> = written["path"].as_str().unwrap_or("").split('/').filter(|s| !s.is_empty()).map(str::to_string).collect();
    let scene = resolved.split('#').next().unwrap_or(&resolved).to_string();

    let file_on_disk = project.dir.join(&file);
    let before = fs::read_to_string(&file_on_disk).map_err(|e| format!("Couldn't read {file}: {e}"))?;
    let mut document = Document::parse(&before).map_err(|e| e.display(&file, &before))?;
    let path: Vec<&str> = entity_path.iter().map(String::as_str).collect();
    apply(&mut document, &session, &path, &change).map_err(|e| format!("{file}: {e}"))?;
    let after = document.text().to_string();

    // A prefab's own parts are shared by every entity using the prefab.
    let prefab_note = if file != format!("assets/{scene}") {
        let prefab = file.trim_start_matches("assets/");
        let users = session
            .call("z3d.query", Some(json!({ "query": format!("prefab:\"{prefab}\"") })))
            .ok()
            .and_then(|r| r["count"].as_u64())
            .unwrap_or(0);
        Some(format!("{resolved} is part of the prefab {prefab}, so this changes it for every entity using it ({users} now)"))
    } else {
        None
    };
    let diff = line_diff(&before, &after);
    let description = change.describe(&resolved);

    if dry_run {
        if json {
            emit(json!({ "event": "change", "dry_run": true, "address": resolved, "file": file, "diff": diff, "note": prefab_note }));
        } else {
            println!("Would change {file}:");
            print_diff(&diff);
            if let Some(note) = &prefab_note {
                println!("Note: {note}.");
            }
        }
        return Ok(0);
    }

    write_and_wait(&session, &scene, &file_on_disk, &before, &after)?;
    History::record(&project.dir, &description, vec![FileChange { path: file.clone(), before, after }])?;
    if json {
        emit(json!({ "event": "change", "dry_run": false, "address": resolved, "file": file, "diff": diff, "note": prefab_note }));
    } else {
        println!("Changed {file}:");
        print_diff(&diff);
        if let Some(note) = &prefab_note {
            println!("Note: {note}.");
        }
    }
    Ok(0)
}

fn apply(document: &mut Document, session: &Session, path: &[&str], change: &Change) -> Result<()> {
    let edit = |e: z3d_bsn::EditError| e.0;
    match change {
        Change::SetComponent(text) => document.set_component(path, text).map_err(edit),
        Change::RemoveComponent(name) => document.remove_component(path, name).map_err(edit),
        Change::RemoveEntity => document.remove_entity(path).map_err(edit),
        Change::Spawn(text) => document.add_child(path, text).map_err(edit),
        Change::SetField { component, field, value } => set_field(document, session, path, component, field, value),
    }
}

/// Sets a field. When the field (or the part of the path leading to it, or the whole
/// component) isn't written in the file yet, it's added with only that field, so everything
/// else keeps its value.
fn set_field(document: &mut Document, session: &Session, path: &[&str], component: &str, field: &[String], value: &str) -> Result<()> {
    let fields: Vec<&str> = field.iter().map(String::as_str).collect();
    let first_error = match document.set_field(path, component, &fields, value) {
        Ok(()) => return Ok(()),
        Err(e) => e.0,
    };
    if first_error.contains("isn't written with named fields") || first_error.contains("no child named") || first_error.contains("several children") {
        return Err(first_error);
    }
    // The type names along the path, to write the missing part.
    let types = session.call("z3d.field_types", Some(json!({ "component": component, "field": field.join(".") })))?;
    let levels: Vec<(String, String)> = types["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|level| (level["name"].as_str().unwrap_or("").to_string(), level["type"].as_str().unwrap_or("").to_string()))
        .collect();
    for written in (1..fields.len()).rev() {
        let mut attempt = document.clone();
        let inner = {
            let mut text = value.to_string();
            for index in (written..levels.len() - 1).rev() {
                text = format!("{} {{ {}: {text} }}", levels[index].1, levels[index + 1].0);
            }
            text
        };
        if attempt.set_field(path, component, &fields[..written], &inner).is_ok() {
            *document = attempt;
            return Ok(());
        }
    }
    // The component isn't written for this entity: add it with just this field.
    let mut text = value.to_string();
    for index in (0..levels.len().saturating_sub(1)).rev() {
        text = format!("{} {{ {}: {text} }}", levels[index].1, levels[index + 1].0);
    }
    let component_text = format!("{} {{ {}: {text} }}", types["component"].as_str().unwrap_or(component), levels.first().map(|l| l.0.as_str()).unwrap_or(""));
    document.set_component(path, &component_text).map_err(|e| e.0)
}

/// Writes the file, then waits for the game to load the scene again. If it can't, the
/// file is put back and the game's error returned.
fn write_and_wait(session: &Session, scene: &str, file: &Path, before: &str, after: &str) -> Result<()> {
    let version = scene_version(session, scene)?;
    fs::write(file, after).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    match wait_for_load(session, scene, version)? {
        Loaded::Yes => Ok(()),
        Loaded::Failed(error) => {
            let version = scene_version(session, scene)?;
            let _ = fs::write(file, before);
            let _ = wait_for_load(session, scene, version);
            Err(format!("The game couldn't load the changed scene, so the change was undone:\n{error}"))
        }
        Loaded::NotReloaded => {
            eprintln!(
                "The file was changed, but the game didn't reload it within a few seconds. Games started with \
                 `z3d run` reload changed scene files; this one may have been built another way."
            );
            Ok(())
        }
    }
}

enum Loaded {
    Yes,
    Failed(String),
    NotReloaded,
}

/// Every scene's load count and error, by file.
fn all_versions(session: &Session) -> std::collections::HashMap<String, (u64, Option<String>)> {
    let status = session.call("z3d.scene_status", Some(json!({}))).unwrap_or(Value::Null);
    status["files"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(file, s)| (file.clone(), (s["version"].as_u64().unwrap_or(0), s["error"]["text"].as_str().map(str::to_string))))
        .collect()
}

fn scene_version(session: &Session, scene: &str) -> Result<u64> {
    Ok(session.call("z3d.scene_status", Some(json!({ "file": scene })))?["version"].as_u64().unwrap_or(0))
}

fn wait_for_load(session: &Session, scene: &str, version: u64) -> Result<Loaded> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        let status = session.call("z3d.scene_status", Some(json!({ "file": scene })))?;
        if status["version"].as_u64().unwrap_or(0) > version {
            return Ok(match status["error"]["text"].as_str() {
                Some(text) => Loaded::Failed(text.to_string()),
                None => Loaded::Yes,
            });
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(Loaded::NotReloaded)
}

/// The lines that differ, as `(line number, "-" or "+", text)`.
fn line_diff(before: &str, after: &str) -> Vec<Value> {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev()).take_while(|(a, b)| a == b).count();
    let mut lines = Vec::new();
    for (index, line) in old[prefix..old.len() - suffix].iter().enumerate() {
        lines.push(json!({ "line": prefix + index + 1, "change": "-", "text": line }));
    }
    for (index, line) in new[prefix..new.len() - suffix].iter().enumerate() {
        lines.push(json!({ "line": prefix + index + 1, "change": "+", "text": line }));
    }
    lines
}

fn print_diff(diff: &[Value]) {
    for line in diff {
        println!("{:>5} {} {}", line["line"], line["change"].as_str().unwrap_or(" "), line["text"].as_str().unwrap_or(""));
    }
}

/// One file's text before and after a change.
#[derive(Serialize, Deserialize, Debug, Clone)]
struct FileChange {
    /// Relative to the game's folder.
    path: String,
    before: String,
    after: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Entry {
    description: String,
    files: Vec<FileChange>,
}

/// `.z3d/history.json`: changes made with z3d, for undo and redo.
#[derive(Serialize, Deserialize, Default, Debug)]
struct History {
    done: Vec<Entry>,
    undone: Vec<Entry>,
}

/// How many changes are kept.
const HISTORY_SIZE: usize = 200;

impl History {
    fn file(project: &Path) -> PathBuf {
        project.join(".z3d").join("history.json")
    }

    fn load(project: &Path) -> Self {
        fs::read_to_string(Self::file(project)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn save(&self, project: &Path) -> Result<()> {
        let path = Self::file(project);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        }
        fs::write(&path, serde_json::to_string(self).unwrap_or_default()).map_err(|e| format!("Couldn't write {}: {e}", path.display()))
    }

    fn record(project: &Path, description: &str, files: Vec<FileChange>) -> Result<()> {
        let mut history = Self::load(project);
        history.done.push(Entry { description: description.to_string(), files });
        history.undone.clear();
        if history.done.len() > HISTORY_SIZE {
            history.done.remove(0);
        }
        history.save(project)
    }
}

/// `z3d undo` (or `redo` with `redo: true`): puts back the last change made with z3d.
pub fn undo(redo: bool, json: bool) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let mut history = History::load(&project.dir);
    let word = if redo { "redo" } else { "undo" };
    let Some(entry) = (if redo { history.undone.pop() } else { history.done.pop() }) else {
        return Err(format!("There's nothing to {word}."));
    };
    // Only when the files are still as the change left them (or as undo left them).
    for change in &entry.files {
        let expected = if redo { &change.before } else { &change.after };
        let current = fs::read_to_string(project.dir.join(&change.path)).unwrap_or_default();
        if &current != expected {
            return Err(format!(
                "{} has changed since `{}`, so it can't be {word}ne safely. Change it back by hand, or edit it directly.",
                change.path, entry.description
            ));
        }
    }
    // When the game is running, wait for it to reload the scenes these files are part of.
    let session = super::Session::find(&project);
    let versions = session.as_ref().map(all_versions);
    for change in &entry.files {
        let text = if redo { &change.after } else { &change.before };
        let path = project.dir.join(&change.path);
        fs::write(&path, text).map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    }
    if let (Some(session), Some(versions)) = (&session, versions) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            let now = all_versions(session);
            let changed: Vec<&String> = now.keys().filter(|file| now[*file].0 > versions.get(*file).map_or(0, |v| v.0)).collect();
            if !changed.is_empty() {
                for file in changed {
                    if let Some(error) = &now[file].1 {
                        eprintln!("The game couldn't load {file} after this: {error}");
                    }
                }
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    if redo { history.done.push(entry.clone()) } else { history.undone.push(entry.clone()) }
    history.save(&project.dir)?;
    let files: Vec<&str> = entry.files.iter().map(|f| f.path.as_str()).collect();
    if json {
        emit(json!({ "event": word, "change": entry.description, "files": files }));
    } else {
        println!("{}: {} ({})", if redo { "Redone" } else { "Undone" }, entry.description, files.join(", "));
    }
    Ok(0)
}
