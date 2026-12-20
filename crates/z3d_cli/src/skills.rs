//! The instructions z3d gives coding agents in every game: `AGENTS.md`'s z3d part, and one
//! skill per area (open Agent Skills format: a folder with a `SKILL.md`, and the longer
//! guides it points to in `references/`, which an agent reads only when it needs them).
//!
//! Where each agent finds them:
//! - `AGENTS.md`: Codex; Claude Code (when the game has no `CLAUDE.md`); Gemini CLI through
//!   `.gemini/settings.json`'s `context.fileName`, which z3d sets.
//! - Skills: `.agents/skills/` (Codex, Gemini CLI) and `.claude/skills/` (Claude Code).
//!
//! The skills are compiled into z3d, so they match the engine z3d builds with. Each file z3d
//! writes records a hash of what it wrote (in the skill's frontmatter, in AGENTS.md's start
//! marker): `z3d skills update` replaces only what nobody has changed since, unless --force.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::engine::Result;

/// One skill: its name (its folder's), its SKILL.md, its reference files and its other files
/// (pictures) as written in the engine.
pub struct Skill {
    pub name: &'static str,
    pub source: &'static str,
    pub references: &'static [Reference],
    pub files: &'static [SkillFile],
}

/// A file a skill carries as it is, such as a reference picture: `references/<name>`.
pub struct SkillFile {
    pub name: &'static str,
    pub bytes: &'static [u8],
}

/// A longer guide a skill points to: `references/<name>` in its folder.
pub struct Reference {
    pub name: &'static str,
    pub source: &'static str,
}

macro_rules! skills {
    ($($name:literal $([$($reference:literal),* $(,)?])? $({$($file:literal),* $(,)?})?),* $(,)?) => {
        &[$(Skill {
            name: $name,
            source: include_str!(concat!("../../../templates/skills/", $name, "/SKILL.md")),
            references: &[$($(Reference {
                name: $reference,
                source: include_str!(concat!("../../../templates/skills/", $name, "/references/", $reference)),
            }),*)?],
            files: &[$($(SkillFile {
                name: $file,
                bytes: include_bytes!(concat!("../../../templates/skills/", $name, "/references/", $file)),
            }),*)?],
        }),*]
    };
}

/// Every skill, in the order AGENTS.md lists them: the engine's areas, then the families of
/// game-making craft (`z3d-aaa-*`: 3D games at a premium bar), then three.js games' own
/// (`z3d-threejs-*`), then the ones both kinds of game get: the Zetta 3D connection
/// (`z3d-zetta`) and designing assets before making them (`z3d-concept-*`).
pub const SKILLS: &[Skill] = skills![
    "z3d-project",
    "z3d-scenes",
    "z3d-code",
    "z3d-systems" ["telekinesis.md"],
    "z3d-testing",
    "z3d-physics",
    "z3d-render",
    "z3d-input",
    "z3d-audio",
    "z3d-ui",
    "z3d-saves",
    "z3d-animation",
    "z3d-particles",
    "z3d-navigation",
    "z3d-terrain",
    "z3d-cloth",
    "z3d-lighting-2d",
    "z3d-export",
    "z3d-aaa-director" ["progress-notes.md", "license.md"],
    "z3d-aaa-design" ["game-feel.md", "genre-design.md"],
    "z3d-aaa-art" ["authoring-recipes.md", "technical-art.md", "scorecard.md"],
    "z3d-aaa-vfx" ["vfx-recipes.md"],
    "z3d-aaa-ui" ["ui-patterns.md"],
    "z3d-aaa-qa" ["evidence.md"],
    "z3d-aaa-debug",
    "z3d-threejs-director" ["progress-notes.md", "license.md"],
    "z3d-threejs-project",
    "z3d-threejs-gameplay" ["game-feel.md", "genre-design.md", "physics.md"],
    "z3d-threejs-systems" ["telekinesis.md"],
    "z3d-threejs-render" ["art.md", "materials.md"] {"scorecard-1.jpg", "scorecard-2.jpg", "scorecard-3.jpg"},
    "z3d-threejs-vfx" ["vfx-kit.md", "vfx-architecture.md", "vfx-recipes.md"],
    "z3d-threejs-ui" ["ui-patterns.md"],
    "z3d-threejs-audio",
    "z3d-threejs-terrain",
    "z3d-threejs-navigation",
    "z3d-threejs-physics",
    "z3d-threejs-cloth",
    "z3d-threejs-qa" ["evidence.md", "debug.md"],
    "z3d-zetta" ["generating.md", "refining.md", "images.md", "library.md", "pipelines.md", "account-errors.md"],
    "z3d-meshy" ["commands.md"],
    "z3d-tripo" ["recipes.md"],
    "z3d-concept-style",
    "z3d-concept-character",
    "z3d-concept-environment",
    "z3d-concept-prop",
];

