//! Skills from the Zetta skills repository (`ig-shadow-walker/agentSkils` on GitHub). Its `z3d/`
//! folder holds skills for Z3D games, `threejs/` for three.js games; each skill is a folder with
//! a `skill.json` (name, author, description, version) and its `SKILL.md`, and a set is a folder
//! with a `set.json` and its skills.
//!
//! z3d's own skills (how to use each part of z3d) are the engine sets ([`engine_set`]), read
//! from the repository as tagged for this z3d's version (`z3d-v<version>`, [`release_tag`]), so
//! they describe the z3d a game builds with; `skills` writes and updates them. Everything else
//! (the craft of making a game good, anyone's sets) is read from the repository's main branch.
//!
//! `z3d new` adds the default sets ([`default_sets`]); `z3d skills search` lists what's there,
//! `z3d skills add` adds a skill or a set to a game, `z3d skills remove` takes it out, and
//! `z3d skills update` brings added skills up to date. A skill added to a game records its
//! version and a hash in its SKILL.md's frontmatter (and a hash on the first line of its other
//! Markdown files), so an edit in the game shows and is kept.
//!
//! Where the repository is read from: `Z3D_SKILLS_DIR` (a checkout, used in place); a checkout
//! beside the engine's (`agentSkils/`) when z3d was built in the engine's checkout; otherwise
//! GitHub, kept in `~/.z3d/skills/`: the tag's archive once (a tag doesn't change), the main
//! branch's for ten minutes (and from there when GitHub can't be reached).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::engine::Result;
use crate::run::emit;
use crate::skills::{self, Kind, SKILL_FOLDERS};

/// The skills repository on GitHub (`Z3D_SKILLS_REPO` in its place).
pub const REPOSITORY: &str = "ig-shadow-walker/agentSkils";
/// Its branch z3d reads.
pub const BRANCH: &str = "main";
/// Another repository to read (`owner/name`), for trying changes on a fork.
pub const REPO_VAR: &str = "Z3D_SKILLS_REPO";
/// A checkout of the repository to read in place.
pub const DIR_VAR: &str = "Z3D_SKILLS_DIR";
/// Its checkout's folder name, looked for beside the engine's checkout.
pub const CHECKOUT: &str = "agentSkils";
/// How long a downloaded copy is used before z3d looks at GitHub again.
const FRESH_FOR: Duration = Duration::from_secs(600);
/// The marker a skill z3d added from the repository carries in its SKILL.md's frontmatter.
const MARKER: &str = "zetta-skill: \"";

/// The tag z3d reads its own skills from: the repository as it was for this z3d's release.
pub fn release_tag() -> String {
    format!("z3d-v{}", env!("CARGO_PKG_VERSION"))
}

/// The set of z3d's own skills for games of `kind`, matched to z3d's version. Every game of
/// that kind has them; `z3d skills search` and `add` leave them out.
pub fn engine_set(kind: Kind) -> &'static str {
    match kind {
        Kind::Z3d => "z3d-engine",
        Kind::Threejs => "z3d-threejs-engine",
    }
}

/// The sets a new game of `kind` gets besides z3d's own skills: the craft of making it good,
/// and designing its assets.
pub fn default_sets(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Z3d => &["z3d-aaa-game-skills", "z3d-concept-art"],
        Kind::Threejs => &["z3d-threejs-game-skills", "z3d-concept-art"],
    }
}

/// Skills that came with z3d before they moved to the repository. A game's copies of them,
/// written by an older z3d, are updated from the repository (`z3d skills update`).
pub const MOVED: &[&str] = &[
    "z3d-aaa-director",
    "z3d-aaa-design",
    "z3d-aaa-art",
    "z3d-aaa-vfx",
    "z3d-aaa-ui",
    "z3d-aaa-qa",
    "z3d-aaa-debug",
    "z3d-threejs-director",
    "z3d-threejs-gameplay",
    "z3d-threejs-ui",
    "z3d-threejs-vfx",
    "z3d-threejs-qa",
    "z3d-concept-style",
    "z3d-concept-character",
    "z3d-concept-environment",
    "z3d-concept-prop",
];

/// The repository's folder for games of `kind`.
pub fn platform(kind: Kind) -> &'static str {
    match kind {
        Kind::Z3d => "z3d",
        Kind::Threejs => "threejs",
    }
}

/// What a `skill.json` or `set.json` says.
#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Meta {
    pub name: String,
    pub author: String,
    pub description: String,
    pub version: String,
}

/// A skill in the repository.
#[derive(Clone, Debug)]
pub struct RepoSkill {
    pub id: String,
    pub meta: Meta,
    /// The set it's in, if any.
    pub set: Option<String>,
    pub dir: PathBuf,
}

/// A set of skills in the repository.
#[derive(Clone, Debug)]
pub struct RepoSet {
    pub id: String,
    pub meta: Meta,
    pub skills: Vec<String>,
}

/// One platform's skills and sets.
pub struct Catalog {
    pub skills: Vec<RepoSkill>,
    pub sets: Vec<RepoSet>,
    /// Where it was read from, for messages.
    pub from: String,
}

impl Catalog {
    pub fn skill(&self, id: &str) -> Option<&RepoSkill> {
        self.skills.iter().find(|s| s.id == id)
    }

    pub fn set(&self, id: &str) -> Option<&RepoSet> {
        self.sets.iter().find(|s| s.id == id)
    }

    /// The skills `id` names: a skill, or every skill of a set (z3d's own sets left out).
    pub fn resolve(&self, id: &str) -> Option<Vec<&RepoSkill>> {
        if let Some(skill) = self.skill(id).filter(|s| !is_engine(s.set.as_deref())) {
            return Some(vec![skill]);
        }
        let set = self.set(id).filter(|s| !is_engine(Some(&s.id)))?;
        Some(set.skills.iter().filter_map(|s| self.skill(s)).collect())
    }
}

/// Whether a set is one of z3d's own (which z3d writes and keeps, matched to its version).
fn is_engine(set: Option<&str>) -> bool {
    set.is_some_and(|s| s == engine_set(Kind::Z3d) || s == engine_set(Kind::Threejs))
}

fn valid_id(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() >= 2 && name.len() <= 48 && chars.next().is_some_and(|c| c.is_ascii_lowercase()) && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn read_meta(path: &Path) -> Option<Meta> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Which state of the repository to read: its main branch, or as tagged for this z3d.
#[derive(Clone, Copy, PartialEq)]
enum Pin {
    Main,
    Release,
}

/// What a download says when GitHub has no such branch or tag.
const NOT_THERE: &str = "not on GitHub";

/// The repository's root on this computer, and where it came from.
fn root(pin: Pin) -> Result<(PathBuf, String)> {
    if let Some(dir) = std::env::var_os(DIR_VAR) {
        let dir = PathBuf::from(dir);
        return Ok((dir.clone(), format!("the folder {}", dir.display())));
    }
    if std::env::var_os(REPO_VAR).is_none()
        && let Some(engine) = crate::engine::checkout_of_this_binary()
        && let Some(dir) = engine.parent().map(|p| p.join(CHECKOUT))
        && dir.join("README.md").is_file()
    {
        return Ok((dir.clone(), format!("the checkout {}", dir.display())));
    }
    let repo = std::env::var(REPO_VAR).unwrap_or_else(|_| REPOSITORY.to_string());
    let (name, git_ref) = match pin {
        Pin::Main => (BRANCH.to_string(), format!("refs/heads/{BRANCH}")),
        Pin::Release => (release_tag(), format!("refs/tags/{}", release_tag())),
    };
    let cache = crate::download::z3d_home()?.join("skills").join(repo.replace('/', "-")).join(&name);
    let unpacked = cache.join("repo");
    let stamp = cache.join("fetched");
    let fresh = pin == Pin::Release
        || fs::metadata(&stamp).and_then(|m| m.modified()).is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() < FRESH_FOR);
    let from = format!("github.com/{repo} ({name})");
    if fresh && unpacked.is_dir() {
        return Ok((unpacked, from));
    }
    match fetch(&repo, &git_ref, &cache) {
        Ok(()) => {
            let _ = fs::write(&stamp, "");
            Ok((unpacked, from))
        }
        // No tag for this z3d (a build between releases, or a release whose tag wasn't pushed):
        // the main branch, which may describe a newer z3d.
        Err(problem) if pin == Pin::Release && problem == NOT_THERE => {
            eprintln!("The skills repository has no tag {} for this z3d; using its main branch, which may describe a newer z3d.", release_tag());
            root(Pin::Main)
        }
        Err(problem) if unpacked.is_dir() => {
            eprintln!("z3d couldn't reach {from} ({problem}); using the copy it downloaded before.");
            Ok((unpacked, format!("{from} (an earlier copy)")))
        }
        Err(problem) => Err(format!("Couldn't read the skills repository ({problem}).")),
    }
}