/// The files z3d writes for a skill, relative to its folder: SKILL.md, then its references and
/// other files.
pub fn skill_files(skill: &Skill) -> Vec<(String, Vec<u8>)> {
    let mut files = vec![("SKILL.md".to_string(), skill_file(skill).into_bytes())];
    for reference in skill.references {
        files.push((format!("references/{}", reference.name), reference_file(reference).into_bytes()));
    }
    for file in skill.files {
        files.push((format!("references/{}", file.name), file.bytes.to_vec()));
    }
    files
}

/// The kind of game: a Z3D game (Rust, z3d's engine) or a three.js game (TypeScript, made
/// for the web). Each gets its own AGENTS.md and skills.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Z3d,
    Threejs,
}

impl Kind {
    /// The kind of the game in `dir`.
    pub fn of(dir: &Path) -> Kind {
        if crate::threejs::is_game(dir) { Kind::Threejs } else { Kind::Z3d }
    }

    /// Whether a game of this kind gets `skill`. The Zetta 3D connection and the concept skills
    /// (`z3d-zetta`, `z3d-concept-*`) work the same in both kinds of game, so both get them.
    fn has(self, skill: &Skill) -> bool {
        shared(skill.name) || skill.name.starts_with("z3d-threejs-") == (self == Kind::Threejs)
    }

    fn template(self) -> &'static str {
        match self {
            Kind::Z3d => AGENTS_TEMPLATE,
            Kind::Threejs => THREEJS_AGENTS_TEMPLATE,
        }
    }
}

/// A skill both kinds of game get: designing assets, and making them with Zetta 3D (z3d's own
/// service, first) or with Meshy or Tripo on the person's own key.
pub fn shared(name: &str) -> bool {
    name == "z3d-zetta" || name == "z3d-meshy" || name == "z3d-tripo" || name.starts_with("z3d-concept-")
}

/// The skills a game of `kind` gets.
pub fn skills_for(kind: Kind) -> impl Iterator<Item = &'static Skill> {
    SKILLS.iter().filter(move |s| kind.has(s))
}

/// The folders agents read skills from, in a game.
pub const SKILL_FOLDERS: &[&str] = &[".agents/skills", ".claude/skills"];

pub const AGENTS_TEMPLATE: &str = include_str!("../../../templates/game/AGENTS.md.tmpl");
pub const THREEJS_AGENTS_TEMPLATE: &str = include_str!("../../../templates/threejs/AGENTS.md.tmpl");
const START: &str = "<!-- z3d:start";
const END: &str = "<!-- z3d:end -->";

fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn short_hash(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// A skill's file as z3d writes it: its frontmatter gains the z3d version and a hash of the
/// rest, so an edit shows.
pub fn skill_file(skill: &Skill) -> String {
    let (front, body) = split_frontmatter(skill.source).expect("skills have frontmatter (a test checks)");
    let unsigned = format!("---\n{front}\nmetadata:\n  z3d-version: \"{}\"\n  z3d-hash: \"\"\n---\n{body}", version());
    let hash = short_hash(&unsigned);
    unsigned.replace("  z3d-hash: \"\"", &format!("  z3d-hash: \"{hash}\""))
}

/// A reference file as z3d writes it: a first line with the z3d version and a hash of the
/// rest, so an edit shows (reference files have no frontmatter).
pub fn reference_file(reference: &Reference) -> String {
    let unsigned = format!("<!-- z3d-version: \"{}\" z3d-hash: \"\" -->\n{}", version(), reference.source);
    let hash = short_hash(&unsigned);
    unsigned.replacen("z3d-hash: \"\"", &format!("z3d-hash: \"{hash}\""), 1)
}

/// A file of z3d's runtime in a three.js game (src/z3d/) as z3d writes it: a first line with
/// the z3d version and a hash of the rest, so an edit shows.
pub fn runtime_file(source: &str) -> String {
    let unsigned = format!("// z3d-version: \"{}\" z3d-hash: \"\"\n{source}", version());
    let hash = short_hash(&unsigned);
    unsigned.replacen("z3d-hash: \"\"", &format!("z3d-hash: \"{hash}\""), 1)
}

/// A SKILL.md's frontmatter (without the `---` lines) and the rest.
pub fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---\n")?;
    Some((&rest[..end], &rest[end + 5..]))
}

/// What a file z3d wrote looks like now.
#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The same as this z3d would write.
    Current,
    /// Written by another z3d version, and not changed since.
    Older,
    /// Changed since z3d wrote it.
    Edited,
    /// Not there.
    Missing,
}

/// The hash a file records, and whether its contents still match it.
fn recorded(text: &str, field: &str) -> Option<(String, bool)> {
    let start = text.find(field)? + field.len();
    let hash: String = text[start..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    let unsigned = text.replacen(&format!("{field}{hash}"), field, 1);
    let matches = short_hash(&unsigned) == hash;
    Some((hash, matches))
}

fn file_state(path: &Path, expected: impl AsRef<[u8]>) -> State {
    let Ok(bytes) = fs::read(path) else { return State::Missing };
    if bytes == expected.as_ref() {
        return State::Current;
    }
    // A picture (no hash to tell an edit from an older z3d's): z3d's own, from another version.
    let Ok(text) = String::from_utf8(bytes) else { return State::Older };
    if text.as_bytes() == expected.as_ref() {
        return State::Current;
    }
    match recorded(&text, "z3d-hash: \"") {
        Some((_, true)) => State::Older,
        _ => State::Edited,
    }
}

/// AGENTS.md's z3d part, for this z3d: the template's, with the skills named.
fn agents_block(kind: Kind) -> String {
    let template = kind.template();
    let start = template.find(START).expect("the template has a start marker");
    let end = template.find(END).expect("the template has an end marker") + END.len();
    let block = &template[start..end];
    let list = |keep: &dyn Fn(&str) -> bool| -> String {
        let names: Vec<String> = skills_for(kind).filter(|s| keep(s.name)).map(|s| format!("`{}`", s.name)).collect();
        names.join(", ")
    };
    let block = block
        .replace("{{skills}}", &list(&|n| !n.starts_with("z3d-aaa-") && !shared(n)))
        .replace("{{aaa_skills}}", &list(&|n| n.starts_with("z3d-aaa-")))
        .replace("{{concept_skills}}", &list(&|n| n.starts_with("z3d-concept-")));
    // The start marker records the version and a hash of the block.
    let first_line_end = block.find('\n').unwrap_or(block.len());
    let unsigned = format!("<!-- z3d:start {} hash: -->{}", version(), &block[first_line_end..]);
    let hash = short_hash(&unsigned);
    unsigned.replacen("hash: -->", &format!("hash:{hash} -->"), 1)
}

/// AGENTS.md for a new game.
pub fn agents_file(display_name: &str, kind: Kind) -> String {
    let template = kind.template();
    let start = template.find(START).unwrap();
    let end = template.find(END).unwrap() + END.len();
    format!("{}{}{}", &template[..start], agents_block(kind), &template[end..]).replace("{{display_name}}", display_name)
}

/// The z3d part of an AGENTS.md: its byte range, and its state.
fn agents_state(text: &str, kind: Kind) -> (Option<(usize, usize)>, State) {
    let (Some(start), Some(end)) = (text.find(START), text.find(END)) else { return (None, State::Missing) };
    if end < start {
        return (None, State::Missing);
    }
    let end = end + END.len();
    let block = &text[start..end];
    if block == agents_block(kind) {
        return (Some((start, end)), State::Current);
    }
    let state = match recorded(block, "hash:") {
        Some((_, true)) => State::Older,
        _ => State::Edited,
    };
    (Some((start, end)), state)
}

/// Gemini CLI reads AGENTS.md when `.gemini/settings.json` says so: adds it to
/// `context.fileName`, keeping any other names (GEMINI.md stays read too). None when it's
/// already there.
fn gemini_settings(existing: Option<&str>) -> Result<Option<String>> {
    let mut value: serde_json::Value = match existing {
        Some(text) => serde_json::from_str(text).map_err(|e| format!(".gemini/settings.json isn't valid JSON ({e}); fix it, or remove it for z3d to write it"))?,
        None => serde_json::json!({}),
    };
    let object = value.as_object_mut().ok_or(".gemini/settings.json isn't a JSON object")?;
    let context = object.entry("context").or_insert_with(|| serde_json::json!({}));
    let context = context.as_object_mut().ok_or(".gemini/settings.json's `context` isn't an object")?;
    let names = match context.get("fileName") {
        None => vec!["AGENTS.md".to_string(), "GEMINI.md".to_string()],
        Some(serde_json::Value::String(name)) if name == "AGENTS.md" => return Ok(None),
        Some(serde_json::Value::String(name)) => vec!["AGENTS.md".to_string(), name.clone()],
        Some(serde_json::Value::Array(list)) => {
            if list.iter().any(|n| n == "AGENTS.md") {
                return Ok(None);
            }
            let mut names = vec!["AGENTS.md".to_string()];
            names.extend(list.iter().filter_map(|n| n.as_str().map(String::from)));
            names
        }
        Some(_) => return Err(".gemini/settings.json's `context.fileName` isn't a name or a list of names".into()),
    };
    context.insert("fileName".into(), serde_json::json!(names));
    let mut text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(Some(text))
}

/// Writes everything for a new Z3D game (whose folder has none of it yet).
pub fn write_new(dir: &Path, display_name: &str) -> Result<()> {
    write_new_kind(dir, display_name, Kind::Z3d)
}

/// Writes everything for a new game of `kind` (whose folder has none of it yet).
pub fn write_new_kind(dir: &Path, display_name: &str, kind: Kind) -> Result<()> {
    write(&dir.join("AGENTS.md"), &agents_file(display_name, kind))?;
    if let Some(settings) = gemini_settings(None)? {
        write(&dir.join(".gemini/settings.json"), &settings)?;
    }
    for folder in SKILL_FOLDERS {
        for skill in skills_for(kind) {
            for (file, contents) in skill_files(skill) {
                write_bytes(&dir.join(folder).join(skill.name).join(file), &contents)?;
            }
        }
    }
    Ok(())
}

fn write(path: &Path, contents: &str) -> Result<()> {
    write_bytes(path, contents.as_bytes())
}

fn write_bytes(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
    }
    fs::write(path, contents).map_err(|e| format!("Couldn't write {}: {e}", path.display()))
}