/// Downloads a branch's or tag's archive and unpacks it to `cache/repo`.
fn fetch(repo: &str, git_ref: &str, cache: &Path) -> Result<()> {
    let url = format!("https://codeload.github.com/{repo}/tar.gz/{git_ref}");
    let bytes = ureq::get(&url)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => NOT_THERE.to_string(),
            e => e.to_string(),
        })?
        .into_body()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    fs::create_dir_all(cache).map_err(|e| format!("Couldn't create {}: {e}", cache.display()))?;
    let archive = cache.join("repo.tar.gz");
    fs::write(&archive, bytes).map_err(|e| format!("Couldn't write {}: {e}", archive.display()))?;
    let staging = cache.join("unpacked");
    crate::download::unpack(&archive, &staging)?;
    let _ = fs::remove_file(&archive);
    // The archive holds one folder, `<name>-<branch>/`.
    let top = fs::read_dir(&staging)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir())
        .ok_or("the archive is empty")?;
    let target = cache.join("repo");
    let _ = fs::remove_dir_all(&target);
    fs::rename(&top, &target).map_err(|e| format!("Couldn't move the skills into place: {e}"))?;
    let _ = fs::remove_dir_all(&staging);
    Ok(())
}

/// The skills and sets for games of `kind`, from the main branch.
pub fn catalog(kind: Kind) -> Result<Catalog> {
    let (root, from) = root(Pin::Main)?;
    Ok(read_catalog(&root.join(platform(kind)), from))
}

/// z3d's own skills for games of `kind`, from the repository as tagged for this z3d: each
/// skill's name, its SKILL.md, and its other files (relative paths, skill.json left out).
pub fn engine_skills(kind: Kind) -> Result<Vec<skills::Skill>> {
    let (root, from) = root(Pin::Release)?;
    let catalog = read_catalog(&root.join(platform(kind)), from.clone());
    let set = catalog.set(engine_set(kind)).ok_or_else(|| format!("{from} has no {} set of z3d's skills", engine_set(kind)))?;
    let mut out = Vec::new();
    for id in &set.skills {
        let Some(skill) = catalog.skill(id) else { continue };
        let source = fs::read_to_string(skill.dir.join("SKILL.md")).map_err(|e| format!("Couldn't read {id}'s SKILL.md: {e}"))?.replace("\r\n", "\n");
        let mut files = Vec::new();
        for relative in walk(&skill.dir) {
            if relative == "SKILL.md" || relative == "skill.json" {
                continue;
            }
            let bytes = fs::read(skill.dir.join(&relative)).map_err(|e| format!("Couldn't read {relative} of {id}: {e}"))?;
            files.push((relative, bytes));
        }
        out.push(skills::Skill { name: id.clone(), source, files });
    }
    if out.is_empty() {
        return Err(format!("{from} has no skills in its {} set", engine_set(kind)));
    }
    Ok(out)
}

/// The skills and sets in a platform folder. Folders that aren't a valid skill or set are left
/// out, as the Zetta server does. So are the skills in `threejs/` whose names don't start with
/// `z3d-`: they are for three.js games without z3d (their own starter, renderer and build), and
/// would work against a game z3d made.
pub fn read_catalog(dir: &Path, from: String) -> Catalog {
    let mut skills = Vec::new();
    let mut sets = Vec::new();
    let ours = |id: &str| !dir.ends_with(platform(Kind::Threejs)) || id.starts_with("z3d-");
    let skill_at = |dir: &Path, set: Option<&str>| -> Option<RepoSkill> {
        let id = dir.file_name()?.to_str()?.to_string();
        if !valid_id(&id) || !dir.join("SKILL.md").is_file() {
            return None;
        }
        Some(RepoSkill { id, meta: read_meta(&dir.join("skill.json"))?, set: set.map(String::from), dir: dir.to_path_buf() })
    };
    let mut entries: Vec<PathBuf> = fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
    entries.sort();
    for entry in entries {
        let Some(name) = entry.file_name().and_then(|n| n.to_str()).map(String::from) else { continue };
        if !valid_id(&name) || !ours(&name) {
            continue;
        }
        if entry.join("set.json").is_file() {
            let Some(meta) = read_meta(&entry.join("set.json")) else { continue };
            let mut members: Vec<PathBuf> = fs::read_dir(&entry).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
            members.sort();
            let mut ids = Vec::new();
            for member in members {
                if let Some(skill) = skill_at(&member, Some(&name)) {
                    ids.push(skill.id.clone());
                    skills.push(skill);
                }
            }
            sets.push(RepoSet { id: name, meta, skills: ids });
        } else if let Some(skill) = skill_at(&entry, None) {
            skills.push(skill);
        }
    }
    // One id, one skill: two with the same id are both left out.
    let mut seen = std::collections::HashMap::new();
    for skill in &skills {
        *seen.entry(skill.id.clone()).or_insert(0) += 1;
    }
    skills.retain(|s| seen[&s.id] == 1);
    Catalog { skills, sets, from }
}