/// One file `z3d skills` looks at.
#[derive(Serialize)]
pub struct Entry {
    /// Relative to the game's folder.
    pub path: String,
    pub state: State,
    /// What `update` did: "written", "kept" (edited; --force replaces it), "removed",
    /// "unchanged".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<&'static str>,
}

/// z3d skills that a game has but this z3d no longer ships (from an older z3d), and reference
/// files of a skill it ships that it no longer has. Only files z3d wrote (with its hash).
fn retired(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for folder in SKILL_FOLDERS {
        let Ok(entries) = fs::read_dir(dir.join(folder)) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            // Packs' skills (z3d-pack-...) are the packs' to manage (`z3d pack`).
            if !name.starts_with("z3d-") || name.starts_with("z3d-pack-") {
                continue;
            }
            match SKILLS.iter().find(|s| s.name == name) {
                None if entry.path().join("SKILL.md").is_file() => found.push(entry.path()),
                None => {}
                Some(skill) => {
                    let Ok(files) = fs::read_dir(entry.path().join("references")) else { continue };
                    for file in files.flatten() {
                        let file_name = file.file_name().to_string_lossy().to_string();
                        let written_by_z3d = fs::read_to_string(file.path()).is_ok_and(|t| t.starts_with("<!-- z3d-version:"));
                        if written_by_z3d && !skill.references.iter().any(|r| r.name == file_name) {
                            found.push(file.path());
                        }
                    }
                }
            }
        }
    }
    found.sort();
    found
}

/// `z3d skills` (update = false) and `z3d skills update`.
pub fn command(update: bool, force: bool, json: bool) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = crate::engine::Project::find(&cwd)?;
    let dir = &project.dir;
    let kind = Kind::of(dir);
    let mut entries = Vec::new();
    let mut changed = 0;
    let mut kept = 0;

    // AGENTS.md's z3d part.
    let agents_path = dir.join("AGENTS.md");
    let existing = fs::read_to_string(&agents_path).ok();
    let (range, state) = match &existing {
        Some(text) => agents_state(text, kind),
        None => (None, State::Missing),
    };
    let mut action = None;
    if update {
        match (state, &existing, range) {
            (State::Current, _, _) => action = Some("unchanged"),
            (State::Edited, _, _) if !force => {
                action = Some("kept");
                kept += 1;
            }
            (_, Some(text), Some((start, end))) => {
                write(&agents_path, &format!("{}{}{}", &text[..start], agents_block(kind), &text[end..]))?;
                action = Some("written");
                changed += 1;
            }
            (_, Some(text), None) => {
                // An AGENTS.md of the game's own: z3d's part goes first.
                write(&agents_path, &format!("{}\n\n{text}", agents_block(kind)))?;
                action = Some("written");
                changed += 1;
            }
            (_, None, _) => {
                write(&agents_path, &agents_file(&crate::export::title_case(&project.name), kind))?;
                action = Some("written");
                changed += 1;
            }
        }
    }
    entries.push(Entry { path: "AGENTS.md (z3d's part)".into(), state, action });

    // Gemini CLI's setting.
    let gemini_path = dir.join(".gemini/settings.json");
    let gemini_text = fs::read_to_string(&gemini_path).ok();
    let needed = gemini_settings(gemini_text.as_deref())?;
    let state = match (&gemini_text, &needed) {
        (_, None) => State::Current,
        (None, _) => State::Missing,
        (Some(_), Some(_)) => State::Older,
    };
    let mut action = None;
    if update {
        action = Some(match needed {
            Some(text) => {
                write(&gemini_path, &text)?;
                changed += 1;
                "written"
            }
            None => "unchanged",
        });
    }
    entries.push(Entry { path: ".gemini/settings.json (reads AGENTS.md)".into(), state, action });

    // A three.js game's copy of z3d's runtime (src/z3d/), kept like the skills.
    if kind == Kind::Threejs {
        for (file, source) in crate::threejs::RUNTIME {
            let path = dir.join(file);
            let contents = runtime_file(source);
            let state = file_state(&path, &contents);
            let mut action = None;
            if update {
                action = Some(match state {
                    State::Current => "unchanged",
                    State::Edited if !force => {
                        kept += 1;
                        "kept"
                    }
                    _ => {
                        write(&path, &contents)?;
                        changed += 1;
                        "written"
                    }
                });
            }
            entries.push(Entry { path: format!("{file} (z3d's runtime)"), state, action });
        }
    }
    for folder in SKILL_FOLDERS {
        for skill in skills_for(kind) {
            for (file, contents) in skill_files(skill) {
                let path = dir.join(folder).join(skill.name).join(&file);
                let state = file_state(&path, &contents);
                let mut action = None;
                if update {
                    action = Some(match state {
                        State::Current => "unchanged",
                        State::Edited if !force => {
                            kept += 1;
                            "kept"
                        }
                        _ => {
                            write_bytes(&path, &contents)?;
                            changed += 1;
                            "written"
                        }
                    });
                }
                entries.push(Entry { path: format!("{folder}/{}/{file}", skill.name), state, action });
            }
        }
    }
    for path in retired(dir) {
        // A whole skill (a folder), or one reference file.
        let file = if path.is_dir() { path.join("SKILL.md") } else { path.clone() };
        let text = fs::read_to_string(&file).unwrap_or_default();
        let edited = !matches!(recorded(&text, "z3d-hash: \""), Some((_, true)));
        let state = if edited { State::Edited } else { State::Older };
        let mut action = None;
        if update {
            if edited && !force {
                kept += 1;
                action = Some("kept");
            } else {
                let removed = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
                removed.map_err(|e| format!("Couldn't remove {}: {e}", path.display()))?;
                changed += 1;
                action = Some("removed");
            }
        }
        let relative = path.strip_prefix(dir).unwrap_or(&path).display().to_string();
        entries.push(Entry { path: format!("{relative} (no longer in z3d)"), state, action });
    }

    if json {
        println!("{}", serde_json::json!({ "version": version(), "files": entries, "changed": changed, "kept": kept }));
        return Ok(0);
    }
    let label = |state: State| match state {
        State::Current => "up to date",
        State::Older => "from another z3d version",
        State::Edited => "changed here",
        State::Missing => "missing",
    };
    if update {
        for entry in &entries {
            match entry.action {
                Some("written") => println!("  wrote    {}", entry.path),
                Some("removed") => println!("  removed  {}", entry.path),
                Some("kept") => println!("  kept     {} (changed here; --force replaces it)", entry.path),
                _ => {}
            }
        }
        if changed == 0 && kept == 0 {
            println!("The agent instructions and skills are up to date with z3d {}.", version());
        } else {
            println!("Updated {changed} file(s) to z3d {}.", version());
        }
    } else {
        println!("The agent instructions and skills of z3d {}:", version());
        for entry in &entries {
            println!("  {:<26} {}", label(entry.state), entry.path);
        }
        if entries.iter().any(|e| e.state != State::Current) {
            println!("`z3d skills update` brings them up to date (files changed here are kept unless --force).");
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_files_read_back_as_current_and_edits_show() {
        let skill = &SKILLS[0];
        let file = skill_file(skill);
        let dir = std::env::temp_dir().join(format!("z3d-skills-test-{}", std::process::id()));
        let path = dir.join("SKILL.md");
        write(&path, &file).unwrap();
        assert_eq!(file_state(&path, &file), State::Current);
        write(&path, &file.replace(skill.name, "z3d-other")).unwrap();
        assert_eq!(file_state(&path, &file), State::Edited);
        // From another version: re-signed with the same scheme.
        let older = file.replace(&format!("z3d-version: \"{}\"", version()), "z3d-version: \"0.0.1\"");
        let (_, _) = recorded(&older, "z3d-hash: \"").unwrap();
        let unsigned = older.replacen(&format!("z3d-hash: \"{}", recorded(&older, "z3d-hash: \"").unwrap().0), "z3d-hash: \"", 1);
        let resigned = unsigned.replacen("z3d-hash: \"", &format!("z3d-hash: \"{}", short_hash(&unsigned)), 1);
        write(&path, &resigned).unwrap();
        assert_eq!(file_state(&path, &file), State::Older);

        // A reference file: signed on its first line.
        let reference = SKILLS.iter().flat_map(|s| s.references).next().expect("a skill has reference files");
        let text = reference_file(reference);
        let path = dir.join("reference.md");
        write(&path, &text).unwrap();
        assert_eq!(file_state(&path, &text), State::Current);
        write(&path, &format!("{text}\nmore")).unwrap();
        assert_eq!(file_state(&path, &text), State::Edited);
        let older = text.replace(&format!("z3d-version: \"{}\"", version()), "z3d-version: \"0.0.1\"");
        let unsigned = older.replacen(&format!("z3d-hash: \"{}", recorded(&older, "z3d-hash: \"").unwrap().0), "z3d-hash: \"", 1);
        let resigned = unsigned.replacen("z3d-hash: \"", &format!("z3d-hash: \"{}", short_hash(&unsigned)), 1);
        write(&path, &resigned).unwrap();
        assert_eq!(file_state(&path, &text), State::Older);
        let _ = fs::remove_dir_all(&dir);

        for kind in [Kind::Z3d, Kind::Threejs] {
            let agents = agents_file("Game", kind);
            assert_eq!(agents_state(&agents, kind).1, State::Current);
            assert_eq!(agents_state(&agents.replace("The loop", "Loop"), kind).1, State::Edited, "{kind:?}");
            assert!(!agents.contains("{{"), "{kind:?}");
            // Both kinds of game get the Zetta 3D and concept skills, listed in their own section.
            assert!(agents.contains("`z3d-concept-character`") && agents.contains("`z3d-zetta`"), "{kind:?}");
            assert!(skills_for(kind).any(|s| s.name == "z3d-zetta") && skills_for(kind).any(|s| s.name == "z3d-concept-prop"), "{kind:?}");
        }
    }

    #[test]
    fn gemini_reads_agents_md() {
        let fresh = gemini_settings(None).unwrap().unwrap();
        assert!(fresh.contains("AGENTS.md") && fresh.contains("GEMINI.md"));
        assert!(gemini_settings(Some(&fresh)).unwrap().is_none());
        let theirs = gemini_settings(Some(r#"{"theme": "dark", "context": {"fileName": "NOTES.md"}}"#)).unwrap().unwrap();
        assert!(theirs.contains("dark") && theirs.contains("NOTES.md") && theirs.contains("AGENTS.md"));
    }
}