/// The files of `skill` as z3d writes them into a game, relative to its folder. skill.json
/// stays in the repository: its version goes into the SKILL.md's frontmatter.
pub fn skill_files(skill: &RepoSkill) -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = Vec::new();
    for relative in walk(&skill.dir) {
        if relative == "skill.json" {
            continue;
        }
        let bytes = fs::read(skill.dir.join(&relative)).map_err(|e| format!("Couldn't read {relative} of {}: {e}", skill.id))?;
        let contents = if relative == "SKILL.md" {
            signed_skill(skill, &String::from_utf8_lossy(&bytes)).into_bytes()
        } else if relative.ends_with(".md") {
            signed_markdown(skill, &String::from_utf8_lossy(&bytes)).into_bytes()
        } else {
            bytes
        };
        files.push((relative, contents));
    }
    files.sort_by(|a, b| (a.0 != "SKILL.md", &a.0).cmp(&(b.0 != "SKILL.md", &b.0)));
    Ok(files)
}

/// Every file under `dir`, relative, with / separators (hidden ones left out).
fn walk(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let Ok(entries) = fs::read_dir(&at) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(relative) = path.strip_prefix(dir) {
                out.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

/// A SKILL.md as z3d writes it: its frontmatter (made from skill.json when it has none, as
/// coding agents need a name and description) gains the skill's version and a hash.
fn signed_skill(skill: &RepoSkill, text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let (front, body) = match skills::split_frontmatter(&text) {
        Some((front, body)) => (front.to_string(), body.to_string()),
        None => (format!("name: {}\ndescription: {}", skill.id, serde_json::to_string(&skill.meta.description).unwrap_or_default()), text.clone()),
    };
    let ours = format!("  {MARKER}{}\"\n  z3d-hash: \"\"", skill.meta.version);
    let front = if front.lines().any(|l| l == "metadata:") {
        front.replacen("metadata:", &format!("metadata:\n{ours}"), 1)
    } else {
        format!("{front}\nmetadata:\n{ours}")
    };
    sign(format!("---\n{front}\n---\n{body}"))
}

/// Another Markdown file of a skill: a first line with the skill and a hash.
fn signed_markdown(skill: &RepoSkill, text: &str) -> String {
    sign(format!("<!-- {MARKER}{} {}\" z3d-hash: \"\" -->\n{}", skill.id, skill.meta.version, text.replace("\r\n", "\n")))
}

fn sign(unsigned: String) -> String {
    let hash = skills::short_hash(&unsigned);
    unsigned.replacen("z3d-hash: \"\"", &format!("z3d-hash: \"{hash}\""), 1)
}

/// A skill in a game that z3d added from the repository: its version, and whether its
/// SKILL.md is as z3d wrote it.
pub struct Added {
    pub id: String,
    pub version: String,
    pub edited: bool,
    /// Written by an older z3d that still shipped it (one of [`MOVED`]).
    pub legacy: bool,
}

/// What the game's `folder/id/SKILL.md` says about a skill from the repository, if it is one.
fn added_at(dir: &Path, id: &str) -> Option<Added> {
    let text = fs::read_to_string(dir.join(SKILL_FOLDERS[0]).join(id).join("SKILL.md"))
        .or_else(|_| fs::read_to_string(dir.join(SKILL_FOLDERS[1]).join(id).join("SKILL.md")))
        .ok()?;
    let intact = matches!(skills::recorded(&text, "z3d-hash: \""), Some((_, true)));
    if let Some(start) = text.find(MARKER) {
        let version: String = text[start + MARKER.len()..].chars().take_while(|c| *c != '"').collect();
        return Some(Added { id: id.to_string(), version, edited: !intact, legacy: false });
    }
    MOVED.contains(&id).then(|| Added { id: id.to_string(), version: String::new(), edited: !intact, legacy: true })
}

/// The repository's skills in the game in `dir` (and older z3d's copies of moved ones).
pub fn added(dir: &Path) -> Vec<Added> {
    let mut ids = std::collections::BTreeSet::new();
    for folder in SKILL_FOLDERS {
        let Ok(entries) = fs::read_dir(dir.join(folder)) else { continue };
        for entry in entries.flatten() {
            ids.insert(entry.file_name().to_string_lossy().to_string());
        }
    }
    ids.into_iter().filter_map(|id| added_at(dir, &id)).collect()
}

/// Whether the game's folder `name` holds a skill z3d added from the repository.
pub fn is_added(dir: &Path, name: &str) -> bool {
    added_at(dir, name).is_some()
}

/// What adding one skill did.
#[derive(Serialize, Clone, Debug)]
pub struct Change {
    pub skill: String,
    pub version: String,
    /// "added", "updated", "unchanged", or "kept" (changed in the game; --force replaces it).
    pub action: &'static str,
}

/// Writes `skill` into the game in `dir` (both skill folders). A copy changed in the game is
/// kept unless `force`.
fn write_skill(dir: &Path, skill: &RepoSkill, force: bool) -> Result<Change> {
    if is_engine(skill.set.as_deref()) || skill.id.starts_with("z3d-pack-") {
        return Err(format!("{} has the name of one of z3d's own skills (or a pack's); z3d won't write it over them.", skill.id));
    }
    let files = skill_files(skill)?;
    let before = added_at(dir, &skill.id);
    let action = match &before {
        Some(a) if a.edited && !force => {
            return Ok(Change { skill: skill.id.clone(), version: a.version.clone(), action: "kept" });
        }
        Some(a) if !a.legacy && a.version == skill.meta.version && same_files(dir, &skill.id, &files) => "unchanged",
        Some(_) => "updated",
        None if SKILL_FOLDERS.iter().any(|f| dir.join(f).join(&skill.id).exists()) && !force => {
            return Err(format!(
                "The game already has a skill called {} that didn't come from the skills repository; --force replaces it.",
                skill.id
            ));
        }
        None => "added",
    };
    if action != "unchanged" {
        for folder in SKILL_FOLDERS {
            let target = dir.join(folder).join(&skill.id);
            let _ = fs::remove_dir_all(&target);
            for (file, contents) in &files {
                let path = target.join(file);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
                }
                fs::write(&path, contents).map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
            }
        }
    }
    Ok(Change { skill: skill.id.clone(), version: skill.meta.version.clone(), action })
}

fn same_files(dir: &Path, id: &str, files: &[(String, Vec<u8>)]) -> bool {
    SKILL_FOLDERS.iter().all(|folder| {
        let base = dir.join(folder).join(id);
        walk(&base).len() == files.len() && files.iter().all(|(file, contents)| fs::read(base.join(file)).is_ok_and(|b| &b == contents))
    })
}

/// Adds the skills and sets `ids` name to the game in `dir`.
pub fn add_to(dir: &Path, kind: Kind, catalog: &Catalog, ids: &[String], force: bool) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    for id in ids {
        let skills = catalog.resolve(id).ok_or_else(|| {
            format!("There's no skill or set called {id} for {} games in {} (`z3d skills search` lists them).", platform(kind), catalog.from)
        })?;
        for skill in skills {
            if changes.iter().any(|c: &Change| c.skill == skill.id) {
                continue;
            }
            changes.push(write_skill(dir, skill, force)?);
        }
    }
    Ok(changes)
}

/// For `z3d new`: the default sets into the new game. An error says why they couldn't be added
/// (the game is made without them).
pub fn add_defaults(dir: &Path, kind: Kind) -> Result<Vec<Change>> {
    let catalog = catalog(kind)?;
    let ids: Vec<String> = default_sets(kind).iter().map(|s| s.to_string()).collect();
    add_to(dir, kind, &catalog, &ids, false)
}

/// The note `z3d new` prints when the default sets couldn't be added.
pub fn defaults_missing_note(kind: Kind, problem: &str) -> String {
    format!(
        "The game-making skills weren't added ({}). Add them when the skills repository can be read: z3d skills add {}",
        problem.trim_end_matches('.'),
        default_sets(kind).join(" ")
    )
}

/// For `z3d skills update`: brings the repository's skills in the game up to date (and replaces
/// older z3d's copies of moved ones). Changed copies are kept unless `force`.
pub fn update(dir: &Path, kind: Kind, force: bool) -> Result<Vec<Change>> {
    let added = added(dir);
    if added.is_empty() {
        return Ok(Vec::new());
    }
    let catalog = catalog(kind)?;
    let mut changes = Vec::new();
    for skill in &added {
        match catalog.skill(&skill.id).filter(|s| !is_engine(s.set.as_deref())) {
            Some(found) => changes.push(write_skill(dir, found, force)?),
            None => changes.push(Change { skill: skill.id.clone(), version: skill.version.clone(), action: "gone" }),
        }
    }
    Ok(changes)
}

fn game_dir() -> Result<(PathBuf, Kind)> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = crate::engine::Project::find(&cwd)?;
    let kind = Kind::of(&project.dir);
    Ok((project.dir, kind))
}

/// `z3d skills add <ids>`.
pub fn add_command(ids: &[String], force: bool, json: bool) -> Result<u8> {
    let (dir, kind) = game_dir()?;
    let catalog = catalog(kind)?;
    let changes = add_to(&dir, kind, &catalog, ids, force)?;
    if json {
        println!("{}", json!({ "from": catalog.from, "skills": changes }));
    } else {
        print_changes(&changes);
    }
    Ok(0)
}

/// `z3d skills remove <ids>`: takes skills (or a set's skills) that came from the repository out.
pub fn remove_command(ids: &[String], force: bool, json: bool) -> Result<u8> {
    let (dir, kind) = game_dir()?;
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    // A set's name: its skills, read from the repository (needs it only for sets).
    let mut names = Vec::new();
    for id in ids {
        if is_added(&dir, id) {
            names.push(id.clone());
        } else if let Ok(catalog) = catalog(kind)
            && let Some(set) = catalog.set(id)
        {
            names.extend(set.skills.iter().filter(|s| is_added(&dir, s)).cloned());
        } else {
            return Err(format!("This game has no skill {id} from the skills repository (z3d's own skills stay; `z3d skills` lists them)."));
        }
    }
    for name in names {
        let Some(found) = added_at(&dir, &name) else { continue };
        if found.edited && !force {
            kept.push(name);
            continue;
        }
        for folder in SKILL_FOLDERS {
            let _ = fs::remove_dir_all(dir.join(folder).join(&name));
        }
        removed.push(name);
    }
    if json {
        println!("{}", json!({ "removed": removed, "kept": kept }));
    } else {
        for name in &removed {
            println!("  removed  {name}");
        }
        for name in &kept {
            println!("  kept     {name} (changed in this game; --force removes it)");
        }
    }
    Ok(0)
}

/// `z3d skills search [words]`: the repository's skills and sets for this game's kind (or both
/// kinds outside a game), whose id, name or description has every word.
pub fn search_command(words: &[String], json: bool) -> Result<u8> {
    let game = game_dir().ok();
    let kinds: Vec<Kind> = match &game {
        Some((_, kind)) => vec![*kind],
        None => vec![Kind::Z3d, Kind::Threejs],
    };
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let matches = |id: &str, meta: &Meta| {
        let text = format!("{id} {} {}", meta.name, meta.description).to_lowercase();
        words.iter().all(|w| text.contains(w))
    };
    let mut out = Vec::new();
    for kind in kinds {
        let catalog = catalog(kind)?;
        let installed = |id: &str| game.as_ref().is_some_and(|(dir, _)| is_added(dir, id));
        let sets: Vec<_> = catalog
            .sets
            .iter()
            .filter(|s| !is_engine(Some(&s.id)))
            .filter(|s| matches(&s.id, &s.meta) || s.skills.iter().any(|k| catalog.skill(k).is_some_and(|k| matches(&k.id, &k.meta))))
            .map(|s| json!({ "id": s.id, "name": s.meta.name, "author": s.meta.author, "description": s.meta.description, "version": s.meta.version, "skills": s.skills, "default": default_sets(kind).contains(&s.id.as_str()) }))
            .collect();
        let skills: Vec<_> = catalog
            .skills
            .iter()
            .filter(|s| !is_engine(s.set.as_deref()) && matches(&s.id, &s.meta))
            .map(|s| json!({ "id": s.id, "name": s.meta.name, "author": s.meta.author, "description": s.meta.description, "version": s.meta.version, "set": s.set, "in_game": installed(&s.id) }))
            .collect();
        if json {
            out.push(json!({ "platform": platform(kind), "from": catalog.from, "sets": sets, "skills": skills }));
            continue;
        }
        println!("Skills for {} games ({}):", platform(kind), catalog.from);
        if sets.is_empty() && skills.is_empty() {
            println!("  nothing matches");
        }
        for set in &sets {
            let default = if set["default"] == true { ", added to new games" } else { "" };
            println!("  set {} {} ({}{default}): {}", set["id"].as_str().unwrap_or(""), set["version"].as_str().unwrap_or(""), set["author"].as_str().unwrap_or(""), set["description"].as_str().unwrap_or(""));
        }
        for skill in &skills {
            let mark = if skill["in_game"] == true { " [in this game]" } else { "" };
            println!("  {} {}{mark}: {}", skill["id"].as_str().unwrap_or(""), skill["version"].as_str().unwrap_or(""), skill["description"].as_str().unwrap_or(""));
        }
        println!("`z3d skills add <id>` adds a skill, or every skill of a set, to a game.");
    }
    if json {
        emit(json!({ "event": "skills_search", "platforms": out }));
    }
    Ok(0)
}

fn print_changes(changes: &[Change]) {
    for change in changes {
        match change.action {
            "added" => println!("  added    {} {}", change.skill, change.version),
            "updated" => println!("  updated  {} to {}", change.skill, change.version),
            "kept" => println!("  kept     {} (changed in this game; --force replaces it)", change.skill),
            "gone" => println!("  left     {} (no longer in the skills repository)", change.skill),
            _ => println!("  ok       {} {}", change.skill, change.version),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_repo(root: &Path) {
        let set = root.join("z3d/craft");
        fs::create_dir_all(set.join("z3d-x-one/references")).unwrap();
        fs::create_dir_all(root.join("z3d/z3d-x-two")).unwrap();
        let meta = |name: &str| format!(r#"{{"name":"{name}","author":"Zetta 3D","description":"For tests.","version":"1.0.0"}}"#);
        fs::write(set.join("set.json"), meta("Craft")).unwrap();
        fs::write(set.join("z3d-x-one/skill.json"), meta("One")).unwrap();
        fs::write(set.join("z3d-x-one/SKILL.md"), "---\nname: z3d-x-one\ndescription: one\n---\nBody, see references/a.md.\n").unwrap();
        fs::write(set.join("z3d-x-one/references/a.md"), "More.\n").unwrap();
        fs::write(root.join("z3d/z3d-x-two/skill.json"), meta("Two")).unwrap();
        // No frontmatter (as the Unity skills): z3d makes it from skill.json.
        fs::write(root.join("z3d/z3d-x-two/SKILL.md"), "Plain body.\n").unwrap();
        // Not a skill: no skill.json.
        fs::create_dir_all(root.join("z3d/broken")).unwrap();
        fs::write(root.join("z3d/broken/SKILL.md"), "x").unwrap();
    }

    #[test]
    fn skills_from_the_repository_go_in_and_edits_are_kept() {
        let base = std::env::temp_dir().join(format!("z3d-skill-repo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let repo = base.join("repo");
        sample_repo(&repo);
        let catalog = read_catalog(&repo.join("z3d"), "test".into());
        assert_eq!(catalog.sets.len(), 1);
        assert_eq!(catalog.skills.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["z3d-x-one", "z3d-x-two"]);
        assert_eq!(catalog.resolve("craft").unwrap().len(), 1);

        let game = base.join("game");
        let changes = add_to(&game, Kind::Z3d, &catalog, &["craft".into(), "z3d-x-two".into()], false).unwrap();
        assert_eq!(changes.iter().map(|c| c.action).collect::<Vec<_>>(), ["added", "added"]);
        for folder in SKILL_FOLDERS {
            let text = fs::read_to_string(game.join(folder).join("z3d-x-one/SKILL.md")).unwrap();
            assert!(text.contains("zetta-skill: \"1.0.0\"") && text.contains("name: z3d-x-one"), "{text}");
            assert!(fs::read_to_string(game.join(folder).join("z3d-x-one/references/a.md")).unwrap().starts_with("<!-- zetta-skill:"));
            assert!(!game.join(folder).join("z3d-x-one/skill.json").exists());
            let two = fs::read_to_string(game.join(folder).join("z3d-x-two/SKILL.md")).unwrap();
            assert!(two.starts_with("---\nname: z3d-x-two\ndescription: \"For tests.\""), "{two}");
        }
        assert_eq!(added(&game).len(), 2);
        assert!(added(&game).iter().all(|a| !a.edited && a.version == "1.0.0"));
        // Again: nothing changes.
        let again = add_to(&game, Kind::Z3d, &catalog, &["craft".into()], false).unwrap();
        assert_eq!(again[0].action, "unchanged");
        // Edited in the game: kept, unless forced.
        let path = game.join(SKILL_FOLDERS[0]).join("z3d-x-one/SKILL.md");
        fs::write(&path, fs::read_to_string(&path).unwrap() + "\nMy note.\n").unwrap();
        assert!(added_at(&game, "z3d-x-one").unwrap().edited);
        assert_eq!(add_to(&game, Kind::Z3d, &catalog, &["z3d-x-one".into()], false).unwrap()[0].action, "kept");
        assert_eq!(add_to(&game, Kind::Z3d, &catalog, &["z3d-x-one".into()], true).unwrap()[0].action, "updated");
        // A newer version in the repository: updated.
        let json = repo.join("z3d/craft/z3d-x-one/skill.json");
        fs::write(&json, fs::read_to_string(&json).unwrap().replace("1.0.0", "1.1.0")).unwrap();
        let catalog = read_catalog(&repo.join("z3d"), "test".into());
        assert_eq!(add_to(&game, Kind::Z3d, &catalog, &["z3d-x-one".into()], false).unwrap()[0].action, "updated");
        assert_eq!(added_at(&game, "z3d-x-one").unwrap().version, "1.1.0");
        // An unknown id, and one of z3d's own names, are refused.
        assert!(add_to(&game, Kind::Z3d, &catalog, &["nope".into()], false).unwrap_err().contains("z3d skills search"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn three_js_skills_that_are_not_for_z3d_are_left_out() {
        let base = std::env::temp_dir().join(format!("z3d-skill-repo-threejs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        sample_repo(&base);
        let from = base.join("z3d");
        let dir = base.join("threejs");
        for (source, target) in [("craft", "z3d-threejs-craft"), ("craft", "someones-vfx"), ("z3d-x-two", "threejs-vfx")] {
            for file in walk(&from.join(source)) {
                let to = dir.join(target).join(&file);
                fs::create_dir_all(to.parent().unwrap()).unwrap();
                fs::copy(from.join(source).join(&file), to).unwrap();
            }
        }
        let catalog = read_catalog(&dir, "test".into());
        assert_eq!(catalog.sets.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["z3d-threejs-craft"]);
        assert_eq!(catalog.skills.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["z3d-x-one"]);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn default_sets_and_moved_skills_are_in_the_repository_checkout() {
        // When the repository's checkout sits beside the engine's, every default set and every
        // skill that moved out of z3d is there, for the kind of game that gets it.
        let Some(engine) = crate::engine::checkout_of_this_binary() else { return };
        let Some(dir) = engine.parent().map(|p| p.join(CHECKOUT)).filter(|d| d.is_dir()) else { return };
        for kind in [Kind::Z3d, Kind::Threejs] {
            let catalog = read_catalog(&dir.join(platform(kind)), "checkout".into());
            for set in default_sets(kind).iter().chain([&engine_set(kind)]) {
                assert!(catalog.set(set).is_some_and(|s| !s.skills.is_empty()), "{set} for {kind:?}");
            }
            // z3d's own sets can't be added or found like the others.
            assert!(catalog.resolve(engine_set(kind)).is_none() && catalog.resolve("z3d-zetta").is_none(), "{kind:?}");
            let engine = engine_skills(kind).unwrap();
            assert!(engine.iter().any(|s| s.name == "z3d-zetta"), "{kind:?}");
            assert!(engine.iter().all(|s| !MOVED.contains(&s.name.as_str())), "{kind:?}");
        }
        for name in MOVED {
            let kind = if name.starts_with("z3d-threejs-") { Kind::Threejs } else { Kind::Z3d };
            let catalog = read_catalog(&dir.join(platform(kind)), "checkout".into());
            assert!(catalog.skill(name).is_some(), "{name}");
        }
    }
}
