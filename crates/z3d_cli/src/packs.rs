//! Packs: optional add-ons for z3d games (effects, systems, assets and the skills that teach
//! them), downloaded only when a person picks them and built only into games that list them.
//!
//! A pack is a folder (see README.md in the packs repository, ig-shadow-walker/Z3D-Engine-Packs):
//!
//! ```text
//! <name>/
//!   pack.toml            name, version, description, the z3d versions it's tested with, other packs it needs
//!   z3d/                 its part for Z3D games (each part optional):
//!     crate/             a Rust crate `z3d_pack_<name>` with a plugin called `Pack`
//!     assets/            copied into the game's assets/packs/<name>/
//!     skills/<skill>/    skills (named z3d-pack-<name>...), copied beside the game's others
//!   threejs/             its part for three.js games:
//!     src/               copied into the game's src/packs/<name>/
//!     public/            copied into the game's public/packs/<name>/
//!     skills/<skill>/
//! ```
//!
//! A game lists its packs in z3d.toml's `[packs]` (`pulse = "0.1.0"`). z3d keeps the game in
//! step with that list: the pack's files in the game, its crate in Cargo.toml (pointed at the
//! pack on this machine by `.cargo/config.toml`, like the engine), and `src/packs.rs`, which
//! adds each crate's plugin. Copied files that someone changed are kept, unless `--force`.
//!
//! A pack works from the engine it was made for upwards: a new engine never refuses it. One
//! not tested with the game's engine gets a note, and when it does turn out not to build, z3d
//! says which pack it is ([`broken`]).
//!
//! Packs on this computer live in `~/.z3d/packs/<name>/<version>/`. They come from the
//! catalog (`packs.toml` in the packs repository's newest release, with each pack's archive
//! and checksum in the release it came out in), from a folder of pack folders
//! (`Z3D_PACKS_DIR`, or a checkout of the packs repository, `Z3D-Engine-Packs/`, beside the
//! engine's checkout when z3d was built from it, unless `Z3D_PACKS_URL` points at releases to
//! try), or from an archive (`z3d pack install <file or URL>`).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, File};
use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;
use toml_edit::{DocumentMut, Item, Table};

use crate::download::{self, Checksum, Download, z3d_home};
use crate::engine::{PatchedCrate, Project, Result};
use crate::run::emit;
use crate::skills::{Kind, SKILL_FOLDERS};

/// A pack's manifest file.
pub const MANIFEST: &str = "pack.toml";
/// The catalog of released packs, in each release of the packs repository.
pub const CATALOG: &str = "packs.toml";
/// The official packs' repository on GitHub: their sources, and releases holding their
/// archives and the catalog. Released apart from z3d.
pub const REPOSITORY: &str = "ig-shadow-walker/Z3D-Engine-Packs";
/// Its checkout's folder name, looked for beside the engine's checkout.
pub const CHECKOUT: &str = "Z3D-Engine-Packs";
/// Where the packs' releases are, in place of the repository's (to try a catalog before
/// uploading it: serve the folder `z3d pack publish` wrote).
pub const URL_VAR: &str = "Z3D_PACKS_URL";
/// A folder of pack folders to use instead of the catalog (for making and testing packs).
pub const DIR_VAR: &str = "Z3D_PACKS_DIR";
/// Packs `z3d setup` downloads without asking (names, separated by commas or spaces).
pub const SETUP_VAR: &str = "Z3D_PACKS";
/// The file z3d writes in a Z3D game, which adds each pack's plugin.
pub const PACKS_RS: &str = "src/packs.rs";

/// What `pack.toml` says.
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub description: String,
    /// The z3d versions it was tested with: a version requirement, such as "0.1". It works
    /// from the oldest of them upwards; later ones it doesn't name get a note.
    pub z3d: String,
    /// Who made it: a name or an alias, shown to everyone who adds the pack.
    #[serde(default)]
    pub author: String,
    /// Other packs it needs: name = version requirement.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub requires: BTreeMap<String, String>,
}

/// A pack, unpacked in a folder.
#[derive(Clone, Debug)]
pub struct Pack {
    pub manifest: Manifest,
    pub dir: PathBuf,
    /// Where it was downloaded from, when that's an address of its own (not the catalog):
    /// z3d.toml records it, so the game gets the same pack on any computer.
    pub hosted: Option<Hosted>,
}

/// A pack's archive at an address of its own, and the archive's checksum.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hosted {
    pub url: String,
    pub sha256: String,
}

/// A file a pack puts in a game: where it goes (relative to the game) and where it comes from.
type GameFile = (String, PathBuf);

impl Pack {
    /// Reads and checks the pack in `dir`.
    pub fn load(dir: &Path) -> Result<Pack> {
        let path = dir.join(MANIFEST);
        let text = fs::read_to_string(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let manifest: Manifest = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let pack = Pack { manifest, dir: dir.to_path_buf(), hosted: None };
        pack.check().map_err(|e| format!("The pack in {}: {e}", dir.display()))?;
        Ok(pack)
    }

    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    pub fn version(&self) -> &str {
        &self.manifest.version
    }

    fn check(&self) -> Result<()> {
        let m = &self.manifest;
        check_name(&m.name)?;
        semver::Version::parse(&m.version).map_err(|e| format!("version `{}` isn't a version: {e}", m.version))?;
        semver::VersionReq::parse(&m.z3d).map_err(|e| format!("z3d = `{}` isn't a version requirement: {e}", m.z3d))?;
        for (name, requirement) in &m.requires {
            check_name(name)?;
            semver::VersionReq::parse(requirement).map_err(|e| format!("requires {name} = `{requirement}` isn't a version requirement: {e}"))?;
        }
        if m.description.trim().is_empty() {
            return Err("pack.toml needs a description: one sentence saying what the pack adds to a game".into());
        }
        if m.author.trim().is_empty() {
            return Err("pack.toml needs an author: your name or an alias, shown to everyone who adds the pack".into());
        }
        if self.engines().is_empty() {
            return Err("it has neither a z3d/ nor a threejs/ folder".into());
        }
        if let Some(dir) = self.crate_dir() {
            let manifest = crate::engine::read_manifest(&dir.join("Cargo.toml"))?;
            let package = manifest.get("package");
            let field = |name: &str| package.and_then(|p| p.get(name)).and_then(|v| v.as_str());
            if field("name") != Some(self.crate_name().as_str()) {
                return Err(format!("its crate (z3d/crate) must be named {}", self.crate_name()));
            }
            if field("version") != Some(m.version.as_str()) {
                return Err(format!("its crate's version must be the pack's ({})", m.version));
            }
        }
        for kind in self.engines() {
            for skill in self.skills(kind) {
                let prefix = format!("z3d-pack-{}", m.name);
                if skill != prefix && !skill.starts_with(&format!("{prefix}-")) {
                    return Err(format!("its skill {skill} must be named {prefix} or {prefix}-<something>"));
                }
                let file = self.part(kind).join("skills").join(&skill).join("SKILL.md");
                let text = fs::read_to_string(&file).map_err(|_| format!("its skill {skill} has no SKILL.md"))?;
                let named = crate::skills::split_frontmatter(&text)
                    .is_some_and(|(front, _)| front.lines().any(|l| l.trim() == format!("name: {skill}")));
                if !named {
                    return Err(format!("{skill}/SKILL.md must start with frontmatter naming it (name: {skill})"));
                }
            }
        }
        Ok(())
    }

    /// The engines it has a part for.
    pub fn engines(&self) -> Vec<Kind> {
        let mut kinds = Vec::new();
        if self.dir.join("z3d").is_dir() {
            kinds.push(Kind::Z3d);
        }
        if self.dir.join("threejs").is_dir() {
            kinds.push(Kind::Threejs);
        }
        kinds
    }

    fn part(&self, kind: Kind) -> PathBuf {
        self.dir.join(match kind {
            Kind::Z3d => "z3d",
            Kind::Threejs => "threejs",
        })
    }

    /// Its Rust crate, if it has one.
    pub fn crate_dir(&self) -> Option<PathBuf> {
        let dir = self.dir.join("z3d/crate");
        dir.join("Cargo.toml").is_file().then_some(dir)
    }

    pub fn crate_name(&self) -> String {
        crate_name(self.name())
    }

    /// Its skills for games of `kind`.
    pub fn skills(&self, kind: Kind) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.part(kind).join("skills"))
            .map(|entries| entries.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    /// The files it puts into a game of `kind`, by where they go in the game.
    pub fn files(&self, kind: Kind) -> Vec<GameFile> {
        let part = self.part(kind);
        let name = self.name();
        let mut files = Vec::new();
        let mut copy = |from: &str, to: &str| {
            for relative in walk(&part.join(from)) {
                files.push((format!("{to}/{relative}"), part.join(from).join(&relative)));
            }
        };
        match kind {
            Kind::Z3d => copy("assets", &format!("assets/packs/{name}")),
            Kind::Threejs => {
                copy("src", &format!("src/packs/{name}"));
                copy("public", &format!("public/packs/{name}"));
            }
        }
        for folder in SKILL_FOLDERS {
            copy("skills", folder);
        }
        files.sort();
        files
    }

    /// Bytes on disk (without a crate's build output).
    pub fn size(&self) -> u64 {
        walk(&self.dir).iter().filter_map(|f| fs::metadata(self.dir.join(f)).ok()).map(|m| m.len()).sum()
    }

    /// Whether the engine is one the pack was tested with.
    pub fn tested(&self) -> bool {
        tested_with(&self.manifest.z3d, &engine_in_use())
    }

    /// Why its crate can't be built with engines later than the one it was made for, if so.
    fn crate_problem(&self) -> Option<String> {
        engine_line_problem(&crate::engine::read_manifest(&self.crate_dir()?.join("Cargo.toml")).ok()?)
    }

    /// Whether the engine is new enough for the pack.
    pub fn fits_this_z3d(&self) -> Result<()> {
        fits_z3d(self.name(), self.version(), &self.manifest.z3d)
    }

    fn listing(&self) -> Listing {
        Listing {
            name: self.manifest.name.clone(),
            version: self.manifest.version.clone(),
            description: self.manifest.description.clone(),
            z3d: self.manifest.z3d.clone(),
            engines: self.engines().into_iter().map(engine_key).map(String::from).collect(),
            author: self.manifest.author.clone(),
            requires: self.manifest.requires.clone(),
            release: String::new(),
            file: String::new(),
            sha256: String::new(),
            size: self.size(),
        }
    }
}

fn check_name(name: &str) -> Result<()> {
    let ok = name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.ends_with('-');
    if ok { Ok(()) } else { Err(format!("`{name}` isn't a pack name: lowercase letters, digits and dashes, starting with a letter")) }
}

pub fn crate_name(pack: &str) -> String {
    format!("z3d_pack_{}", pack.replace('-', "_"))
}

/// This z3d's version, which is also its engine's (they're released together).
fn this_z3d() -> semver::Version {
    semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("z3d's own version")
}

/// The engine of the game being worked on, when it isn't this z3d's own.
static GAME_ENGINE: std::sync::Mutex<Option<semver::Version>> = std::sync::Mutex::new(None);

/// Judges packs by the engine the game in `dir` is made with, from here on.
fn judge_for(dir: &Path, kind: Kind) -> Result<()> {
    let version = match kind {
        Kind::Z3d => match crate::engine::game_engine(dir)? {
            crate::engine::GameEngine::Older(version) => Some(version),
            crate::engine::GameEngine::Own(_) => None,
        },
        Kind::Threejs => None,
    };
    *GAME_ENGINE.lock().unwrap_or_else(|e| e.into_inner()) = version;
    Ok(())
}

/// The engine version packs are judged by: the game's, or this z3d's.
fn engine_in_use() -> semver::Version {
    GAME_ENGINE.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(this_z3d)
}

/// What gets the game a newer engine.
fn how_to_upgrade() -> String {
    let own = this_z3d();
    if engine_in_use() < own {
        format!("`z3d engine upgrade` moves this game to engine {own}")
    } else {
        "`z3d upgrade` moves this computer to the newest z3d and its engine".into()
    }
}

/// Whether a pack's `z3d` requirement names `engine`.
fn tested_with(requirement: &str, engine: &semver::Version) -> bool {
    semver::VersionReq::parse(requirement).is_ok_and(|r| r.matches(engine))
}

/// Why a pack's crate, by its Cargo.toml, can't be built with later engines. Cargo reads
/// `z3d_engine = "0.1.0"` as 0.1.x only, so a pack's crate says `">=0.1.0"`; the same for
/// `bevy`, when it names it (games point both at the engine's).
fn engine_line_problem(manifest: &toml::Table) -> Option<String> {
    let dependencies = manifest.get("dependencies")?;
    let wrong: Vec<String> = ["z3d_engine", "bevy"]
        .into_iter()
        .filter_map(|name| {
            let line = dependencies.get(name)?;
            let version = line.as_str().or_else(|| line.get("version").and_then(|v| v.as_str()));
            let wanted = version.and_then(|v| semver::VersionReq::parse(v).ok());
            if wanted.as_ref().is_some_and(|r| r.matches(&semver::Version::new(u64::MAX, 0, 0))) {
                return None;
            }
            let from = wanted.map_or_else(|| if name == "bevy" { "<its version>".into() } else { this_z3d().to_string() }, |r| crate::engine::lower_bound(&r).to_string());
            Some(format!("{name} = \">={from}\""))
        })
        .collect();
    (!wrong.is_empty()).then(|| {
        format!("its crate's Cargo.toml must take later engines too, so a new one doesn't shut it out: {} (keep the line's features, if any)", wrong.join(" and "))
    })
}

/// Tells about packs not tested with the engine in use.
pub fn note_untested(packs: &[Pack], json: bool) {
    for pack in packs.iter().filter(|p| !p.tested()) {
        notice(
            json,
            "untested_pack",
            &format!(
                "The {} pack {} was made for z3d {} and its maker hasn't said it's tested with {}. It should work; if something looks wrong, look there first.",
                pack.name(),
                pack.version(),
                pack.manifest.z3d,
                engine_in_use()
            ),
        );
    }
}

/// A pack whose own code doesn't build with the game's engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Broken {
    pub name: String,
    pub version: String,
    pub engine: String,
    /// What to tell the person.
    pub message: String,
}

/// The game's packs that `is_broken` picks (by pack), with what to do about each.
pub fn broken(dir: &Path, is_broken: impl Fn(&str) -> bool) -> Vec<Broken> {
    let engine = engine_in_use();
    let Ok(listed) = listed(dir) else { return Vec::new() };
    listed
        .iter()
        .filter(|(name, _)| is_broken(name))
        .map(|(name, entry)| {
            let made_for = locate(name, &entry.version).filter(|p| !p.tested()).map(|p| format!(" (it was made for z3d {})", p.manifest.z3d)).unwrap_or_default();
            Broken {
                name: name.clone(),
                version: entry.version.clone(),
                engine: engine.to_string(),
                message: format!(
                    "The {name} pack {} doesn't work with engine {engine}{made_for}: the errors are in the pack's own code, not in the game's. \
                     `z3d pack update {name}` takes a newer version if there is one, and `z3d pack remove {name}` takes it out; otherwise its maker has to update it.",
                    entry.version
                ),
            }
        })
        .collect()
}

/// Whether a pack is being checked by its maker, who wants every error.
pub fn checking() -> bool {
    CHECKING.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Whether the engine is new enough for a pack that asks for z3d `requirement`, and if not,
/// what to do. (An engine later than the ones it names is fine: see [`note_untested`].)
fn fits_z3d(name: &str, version: &str, requirement: &str) -> Result<()> {
    semver::VersionReq::parse(requirement).map_err(|e| format!("{name} {version}: z3d = `{requirement}`: {e}"))?;
    if needs_newer_z3d(requirement) {
        return Err(format!(
            "The {name} pack {version} needs z3d {requirement}: it builds on parts of the engine newer than {}. {}; then try again.",
            engine_in_use(),
            how_to_upgrade()
        ));
    }
    Ok(())
}

/// Whether a pack's z3d requirement starts at a newer engine than the one in use.
fn needs_newer_z3d(requirement: &str) -> bool {
    semver::VersionReq::parse(requirement).is_ok_and(|wanted| crate::engine::lower_bound(&wanted) > engine_in_use())
}

fn engine_key(kind: Kind) -> &'static str {
    match kind {
        Kind::Z3d => "z3d",
        Kind::Threejs => "threejs",
    }
}

fn engine_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Z3d => "Z3D",
        Kind::Threejs => "three.js",
    }
}

/// Files under `dir`, relative to it, sorted; hidden files and Cargo's `target/` left out.
fn walk(dir: &Path) -> Vec<String> {
    fn visit(root: &Path, dir: &Path, found: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "target" {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                visit(root, &path, found);
            } else if let Ok(relative) = path.strip_prefix(root) {
                found.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut found = Vec::new();
    visit(dir, dir, &mut found);
    found.sort();
    found
}

// ---------------------------------------------------------------------------------------
// Where packs come from.

/// A pack in the catalog.
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
pub struct Listing {
    pub name: String,
    pub version: String,
    pub description: String,
    pub z3d: String,
    pub engines: Vec<String>,
    #[serde(default)]
    pub author: String,
    /// The tag of the packs release its archive is in.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub release: String,
    /// The archive's file name in that release.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    /// The archive's size in bytes (a local folder's size for local packs).
    pub size: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub requires: BTreeMap<String, String>,
}

#[derive(Deserialize, Serialize, Default)]
struct Catalog {
    #[serde(default, rename = "pack")]
    packs: Vec<Listing>,
}

/// Where this z3d finds packs.
enum Source {
    /// A folder of pack folders, used in place (`Z3D_PACKS_DIR`, or the packs repository's
    /// checkout beside the engine's when z3d was built from it).
    Folder(PathBuf),
    /// The catalog in the packs repository's newest release.
    Catalog,
}

/// The packs repository's releases (`Z3D_PACKS_URL` in its place).
pub fn releases_url() -> String {
    env::var(URL_VAR).unwrap_or_else(|_| format!("https://github.com/{REPOSITORY}/releases"))
}

/// A folder of pack sources on this computer: `Z3D_PACKS_DIR`, or the packs repository's
/// checkout beside the engine's (when this z3d was built in the engine's checkout).
pub fn sources_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os(DIR_VAR) {
        return Some(PathBuf::from(dir));
    }
    let engine = crate::engine::checkout_of_this_binary()?;
    let dir = engine.parent()?.join(CHECKOUT);
    dir.is_dir().then_some(dir)
}

fn source() -> Source {
    if let Some(dir) = env::var_os(DIR_VAR) {
        return Source::Folder(PathBuf::from(dir));
    }
    // Trying out releases before uploading them: their catalog, even beside a checkout.
    if env::var_os(URL_VAR).is_some() {
        return Source::Catalog;
    }
    match sources_dir() {
        Some(dir) => Source::Folder(dir),
        None => Source::Catalog,
    }
}

fn describe_source(source: &Source) -> String {
    match source {
        Source::Folder(dir) => format!("the folder {}", dir.display()),
        Source::Catalog => format!("the packs catalog ({}/latest/download/{CATALOG})", releases_url()),
    }
}

/// The packs in a folder of pack folders.
fn folder_packs(dir: &Path) -> Result<Vec<Pack>> {
    let mut packs = Vec::new();
    let entries = fs::read_dir(dir).map_err(|e| format!("Couldn't read {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        if entry.path().join(MANIFEST).is_file() {
            packs.push(Pack::load(&entry.path())?);
        }
    }
    packs.sort_by(|a, b| a.name().cmp(b.name()));
    Ok(packs)
}

fn fetch_catalog() -> Result<Vec<Listing>> {
    let url = format!("{}/latest/download/{CATALOG}", releases_url());
    let text = crate::release::fetch_text(&url)?;
    let catalog: Catalog = toml::from_str(&text).map_err(|e| format!("{url} isn't a pack catalog: {e}"))?;
    Ok(catalog.packs)
}

/// Every pack this z3d can get, newest version of each name first.
fn available(source: &Source) -> Result<Vec<Listing>> {
    let mut list = match source {
        Source::Folder(dir) => folder_packs(dir)?.iter().map(Pack::listing).collect(),
        Source::Catalog => fetch_catalog()?,
    };
    list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| version_of(&b.version).cmp(&version_of(&a.version))));
    Ok(list)
}

fn version_of(text: &str) -> semver::Version {
    semver::Version::parse(text).unwrap_or(semver::Version::new(0, 0, 0))
}

/// Where packs live on this computer: `~/.z3d/packs`.
pub fn store() -> Result<PathBuf> {
    Ok(z3d_home()?.join("packs"))
}

/// The pack folder being checked (`z3d pack check`, `z3d release`): used in place of any copy, so
/// the compiler's messages point at the maker's own files.
static CHECKING: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

fn set_checking(dir: &Path) {
    *CHECKING.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir.to_path_buf());
}

/// The pack `name` at `version`, if it's on this computer (or in the folder packs come from).
pub fn locate(name: &str, version: &str) -> Option<Pack> {
    let checking = CHECKING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(dir) = checking {
        if let Ok(pack) = Pack::load(&dir) {
            if pack.name() == name && pack.version() == version {
                return Some(pack);
            }
        }
    }
    if let Source::Folder(dir) = source() {
        if let Ok(pack) = Pack::load(&dir.join(name)) {
            if pack.version() == version {
                return Some(pack);
            }
        }
    }
    let dir = store().ok()?.join(name).join(version);
    Pack::load(&dir).ok().filter(|p| p.name() == name && p.version() == version)
}

/// Versions of `name` on this computer, newest first.
fn stored_versions(name: &str) -> Vec<String> {
    let Ok(dir) = store().map(|s| s.join(name)) else { return Vec::new() };
    let mut versions: Vec<String> = fs::read_dir(dir)
        .map(|entries| entries.flatten().filter(|e| e.path().join(MANIFEST).is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    versions.sort_by_key(|v| std::cmp::Reverse(version_of(v)));
    versions
}

/// What `z3d pack add` and `install` are asked for.
enum Request {
    /// A pack by name, maybe with a version requirement (`name@0.2`).
    Named(String, Option<semver::VersionReq>),
    /// A pack's archive at an address.
    Url(String),
    /// A pack's archive on this computer.
    File(PathBuf),
    /// A pack's folder on this computer (while making one).
    Folder(PathBuf),
}

fn parse_request(text: &str) -> Result<Request> {
    if text.starts_with("https://") || text.starts_with("http://") {
        return Ok(Request::Url(text.to_string()));
    }
    let path = Path::new(text);
    if path.is_file() {
        return Ok(Request::File(path.to_path_buf()));
    }
    if path.join(MANIFEST).is_file() {
        return Ok(Request::Folder(path.to_path_buf()));
    }
    let (name, requirement) = match text.split_once('@') {
        Some((name, req)) => (name, Some(semver::VersionReq::parse(req).map_err(|e| format!("`{req}` isn't a version requirement: {e}"))?)),
        None => (text, None),
    };
    check_name(name).map_err(|e| format!("{e} (or give a pack's URL, archive or folder)"))?;
    Ok(Request::Named(name.to_string(), requirement))
}

/// Every version of `name` z3d knows of (from where packs come from, and on this computer),
/// newest first, and the problem reading the source if there was one.
fn versions_of(name: &str, source: &Source) -> (Vec<Listing>, Option<String>) {
    match available(source) {
        Ok(list) => (versions_in(name, &list), None),
        Err(problem) => (versions_in(name, &[]), Some(problem)),
    }
}

/// `name`'s versions in `list` and on this computer, newest first.
fn versions_in(name: &str, list: &[Listing]) -> Vec<Listing> {
    let mut list: Vec<Listing> = list.iter().filter(|l| l.name == name).cloned().collect();
    for version in stored_versions(name) {
        if !list.iter().any(|l| l.version == version) {
            if let Some(pack) = locate(name, &version) {
                list.push(pack.listing());
            }
        }
    }
    list.sort_by_key(|l| std::cmp::Reverse(version_of(&l.version)));
    list
}

/// The newest version of pack `name` that the engine in use is new enough for (and that meets `requirement`),
/// downloaded if it isn't on this computer yet. Says so when a newer one needs a newer z3d.
fn get(name: &str, requirement: Option<&semver::VersionReq>, json: bool) -> Result<Pack> {
    let source = source();
    let (named, problem) = versions_of(name, &source);
    if named.is_empty() {
        if let Some(problem) = problem {
            return Err(problem);
        }
        let names: BTreeSet<String> = available(&source).unwrap_or_default().into_iter().map(|l| l.name).collect();
        return Err(format!(
            "There's no pack called {name} in {}. Packs there: {}. (A pack hosted elsewhere is added by its URL.)",
            describe_source(&source),
            if names.is_empty() { "none yet".to_string() } else { names.into_iter().collect::<Vec<_>>().join(", ") }
        ));
    }
    let wanted: Vec<&Listing> = named.iter().filter(|l| requirement.is_none_or(|r| r.matches(&version_of(&l.version)))).collect();
    if wanted.is_empty() {
        let versions: Vec<&str> = named.iter().map(|l| l.version.as_str()).collect();
        return Err(format!("No version of the {name} pack matches {}; there are {}.", requirement.unwrap(), versions.join(", ")));
    }
    let Some(chosen) = wanted.iter().find(|l| fits_z3d(&l.name, &l.version, &l.z3d).is_ok()) else {
        return Err(fits_z3d(name, &wanted[0].version, &wanted[0].z3d).err().unwrap_or_default());
    };
    if let Some(newer) = wanted.iter().take_while(|l| l.version != chosen.version).find(|l| needs_newer_z3d(&l.z3d)) {
        notice(
            json,
            "newer_pack_needs_upgrade",
            &format!(
                "The {name} pack {} is newer and needs z3d {}; engine {} takes {}. {}; then `z3d pack update {name}` takes it.",
                newer.version, newer.z3d, engine_in_use(), chosen.version, how_to_upgrade()
            ),
        );
    }
    if let Some(pack) = locate(name, &chosen.version) {
        return Ok(pack);
    }
    download_listing(chosen, json)
}

fn notice(json: bool, kind: &str, message: &str) {
    if json {
        emit(json!({ "event": "notice", "kind": kind, "message": message }));
    } else {
        eprintln!("Note: {message}");
    }
}

/// The pack `name` at exactly `version` (from its own address when the game got it from one):
/// on this computer, or downloaded.
pub fn ensure(name: &str, version: &str, hosted: Option<&Hosted>, json: bool) -> Result<Pack> {
    if let Some(mut pack) = locate(name, version) {
        pack.hosted = hosted.cloned();
        return Ok(pack);
    }
    if let Some(hosted) = hosted {
        let pack = download_url(&hosted.url, Some(&hosted.sha256), json)?;
        if pack.name() != name || pack.version() != version {
            return Err(format!("{} holds the {} pack {}, not {name} {version}.", hosted.url, pack.name(), pack.version()));
        }
        return Ok(pack);
    }
    let source = source();
    let list = available(&source).map_err(|e| format!("The {name} pack {version} isn't on this computer, and z3d couldn't look for it: {e}"))?;
    match list.iter().find(|l| l.name == name && l.version == version) {
        Some(listing) => download_listing(listing, json),
        None => Err(format!("The {name} pack {version} isn't on this computer or in {}.", describe_source(&source))),
    }
}

fn download_listing(listing: &Listing, json: bool) -> Result<Pack> {
    if listing.file.is_empty() || listing.sha256.is_empty() {
        return Err(format!("The catalog has no archive for the {} pack {}.", listing.name, listing.version));
    }
    let url = format!("{}/download/{}/{}", releases_url(), listing.release, listing.file);
    if json {
        emit(json!({ "event": "pack_download", "pack": listing.name, "version": listing.version, "size_bytes": listing.size }));
    } else {
        eprintln!("Downloading the {} pack {} ({})", listing.name, listing.version, human_size(listing.size));
    }
    let pack = fetch_and_install(&url, &listing.sha256, json)?;
    if pack.name() != listing.name || pack.version() != listing.version {
        return Err(format!("The archive for the {} pack {} holds {} {} instead.", listing.name, listing.version, pack.name(), pack.version()));
    }
    Ok(pack)
}

/// A pack's archive at `url`, checked against `sha256` (or the `.sha256` file published
/// beside it), installed on this computer. The pack remembers where it came from.
fn download_url(url: &str, sha256: Option<&str>, json: bool) -> Result<Pack> {
    let sha256 = match sha256 {
        Some(hash) => hash.to_string(),
        None => published_sha256(url)?,
    };
    if json {
        emit(json!({ "event": "pack_download", "url": url }));
    } else {
        eprintln!("Downloading the pack at {url}");
    }
    let mut pack = fetch_and_install(url, &sha256, json)?;
    pack.hosted = Some(Hosted { url: url.to_string(), sha256 });
    Ok(pack)
}

/// The checksum published beside an archive, as `<url>.sha256` (`z3d pack build` writes it).
fn published_sha256(url: &str) -> Result<String> {
    let text = crate::release::fetch_text(&format!("{url}.sha256"))
        .map_err(|e| format!("{e}. A pack's archive is published with its checksum beside it (<url>.sha256, which `z3d pack build` writes); or pass it with --sha256."))?;
    text.split_whitespace()
        .next()
        .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_string)
        .ok_or_else(|| format!("{url}.sha256 doesn't hold a sha256 checksum."))
}

fn fetch_and_install(url: &str, sha256: &str, json: bool) -> Result<Pack> {
    let store = store()?;
    let _lock = download::lock(&store, json)?;
    let archive = download::fetch(&Download { url: url.to_string(), checksum: Checksum::Sha256(sha256.to_string()) }, &store.join(".downloads"), "the pack", json)?;
    let pack = install_archive(&archive, false);
    let _ = fs::remove_file(&archive);
    pack
}

/// A pack's folder (while making one), copied onto this computer, replacing that version.
fn install_folder(dir: &Path) -> Result<Pack> {
    let staging = store()?.join(".packing");
    let (archive, _) = pack_archive(dir, &staging, false)?;
    let _lock = download::lock(&store()?, false)?;
    let pack = install_archive(&archive, true);
    let _ = fs::remove_dir_all(&staging);
    pack
}

/// Unpacks a pack archive into the store. A version already there with other contents is
/// refused (a pack's version never changes once it's out), unless `replace`.
fn install_archive(archive: &Path, replace: bool) -> Result<Pack> {
    let store = store()?;
    let incoming = store.join(".incoming");
    download::unpack(archive, &incoming)?;
    let top = fs::read_dir(&incoming)
        .map_err(|e| format!("Couldn't read {}: {e}", incoming.display()))?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join(MANIFEST).is_file())
        .ok_or_else(|| format!("{} isn't a pack: it has no {MANIFEST}.", archive.display()))?;
    let unpacked = Pack::load(&top)?;
    let destination = store.join(unpacked.name()).join(unpacked.version());
    if destination.exists() {
        if !replace && !same_files(&destination, &top) {
            let _ = fs::remove_dir_all(&incoming);
            return Err(format!(
                "The {} pack {} is already on this computer with other contents. A pack's version doesn't change once it's out: \
                 its maker gives new contents a new version. To replace it anyway, delete {} first.",
                unpacked.name(),
                unpacked.version(),
                destination.display()
            ));
        }
        fs::remove_dir_all(&destination).map_err(|e| format!("Couldn't replace {}: {e}", destination.display()))?;
    }
    fs::create_dir_all(destination.parent().unwrap()).map_err(|e| format!("Couldn't create {}: {e}", destination.display()))?;
    fs::rename(&top, &destination).map_err(|e| format!("Couldn't move the pack into {}: {e}", destination.display()))?;
    let _ = fs::remove_dir_all(&incoming);
    Pack::load(&destination)
}

/// Whether two folders hold the same files with the same contents.
fn same_files(a: &Path, b: &Path) -> bool {
    let files = walk(a);
    files == walk(b) && files.iter().all(|f| fs::read(a.join(f)).ok() == fs::read(b.join(f)).ok())
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else {
        format!("{} KB", bytes.div_ceil(1024).max(1))
    }
}

// ---------------------------------------------------------------------------------------
// Packing (for releases and pack makers).

/// The archive's file name for a pack.
pub fn archive_name(name: &str, version: &str) -> String {
    format!("z3d-pack-{name}-{version}.tar.gz")
}

/// Packs the pack in `dir` into `output`: `z3d-pack-<name>-<version>.tar.gz`, with a
/// `.sha256` file beside it unless `sidecar` is false. Returns its catalog listing (without
/// its release).
pub fn pack_archive(dir: &Path, output: &Path, sidecar: bool) -> Result<(PathBuf, Listing)> {
    let pack = Pack::load(dir)?;
    if let Some(problem) = pack.crate_problem() {
        return Err(format!("The {} pack can't be packed yet: {problem}.", pack.name()));
    }
    fs::create_dir_all(output).map_err(|e| format!("Couldn't create {}: {e}", output.display()))?;
    let file_name = archive_name(pack.name(), pack.version());
    let path = output.join(&file_name);
    let file = File::create(&path).map_err(|e| format!("Couldn't create {}: {e}", path.display()))?;
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::best()));
    let top = PathBuf::from(format!("{}-{}", pack.name(), pack.version()));
    for relative in walk(&pack.dir) {
        crate::bundle::add_file(&mut tar, &pack.dir.join(&relative), &top.join(&relative))?;
    }
    tar.into_inner().and_then(|gz| gz.finish()).map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    let sha256 = crate::bundle::sha256_of(&path)?;
    if sidecar {
        fs::write(output.join(format!("{file_name}.sha256")), format!("{sha256}  {file_name}\n"))
            .map_err(|e| format!("Couldn't write the checksum next to {}: {e}", path.display()))?;
    }
    let mut listing = pack.listing();
    listing.file = file_name;
    listing.sha256 = sha256;
    listing.size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    Ok((path, listing))
}

/// What adding a listing to the catalog did.
#[derive(Debug, PartialEq)]
enum Merged {
    /// A version the catalog didn't have.
    New,
    /// The catalog already has this version with the same contents.
    Same,
}

/// Adds `listing` to `catalog`. A version already published with other contents is refused:
/// games pin exact versions, so a version, once out, never changes.
fn merge_listing(catalog: &mut Vec<Listing>, listing: Listing) -> Result<Merged> {
    if let Some(existing) = catalog.iter().find(|l| l.name == listing.name && l.version == listing.version) {
        return if existing.sha256 == listing.sha256 {
            Ok(Merged::Same)
        } else {
            Err(format!(
                "The {} pack {} is already published with other contents. A published version never changes (games pin it): \
                 raise the version in its pack.toml (and its crate's Cargo.toml), then publish again.",
                listing.name, listing.version
            ))
        };
    }
    catalog.push(listing);
    catalog.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| version_of(&b.version).cmp(&version_of(&a.version))));
    Ok(Merged::New)
}

/// The catalog as published now (empty when no release has one yet). Any other failure is an
/// error: a new catalog must keep every version already out.
pub fn published_catalog() -> Result<Vec<Listing>> {
    match fetch_catalog() {
        Ok(list) => Ok(list),
        Err(problem) if problem.contains("404") => Ok(Vec::new()),
        Err(problem) => Err(format!("Couldn't read the published pack catalog ({problem}). A new one must keep every version already out, so z3d stops here.")),
    }
}

/// Packs the packs in `dir` (those named, or all) into `output` against `catalog`, with
/// their archives in the packs release `tag`, and writes the new catalog there. Returns the
/// archives to upload, and what it did with each pack.
fn pack_into(dir: &Path, names: &[String], tag: &str, output: &Path, mut catalog: Vec<Listing>) -> Result<(Vec<PathBuf>, Vec<String>)> {
    let packs = if dir.is_dir() { folder_packs(dir)? } else { Vec::new() };
    for name in names {
        if !packs.iter().any(|p| p.name() == name) {
            return Err(format!("There's no pack called {name} in {}.", dir.display()));
        }
    }
    fs::create_dir_all(output).map_err(|e| format!("Couldn't create {}: {e}", output.display()))?;
    let mut upload = Vec::new();
    let mut said = Vec::new();
    for pack in packs.iter().filter(|p| names.is_empty() || names.iter().any(|n| n == p.name())) {
        let (archive, mut listing) = pack_archive(&pack.dir, output, false)?;
        listing.release = tag.to_string();
        match merge_listing(&mut catalog, listing)? {
            Merged::New => {
                upload.push(archive);
                said.push(format!("{} {} (new)", pack.name(), pack.version()));
            }
            Merged::Same => {
                let _ = fs::remove_file(&archive);
                said.push(format!("{} {} (already published)", pack.name(), pack.version()));
            }
        }
    }
    let text = toml::to_string(&Catalog { packs: catalog }).map_err(|e| format!("Couldn't write the pack catalog: {e}"))?;
    let catalog_path = output.join(CATALOG);
    fs::write(&catalog_path, format!("# The packs z3d can download (`z3d packs`). Written by `z3d pack publish`.\n\n{text}"))
        .map_err(|e| format!("Couldn't write {CATALOG}: {e}"))?;
    upload.push(catalog_path);
    Ok((upload, said))
}

/// Today's date as `YYYY-MM-DD` (UTC), for a packs release's default tag.
fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `z3d pack publish [names] [--release TAG]`: puts new pack versions out, apart from z3d's
/// releases. Packs the packs repository's packs into a new packs release (`TAG`, by default
/// `packs-<today>`) with a catalog that keeps every version already out, and prints the
/// command that creates it; it uploads nothing.
pub fn publish(names: &[String], output: Option<PathBuf>, tag: Option<String>, json: bool) -> Result<u8> {
    let dir = sources_dir().ok_or_else(|| {
        format!("Packs are published from a checkout of the packs repository ({REPOSITORY}): put it beside the engine's checkout as {CHECKOUT}/, or set {DIR_VAR} to it.")
    })?;
    let tag = tag.unwrap_or_else(|| format!("packs-{}", today()));
    let catalog = published_catalog()?;
    let output = output.unwrap_or_else(|| dir.join("target/publish").join(&tag));
    let _ = fs::remove_dir_all(&output);
    let (upload, said) = pack_into(&dir, names, &tag, &output, catalog)?;
    let files: Vec<String> = upload.iter().map(|p| p.display().to_string()).collect();
    let command = format!("gh release create {tag} --repo {REPOSITORY} --title \"Packs {tag}\" --notes \"{}\" {}", said.join(", "), files.join(" "));
    if json {
        emit(json!({ "event": "packs_ready", "release": tag, "packs": said, "files": files, "upload": command }));
    } else {
        eprintln!("Packs for the packs release {tag}:");
        for line in &said {
            eprintln!("  {line}");
        }
        if upload.len() == 1 {
            eprintln!("No new versions; nothing to publish.");
        } else {
            eprintln!("\nTo publish them, make the release with them (its catalog becomes the one z3d reads):");
            eprintln!("  {command}");
        }
    }
    Ok(0)
}

// ---------------------------------------------------------------------------------------
// Packs in a game.

/// A pack a game lists: its version, and its own address when it doesn't come from the catalog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Listed {
    pub version: String,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub hosted: Option<Hosted>,
}

/// The packs z3d.toml's `[packs]` lists: `name = "version"`, or for a pack from its own
/// address `name = { version = "...", url = "...", sha256 = "..." }`.
pub fn listed(dir: &Path) -> Result<BTreeMap<String, Listed>> {
    let path = dir.join("z3d.toml");
    let text = fs::read_to_string(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    let table: toml::Table = text.parse().map_err(|e| format!("{}: {e}", path.display()))?;
    let mut packs = BTreeMap::new();
    if let Some(section) = table.get("packs") {
        let section = section.as_table().ok_or("z3d.toml's `packs` must be a table: [packs] with name = \"version\" lines")?;
        for (name, value) in section {
            check_name(name)?;
            let entry = match value {
                toml::Value::String(version) => Listed { version: version.clone(), hosted: None },
                toml::Value::Table(t) => {
                    let field = |key: &str| t.get(key).and_then(|v| v.as_str()).map(str::to_string);
                    let version = field("version").ok_or_else(|| format!("z3d.toml's [packs] {name} needs a version"))?;
                    let hosted = match (field("url"), field("sha256")) {
                        (Some(url), Some(sha256)) => Some(Hosted { url, sha256 }),
                        (None, None) => None,
                        _ => return Err(format!("z3d.toml's [packs] {name} needs both url and sha256, or neither")),
                    };
                    Listed { version, hosted }
                }
                _ => return Err(format!("z3d.toml's [packs] {name} must be a version, such as \"0.1.0\"")),
            };
            semver::Version::parse(&entry.version).map_err(|e| format!("z3d.toml's [packs] {name} = \"{}\" isn't a version: {e}", entry.version))?;
            packs.insert(name.clone(), entry);
        }
    }
    Ok(packs)
}

/// z3d.toml's text with `[packs]` set to `packs` (comments and everything else kept).
fn with_listed(text: &str, packs: &BTreeMap<String, Listed>) -> Result<String> {
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("z3d.toml isn't valid TOML: {e}"))?;
    if packs.is_empty() {
        doc.remove("packs");
        return Ok(doc.to_string());
    }
    let fresh = !doc.contains_key("packs");
    let table = doc.entry("packs").or_insert(Item::Table(Table::new())).as_table_mut().ok_or("z3d.toml's `packs` isn't a table")?;
    let stale: Vec<String> = table.iter().map(|(k, _)| k.to_string()).filter(|k| !packs.contains_key(k)).collect();
    for name in stale {
        table.remove(&name);
    }
    for (name, entry) in packs {
        let value = match &entry.hosted {
            None => toml_edit::value(entry.version.as_str()),
            Some(hosted) => {
                let mut inline = toml_edit::InlineTable::new();
                inline.insert("version", entry.version.as_str().into());
                inline.insert("url", hosted.url.as_str().into());
                inline.insert("sha256", hosted.sha256.as_str().into());
                Item::Value(toml_edit::Value::InlineTable(inline))
            }
        };
        let unchanged = table.get(name).is_some_and(|old| old.to_string().trim() == value.to_string().trim());
        if !unchanged {
            table.insert(name, value);
        }
    }
    if fresh {
        table.decor_mut().set_prefix(
            "\n# Packs: add-ons this game uses, at these versions (a pack from its own address also says\n\
             # where it is, and its checksum). `z3d pack add`, `remove` and `update` change this list\n\
             # and keep the game's files of each pack in step.\n",
        );
    }
    Ok(doc.to_string())
}

/// A file or setting z3d looked at while changing a game's packs.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Change {
    pub path: String,
    /// "written", "removed", "kept" (changed here; --force replaces it), "left" (see the path)
    /// or "unchanged".
    pub action: &'static str,
}

/// Puts the files of `new` into the game and takes out those of `old` that `new` no longer
/// has. A file is replaced or removed only when it's still as a pack left it (or with
/// `force`); `old` are the packs as the game had them.
fn sync_files(dir: &Path, kind: Kind, new: &[Pack], old: &[Pack], force: bool) -> Result<Vec<Change>> {
    let new_files: BTreeMap<String, PathBuf> = new.iter().flat_map(|p| p.files(kind)).collect();
    let old_files: BTreeMap<String, PathBuf> = old.iter().flat_map(|p| p.files(kind)).collect();
    let mut changes = Vec::new();
    for (relative, source) in &new_files {
        let target = dir.join(relative);
        let wanted = fs::read(source).map_err(|e| format!("Couldn't read {}: {e}", source.display()))?;
        let current = fs::read(&target).ok();
        let as_left = old_files.get(relative).and_then(|old| fs::read(old).ok());
        let action = match &current {
            Some(bytes) if *bytes == wanted => "unchanged",
            Some(bytes) if !force && as_left.as_ref() != Some(bytes) => "kept",
            _ => {
                write(&target, &wanted)?;
                "written"
            }
        };
        changes.push(Change { path: relative.clone(), action });
    }
    for (relative, source) in &old_files {
        if new_files.contains_key(relative) {
            continue;
        }
        let target = dir.join(relative);
        let Ok(current) = fs::read(&target) else { continue };
        let as_left = fs::read(source).ok();
        if force || as_left.as_ref() == Some(&current) {
            fs::remove_file(&target).map_err(|e| format!("Couldn't remove {}: {e}", target.display()))?;
            remove_empty_parents(dir, &target);
            changes.push(Change { path: relative.clone(), action: "removed" });
        } else {
            changes.push(Change { path: relative.clone(), action: "kept" });
        }
    }
    Ok(changes)
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
    }
    fs::write(path, bytes).map_err(|e| format!("Couldn't write {}: {e}", path.display()))
}

/// Removes the folders above `file` that are now empty, up to (not including) the game's
/// folder and the places packs put things into.
fn remove_empty_parents(dir: &Path, file: &Path) {
    let keep: Vec<PathBuf> = ["assets", "src", "public", "assets/packs", "src/packs", "public/packs"]
        .iter()
        .chain(SKILL_FOLDERS)
        .map(|p| dir.join(p))
        .collect();
    let mut at = file.parent();
    while let Some(folder) = at {
        if folder == dir || keep.iter().any(|k| k == folder) || fs::remove_dir(folder).is_err() {
            break;
        }
        at = folder.parent();
    }
}

/// `src/packs.rs` for a Z3D game with `packs`.
pub fn packs_rs(packs: &[Pack]) -> String {
    let crates: Vec<String> = packs.iter().filter(|p| p.crate_dir().is_some()).map(Pack::crate_name).collect();
    let body = if crates.is_empty() {
        "    fn build(&self, _app: &mut App) {}\n".to_string()
    } else {
        let adds: String = crates.iter().map(|c| format!("        app.add_plugins({c}::Pack);\n")).collect();
        format!("    fn build(&self, app: &mut App) {{\n{adds}    }}\n")
    };
    format!(
        "//! The packs this game uses (z3d.toml's [packs]): each pack's plugin. z3d writes this file\n\
         //! when the list changes (`z3d pack add`, `remove`, `update`), so changes here are lost.\n\
         \n\
         use z3d_engine::prelude::*;\n\
         \n\
         /// Adds every pack's plugin; `src/lib.rs` adds this after `Z3dPlugins`.\n\
         pub struct Packs;\n\
         \n\
         impl Plugin for Packs {{\n{body}}}\n"
    )
}

/// Makes `src/lib.rs` add [`packs_rs`]'s plugin (games made before packs existed). Returns
/// whether it changed the file, or a message saying what to add by hand.
fn hook_lib(dir: &Path) -> Result<bool> {
    let path = dir.join("src/lib.rs");
    let by_hand = "Add `mod packs;` to src/lib.rs, and `.add_plugins(packs::Packs)` after the line that adds `Z3dPlugins`";
    let text = fs::read_to_string(&path).map_err(|e| format!("Couldn't read {}: {e}. {by_hand}.", path.display()))?;
    if text.contains("mod packs;") {
        return Ok(false);
    }
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let Some(plugins) = lines.iter().position(|l| l.trim_start().starts_with(".add_plugins(Z3dPlugins")) else {
        return Err(format!("z3d couldn't find where src/lib.rs adds Z3dPlugins. {by_hand}, then run the command again."));
    };
    if !lines[plugins].trim_end().ends_with(')') {
        return Err(format!("z3d couldn't find the end of the line that adds Z3dPlugins in src/lib.rs. {by_hand}, then run the command again."));
    }
    let indent: String = lines[plugins].chars().take_while(|c| c.is_whitespace()).collect();
    lines.insert(plugins + 1, format!("{indent}// The game's packs (z3d.toml's [packs]; z3d writes src/packs.rs)."));
    lines.insert(plugins + 2, format!("{indent}.add_plugins(packs::Packs)"));
    let at = lines.iter().position(|l| l.starts_with("use ")).unwrap_or(0);
    lines.insert(at, String::new());
    lines.insert(at, "mod packs;".into());
    let mut updated = lines.join("\n");
    if text.ends_with('\n') {
        updated.push('\n');
    }
    fs::write(&path, updated).map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    Ok(true)
}

/// Cargo.toml's text with a dependency on each crate of `packs` (and none on other packs).
fn with_crates(text: &str, packs: &[Pack]) -> Result<Option<String>> {
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("Cargo.toml isn't valid TOML: {e}"))?;
    let deps = doc.get_mut("dependencies").and_then(Item::as_table_mut).ok_or("Cargo.toml has no [dependencies]")?;
    let wanted: BTreeMap<String, String> = packs.iter().filter(|p| p.crate_dir().is_some()).map(|p| (p.crate_name(), p.version().to_string())).collect();
    let mut changed = false;
    let stale: Vec<String> = deps.iter().map(|(k, _)| k.to_string()).filter(|k| k.starts_with("z3d_pack_") && !wanted.contains_key(k)).collect();
    for name in stale {
        deps.remove(&name);
        changed = true;
    }
    for (name, version) in &wanted {
        if deps.get(name).and_then(|v| v.as_str()) != Some(version.as_str()) {
            deps.insert(name, toml_edit::value(version.as_str()));
            changed = true;
        }
    }
    Ok(changed.then(|| doc.to_string()))
}

/// Keeps a Z3D game's code in step with `packs`: Cargo.toml's dependencies and src/packs.rs
/// (and src/lib.rs's line that adds it, in games made before packs).
fn sync_code(dir: &Path, packs: &[Pack]) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    let any_crate = packs.iter().any(|p| p.crate_dir().is_some());
    let hooked = fs::read_to_string(dir.join("src/lib.rs")).is_ok_and(|t| t.contains("mod packs;"));
    if any_crate && !hooked && hook_lib(dir)? {
        changes.push(Change { path: "src/lib.rs (adds the packs' plugins)".into(), action: "written" });
    }
    let cargo = dir.join("Cargo.toml");
    let text = fs::read_to_string(&cargo).map_err(|e| format!("Couldn't read {}: {e}", cargo.display()))?;
    match with_crates(&text, packs)? {
        Some(updated) => {
            fs::write(&cargo, updated).map_err(|e| format!("Couldn't write {}: {e}", cargo.display()))?;
            changes.push(Change { path: "Cargo.toml (the packs' crates)".into(), action: "written" });
        }
        None => changes.push(Change { path: "Cargo.toml (the packs' crates)".into(), action: "unchanged" }),
    }
    if any_crate || hooked || dir.join(PACKS_RS).is_file() {
        let path = dir.join(PACKS_RS);
        let contents = packs_rs(packs);
        let action = if fs::read_to_string(&path).ok().as_deref() == Some(contents.as_str()) {
            "unchanged"
        } else {
            write(&path, contents.as_bytes())?;
            "written"
        };
        changes.push(Change { path: PACKS_RS.into(), action });
    }
    Ok(changes)
}

/// The crates of the game's packs that are on this computer, for `.cargo/config.toml`'s
/// patch list. Packs that aren't here yet are left out (builds get them first: [`ensure_game`]).
pub fn patched_crates(dir: &Path) -> Vec<PatchedCrate> {
    let Ok(packs) = listed(dir) else { return Vec::new() };
    packs
        .iter()
        .filter_map(|(name, entry)| locate(name, &entry.version))
        .filter_map(|pack| pack.crate_dir().map(|path| PatchedCrate { name: pack.crate_name(), path }))
        .collect()
}

/// Before a Z3D game builds: every pack it lists is on this computer (downloaded if not), can
/// be built with the game's engine, and its crates are in Cargo.toml and src/packs.rs. Files a
/// pack copied into the game aren't touched (`z3d pack update` does that). Returns the packs.
pub fn ensure_game(project: &Project, json: bool) -> Result<Vec<Pack>> {
    judge_for(&project.dir, Kind::Z3d)?;
    let packs = game_packs(&project.dir, json)?;
    for pack in &packs {
        if !pack.engines().contains(&Kind::Z3d) {
            return Err(format!("z3d.toml lists the {} pack, which has no part for Z3D games (only for three.js).", pack.name()));
        }
        // Cargo would stop with a message about versions that names no pack.
        if !pack.tested() && let Some(problem) = pack.crate_problem() {
            return Err(format!("The {} pack {} can't be built with engine {}: {problem}. Its maker has to change that.", pack.name(), pack.version(), engine_in_use()));
        }
    }
    sync_code(&project.dir, &packs)?;
    Ok(packs)
}

/// The packs the game lists, each on this computer (downloaded if not) and not in need of a
/// newer engine.
fn game_packs(dir: &Path, json: bool) -> Result<Vec<Pack>> {
    let mut packs = Vec::new();
    for (name, entry) in listed(dir)? {
        let pack = ensure(&name, &entry.version, entry.hosted.as_ref(), json)?;
        pack.fits_this_z3d().map_err(|e| {
            format!("{e}\nThis game has it at {}; `z3d pack add {name}@<version>` takes an older one (`z3d pack info {name}` lists them).", entry.version)
        })?;
        packs.push(pack);
    }
    Ok(packs)
}

/// Changes the game's packs from `old` to `new`: their files, z3d.toml's list, and for Z3D
/// games the crates, src/packs.rs and `.cargo/config.toml`.
/// `keep`: packs z3d couldn't get, whose lines in z3d.toml stay as they are.
fn apply(project: &Project, kind: Kind, old: &[Pack], new: &[Pack], keep: &BTreeMap<String, Listed>, force: bool) -> Result<Vec<Change>> {
    let dir = &project.dir;
    for pack in new {
        if !pack.engines().contains(&kind) {
            let has: Vec<&str> = pack.engines().into_iter().map(engine_name).collect();
            return Err(format!("The {} pack has no part for {} games (it has one for {}).", pack.name(), engine_name(kind), has.join(" and ")));
        }
        pack.fits_this_z3d()?;
        for (needed, requirement) in &pack.manifest.requires {
            let requirement = semver::VersionReq::parse(requirement).map_err(|e| e.to_string())?;
            match new.iter().find(|p| p.name() == needed) {
                Some(other) if requirement.matches(&version_of(other.version())) => {}
                Some(other) => return Err(format!("The {} pack needs {needed} {requirement}, and the game would have {needed} {}.", pack.name(), other.version())),
                None => return Err(format!("The {} pack needs the {needed} pack.", pack.name())),
            }
        }
    }
    // Code first: if src/lib.rs can't take the packs, nothing else changes.
    let mut changes = Vec::new();
    if kind == Kind::Z3d {
        changes.extend(sync_code(dir, new)?);
    }
    changes.extend(sync_files(dir, kind, new, old, force)?);
    let settings = dir.join("z3d.toml");
    let text = fs::read_to_string(&settings).map_err(|e| format!("Couldn't read {}: {e}", settings.display()))?;
    let mut list: BTreeMap<String, Listed> = keep.clone();
    list.extend(new.iter().map(|p| (p.name().to_string(), Listed { version: p.version().to_string(), hosted: p.hosted.clone() })));
    let updated = with_listed(&text, &list)?;
    if updated != text {
        fs::write(&settings, updated).map_err(|e| format!("Couldn't write {}: {e}", settings.display()))?;
        changes.push(Change { path: "z3d.toml ([packs])".into(), action: "written" });
    }
    if kind == Kind::Z3d {
        // The crates' folders on this computer; builds do this too.
        if let Ok(engine) = crate::engine::Engine::find_for_game(dir) {
            if project.link(&engine)?.changed {
                changes.push(Change { path: ".cargo/config.toml (where the packs' crates are)".into(), action: "written" });
            }
        }
    }
    Ok(changes)
}

fn here() -> Result<(Project, Kind)> {
    let cwd = env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd).map_err(|_| "Packs are added to a game: run this in a game's folder (or create one with `z3d new`).".to_string())?;
    let kind = Kind::of(&project.dir);
    judge_for(&project.dir, kind)?;
    Ok((project, kind))
}

/// The packs the game has now, at the versions it lists (downloaded if they aren't on this
/// computer, to tell their files from changes). One that can't be had stops the command,
/// unless `tolerate` (removing works offline): those come back apart, with their entries.
fn current(dir: &Path, tolerate: bool, json: bool) -> Result<(Vec<Pack>, BTreeMap<String, Listed>)> {
    let mut packs = Vec::new();
    let mut missing = BTreeMap::new();
    for (name, entry) in listed(dir)? {
        match ensure(&name, &entry.version, entry.hosted.as_ref(), json) {
            Ok(pack) => packs.push(pack),
            Err(_) if tolerate => {
                missing.insert(name, entry);
            }
            Err(problem) => {
                return Err(format!("z3d needs every pack this game has to change its packs, and couldn't get {name} {}: {problem}", entry.version));
            }
        }
    }
    Ok((packs, missing))
}

/// Adds `wanted` (and the packs they need) to `wanted`'s list of packs.
fn with_needs(mut chosen: Vec<Pack>, json: bool) -> Result<Vec<Pack>> {
    let mut i = 0;
    while i < chosen.len() {
        let needs = chosen[i].manifest.requires.clone();
        for (name, requirement) in needs {
            if chosen.iter().any(|p| p.name() == name) {
                continue;
            }
            let requirement = semver::VersionReq::parse(&requirement).map_err(|e| e.to_string())?;
            chosen.push(get(&name, Some(&requirement), json)?);
        }
        i += 1;
    }
    Ok(chosen)
}

/// `z3d pack add <name>...` (also `z3d new --pack`).
pub fn add(requests: &[String], sha256: Option<String>, force: bool, json: bool) -> Result<u8> {
    let (project, kind) = here()?;
    add_to(&project, kind, requests, sha256, force, json)
}

/// A pack for a request, from wherever it says.
fn obtain(request: &str, sha256: Option<&str>, json: bool) -> Result<Pack> {
    match parse_request(request)? {
        Request::Named(name, requirement) => get(&name, requirement.as_ref(), json),
        Request::Url(url) => download_url(&url, sha256, json),
        Request::File(file) => {
            if let Some(expected) = sha256 {
                let actual = crate::bundle::sha256_of(&file)?;
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(format!("{} doesn't match its checksum (expected {expected}, got {actual}).", file.display()));
                }
            }
            let _lock = download::lock(&store()?, json)?;
            install_archive(&file, false)
        }
        Request::Folder(dir) => install_folder(&dir),
    }
}

/// What a person should know before a game takes a pack that isn't official.
fn outside_pack_warning(pack: &Pack, kind: Kind) -> String {
    let from = match &pack.hosted {
        Some(hosted) => hosted.url.split("://").nth(1).and_then(|rest| rest.split('/').next()).unwrap_or(&hosted.url).to_string(),
        None => "this computer".to_string(),
    };
    let by = &pack.manifest.author;
    let code = match kind {
        Kind::Z3d if pack.crate_dir().is_some() => "Its Rust code is built into the game and runs on this computer while the game builds",
        Kind::Z3d => "It has no code, only files",
        Kind::Threejs => "Its TypeScript is built into the game",
    };
    format!(
        "The {} pack isn't an official z3d pack: it's by {by}, from {from}. {code}, and its skill guides coding agents. Take packs only from makers you trust.",
        pack.name()
    )
}

pub fn add_to(project: &Project, kind: Kind, requests: &[String], sha256: Option<String>, force: bool, json: bool) -> Result<u8> {
    judge_for(&project.dir, kind)?;
    if sha256.is_some() && requests.len() != 1 {
        return Err("--sha256 goes with one pack's URL or archive at a time.".into());
    }
    let (old, _) = current(&project.dir, false, json)?;
    let mut new = old.clone();
    let mut added = Vec::new();
    for request in requests {
        let pack = obtain(request, sha256.as_deref(), json)?;
        let name = pack.name().to_string();
        if !matches!(parse_request(request)?, Request::Named(..)) {
            notice(json, "outside_pack", &outside_pack_warning(&pack, kind));
        }
        if pack.hosted.is_none() && matches!(parse_request(request)?, Request::File(_) | Request::Folder(_)) {
            notice(
                json,
                "pack_from_this_computer",
                &format!("The {name} pack came from this computer, so z3d.toml can't say where other computers get it. To share the game, host the pack's archive (`z3d pack build`) and add it by its URL."),
            );
        }
        new.retain(|p| p.name() != name);
        added.push(format!("{} {}", pack.name(), pack.version()));
        new.push(pack);
    }
    let new = with_needs(new, json)?;
    for pack in &new {
        if !old.iter().any(|p| p.name() == pack.name()) && !added.iter().any(|a| a.starts_with(&format!("{} ", pack.name()))) {
            added.push(format!("{} {} (needed by the others)", pack.name(), pack.version()));
        }
    }
    let changes = apply(project, kind, &old, &new, &BTreeMap::new(), force)?;
    report("added", &added, &changes, &new, kind, json);
    note_untested(&new, json);
    Ok(0)
}

/// `z3d pack remove <name>`.
pub fn remove(name: &str, force: bool, json: bool) -> Result<u8> {
    let (project, kind) = here()?;
    let listed = listed(&project.dir)?;
    if !listed.contains_key(name) {
        return Err(format!("This game doesn't have the {name} pack (z3d.toml's [packs] lists {}).", list_names(&listed)));
    }
    let (old, mut missing) = current(&project.dir, true, json)?;
    let target_missing = missing.remove(name).is_some();
    if let Some(needing) = old.iter().find(|p| p.name() != name && p.manifest.requires.contains_key(name)) {
        return Err(format!("The {} pack needs {name}: remove {} first.", needing.name(), needing.name()));
    }
    if !force {
        if let Some(pack) = old.iter().find(|p| p.name() == name) {
            let found = uses(&project.dir, pack);
            if !found.is_empty() {
                return Err(format!(
                    "The game still uses the {name} pack, so it wouldn't build without it:\n  {}\nTake those out first (or pass --force to remove the pack anyway).",
                    found.join("\n  ")
                ));
            }
        }
    }
    let new: Vec<Pack> = old.iter().filter(|p| p.name() != name).cloned().collect();
    let mut changes = apply(&project, kind, &old, &new, &missing, force)?;
    for (other, entry) in &missing {
        changes.push(Change { path: format!("z3d.toml's {other} {} (z3d couldn't get it, so its line stays)", entry.version), action: "left" });
    }
    if target_missing {
        // Not to be had: its files can't be told from changes; the list still drops it.
        changes.push(Change { path: format!("the {name} pack's files (z3d couldn't get the pack to compare them, so they're still in the game)"), action: "left" });
    }
    report("removed", &[name.to_string()], &changes, &new, kind, json);
    Ok(0)
}

/// `z3d pack update [name]`: to the newest version the game's engine can take.
pub fn update(name: Option<&str>, force: bool, json: bool) -> Result<u8> {
    let (project, kind) = here()?;
    let listed = listed(&project.dir)?;
    if let Some(name) = name.filter(|n| !listed.contains_key(*n)) {
        return Err(format!("This game doesn't have the {name} pack (z3d.toml's [packs] lists {}).", list_names(&listed)));
    }
    let (old, _) = current(&project.dir, false, json)?;
    let mut new = Vec::new();
    let mut updated = Vec::new();
    for (pack_name, entry) in &listed {
        let version = &entry.version;
        let pack = if !name.is_none_or(|n| n == pack_name) {
            ensure(pack_name, version, entry.hosted.as_ref(), json)?
        } else {
            newest(pack_name, entry, &mut updated, json)?
        };
        new.push(pack);
    }
    let new = with_needs(new, json)?;
    let changes = apply(&project, kind, &old, &new, &BTreeMap::new(), force)?;
    report("updated", &updated, &changes, &new, kind, json);
    note_untested(&new, json);
    Ok(0)
}

/// The newest version of a pack the game has at `entry` that its engine can take: from the
/// catalog, or from the pack's own address. What it moved from is in `updated`.
fn newest(pack_name: &str, entry: &Listed, updated: &mut Vec<String>, json: bool) -> Result<Pack> {
    let version = &entry.version;
    let pack = if let Some(hosted) = &entry.hosted {
        // A pack from its own address: whatever that address holds now (a newer version
        // when its maker replaced the archive), if the game's engine is new enough for it.
        match published_sha256(&hosted.url) {
            Ok(sha256) if sha256 != hosted.sha256 => {
                let newest = download_url(&hosted.url, Some(&sha256), json)?;
                if newest.name() != pack_name {
                    return Err(format!("{} now holds the {} pack instead of {pack_name}.", hosted.url, newest.name()));
                }
                newest.fits_this_z3d()?;
                if version_of(newest.version()) < version_of(version) {
                    return Err(format!("{} now holds the {pack_name} pack {}, older than this game's {version}; kept {version}.", hosted.url, newest.version()));
                }
                if newest.version() != version {
                    updated.push(format!("{pack_name} {version} → {}", newest.version()));
                }
                newest
            }
            Ok(_) => ensure(pack_name, version, Some(hosted), json)?,
            Err(problem) => {
                notice(json, "pack_address", &format!("Couldn't check {} for a newer {pack_name} ({problem}); kept {version}.", hosted.url));
                ensure(pack_name, version, Some(hosted), json)?
            }
        }
    } else {
        let newest = get(pack_name, None, json)?;
        if version_of(newest.version()) < version_of(version) {
            // The newest the engine can take is older than the game's: keep the game's (the
            // build says what to do about it).
            ensure(pack_name, version, None, json)?
        } else {
            if newest.version() != version {
                updated.push(format!("{pack_name} {version} → {}", newest.version()));
            }
            newest
        }
    };
    Ok(pack)
}

/// Sets the game's packs to `packs` (as z3d.toml lists them), for the engine it's on now.
pub fn set_all(project: &Project, packs: &BTreeMap<String, Listed>, json: bool) -> Result<()> {
    judge_for(&project.dir, Kind::Z3d)?;
    let (old, _) = current(&project.dir, false, json)?;
    let new = packs.iter().map(|(name, entry)| ensure(name, &entry.version, entry.hosted.as_ref(), json)).collect::<Result<Vec<Pack>>>()?;
    apply(project, Kind::Z3d, &old, &new, &BTreeMap::new(), false)?;
    Ok(())
}

/// After the game moved to another engine: takes the newest version of each of its packs that
/// isn't tested with it (a pack's fix for a new engine needs that engine, so the two move
/// together). Packs without a newer version stay. Returns what changed.
pub fn follow_engine(project: &Project, json: bool) -> Result<Vec<String>> {
    judge_for(&project.dir, Kind::Z3d)?;
    let (old, _) = current(&project.dir, false, json)?;
    let listed = listed(&project.dir)?;
    let mut updated = Vec::new();
    let mut new = Vec::new();
    for pack in &old {
        let newer = if pack.tested() { None } else { newest(pack.name(), &listed[pack.name()], &mut updated, json).ok() };
        new.push(newer.unwrap_or_else(|| pack.clone()));
    }
    if !updated.is_empty() {
        let new = with_needs(new, json)?;
        apply(project, Kind::Z3d, &old, &new, &BTreeMap::new(), false)?;
    }
    Ok(updated)
}

/// Where the game uses `pack` outside the pack's own files: its files' paths
/// (`packs/<name>/...`), its module (three.js), and its crate's public types (Z3D), as
/// `file:line`.
fn uses(dir: &Path, pack: &Pack) -> Vec<String> {
    let name = pack.name();
    let mut needles = vec![format!("packs/{name}/"), format!("packs/{name}\"")];
    if let Some(krate) = pack.crate_dir() {
        for file in walk(&krate.join("src")) {
            let text = fs::read_to_string(krate.join("src").join(&file)).unwrap_or_default();
            for line in text.lines() {
                let rest = line.trim_start().strip_prefix("pub struct ").or_else(|| line.trim_start().strip_prefix("pub enum "));
                if let Some(rest) = rest {
                    let ty: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                    if !ty.is_empty() && ty != "Pack" {
                        needles.push(ty);
                    }
                }
            }
        }
    }
    let own = [format!("assets/packs/{name}/"), format!("src/packs/{name}/"), format!("public/packs/{name}/"), PACKS_RS.to_string()];
    let texts = ["bsn", "rs", "toml", "ts", "tsx", "js", "html", "css", "json", "ron"];
    let mut found = Vec::new();
    for folder in ["assets", "src", "playtests"] {
        for file in walk(&dir.join(folder)) {
            let relative = format!("{folder}/{file}");
            if own.iter().any(|o| relative.starts_with(o.as_str()) || relative == *o) || !texts.iter().any(|e| relative.ends_with(&format!(".{e}"))) {
                continue;
            }
            let Ok(text) = fs::read_to_string(dir.join(&relative)) else { continue };
            for (n, line) in text.lines().enumerate() {
                let hit = needles.iter().any(|needle| {
                    if needle.contains('/') {
                        return line.contains(needle.as_str());
                    }
                    line.match_indices(needle.as_str()).any(|(at, _)| {
                        let before = line[..at].chars().next_back();
                        let after = line[at + needle.len()..].chars().next();
                        !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
                    })
                });
                if hit {
                    found.push(format!("{relative}:{}: {}", n + 1, line.trim()));
                }
            }
        }
    }
    found
}

fn list_names<V>(listed: &BTreeMap<String, V>) -> String {
    if listed.is_empty() { "none".into() } else { listed.keys().cloned().collect::<Vec<_>>().join(", ") }
}

fn report(what: &str, names: &[String], changes: &[Change], packs: &[Pack], kind: Kind, json: bool) {
    let kept = changes.iter().filter(|c| c.action == "kept").count();
    if json {
        let packs: Vec<_> = packs.iter().map(|p| json!({ "name": p.name(), "version": p.version(), "skills": p.skills(kind) })).collect();
        emit(json!({ "event": format!("packs_{what}"), "packs_changed": names, "changes": changes, "kept": kept, "packs": packs }));
        return;
    }
    let wrote = changes.iter().any(|c| c.action == "written" || c.action == "removed");
    if names.is_empty() && wrote {
        eprintln!("No newer versions; brought the game's pack files in step:");
    } else if names.is_empty() {
        eprintln!("The game's packs are up to date.");
    } else {
        eprintln!("{} {}.", capitalised(what), names.join(", "));
    }
    for change in changes {
        match change.action {
            "written" => eprintln!("  wrote    {}", change.path),
            "removed" => eprintln!("  removed  {}", change.path),
            "kept" => eprintln!("  kept     {} (changed here; --force replaces it)", change.path),
            "left" => eprintln!("  left     {}", change.path),
            _ => {}
        }
    }
    let skills: Vec<String> = packs.iter().flat_map(|p| p.skills(kind)).collect();
    if what == "added" && !skills.is_empty() {
        eprintln!("Agents: read the pack's skill ({}) before using it.", skills.join(", "));
    }
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------
// Listing and installing.

/// `z3d packs`: what's available, what's on this computer, and what this game has, with
/// which z3d each version needs.
pub fn list(json: bool) -> Result<u8> {
    let source = source();
    let available = available(&source);
    let game = env::current_dir().ok().and_then(|cwd| Project::find(&cwd).ok());
    let in_game = game.as_ref().and_then(|p| listed(&p.dir).ok()).unwrap_or_default();
    let kind = game.as_ref().map(|p| Kind::of(&p.dir));
    if let (Some(game), Some(kind)) = (&game, kind) {
        judge_for(&game.dir, kind)?;
    }
    let listings: &[Listing] = available.as_deref().unwrap_or(&[]);
    let mut names: BTreeSet<String> = listings.iter().map(|l| l.name.clone()).collect();
    if let Ok(entries) = store().and_then(|s| fs::read_dir(s).map_err(|e| e.to_string())) {
        names.extend(entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.') && !stored_versions(n).is_empty()));
    }
    names.extend(in_game.keys().cloned());
    let official: BTreeSet<&str> = listings.iter().map(|l| l.name.as_str()).collect();
    let rows: Vec<serde_json::Value> = names
        .iter()
        .map(|name| {
            let mut r = row(name, &versions_in(name, listings), in_game.get(name));
            r["official"] = json!(official.contains(name.as_str()));
            r
        })
        .collect();
    if json {
        emit(json!({ "event": "packs", "z3d": engine_in_use().to_string(), "source": describe_source(&source), "source_error": available.as_ref().err(), "packs": rows, "game": game.as_ref().map(|g| &g.name), "game_packs": in_game }));
        return Ok(0);
    }
    if let Err(problem) = &available {
        eprintln!("Couldn't read {}: {problem}", describe_source(&source));
    }
    let print_row = |r: &serde_json::Value| {
        let engines: Vec<&str> = r["engines"].as_array().map(|a| a.iter().filter_map(|e| e.as_str()).map(|e| if e == "threejs" { "three.js" } else { "Z3D" }).collect()).unwrap_or_default();
        println!("  {:<14} {:<8} {:<16} {:>7}  {}", r["name"].as_str().unwrap_or(""), r["version"].as_str().unwrap_or("?"), engines.join(", "), r["size"].as_str().unwrap_or(""), r["description"].as_str().unwrap_or(""));
        let notes: Vec<&str> = r["notes"].as_array().map(|a| a.iter().filter_map(|n| n.as_str()).collect()).unwrap_or_default();
        if !notes.is_empty() {
            println!("  {:<14} {}", "", notes.join("; "));
        }
    };
    let (ours, others): (Vec<&serde_json::Value>, Vec<&serde_json::Value>) = rows.iter().partition(|r| r["official"] == json!(true));
    if ours.is_empty() {
        println!("No official packs yet in {}.", describe_source(&source));
    } else {
        println!("Official packs ({}; this is z3d {}):", describe_source(&source), engine_in_use());
        ours.into_iter().for_each(print_row);
    }
    if !others.is_empty() {
        println!("Other packs, in this game or on this computer (not official: from their makers):");
        others.into_iter().for_each(print_row);
    }
    if let Some(kind) = kind {
        println!("`z3d pack add <name>` adds one to this {} game; `z3d pack info <name>` shows what's in it and its versions.", engine_name(kind));
    } else {
        println!("In a game's folder, `z3d pack add <name>` adds one to it; `z3d pack info <name>` shows what's in it and its versions.");
    }
    Ok(0)
}

/// One pack's line in `z3d packs`: the version this z3d would take, and notes on the others.
fn row(name: &str, versions: &[Listing], in_game: Option<&Listed>) -> serde_json::Value {
    let usable = versions.iter().find(|l| fits_z3d(&l.name, &l.version, &l.z3d).is_ok());
    let shown = usable.or(versions.first());
    let mut notes = Vec::new();
    if let Some(entry) = in_game {
        let fits = versions.iter().find(|l| l.version == entry.version).map(|l| fits_z3d(name, &l.version, &l.z3d));
        match fits {
            Some(Err(problem)) => notes.push(format!("this game has {}, which doesn't fit: {problem}", entry.version)),
            _ => notes.push(format!("this game has {}{}", entry.version, if entry.hosted.is_some() { " (from its own address)" } else { "" })),
        }
    }
    match (usable, versions.first()) {
        (_, None) => notes.push("not available from here".into()),
        (None, Some(newest)) => notes.push(fits_z3d(name, &newest.version, &newest.z3d).err().unwrap_or_default()),
        (Some(usable), Some(newest)) if newest.version != usable.version && needs_newer_z3d(&newest.z3d) => {
            notes.push(format!("{} needs z3d {}: {}", newest.version, newest.z3d, how_to_upgrade()))
        }
        _ => {}
    }
    if let Some(usable) = usable.filter(|l| !tested_with(&l.z3d, &engine_in_use())) {
        notes.push(format!("made for z3d {}, not tested with {}", usable.z3d, engine_in_use()));
    }
    let stored = stored_versions(name);
    if !stored.is_empty() {
        notes.push(format!("on this computer: {}", stored.join(", ")));
    }
    json!({
        "name": name,
        "version": shown.map(|l| &l.version),
        "usable": usable.map(|l| &l.version),
        "versions": versions.iter().map(|l| json!({ "version": l.version, "z3d": l.z3d, "fits": fits_z3d(name, &l.version, &l.z3d).is_ok(), "tested": tested_with(&l.z3d, &engine_in_use()) })).collect::<Vec<_>>(),
        "description": shown.map(|l| &l.description),
        "engines": shown.map(|l| &l.engines),
        "size": shown.map(|l| human_size(l.size)),
        "requires": shown.map(|l| &l.requires),
        "in_game": in_game.map(|e| &e.version),
        "on_computer": stored,
        "notes": notes,
    })
}

/// `z3d pack info <name, URL, archive or folder>`: what's in a pack for each engine, and (for
/// one by name) its versions and the z3d each needs.
pub fn info(request: &str, json: bool) -> Result<u8> {
    if let Some(game) = env::current_dir().ok().and_then(|cwd| Project::find(&cwd).ok()) {
        judge_for(&game.dir, Kind::of(&game.dir))?;
    }
    let versions = match parse_request(request)? {
        Request::Named(name, _) => versions_of(&name, &source()).0,
        _ => Vec::new(),
    };
    let named = matches!(parse_request(request)?, Request::Named(..));
    let pack = obtain(request, None, json)?;
    let name = pack.name().to_string();
    let official = named && available(&source()).is_ok_and(|list| list.iter().any(|l| l.name == name && l.version == pack.version()));
    let game = env::current_dir().ok().and_then(|cwd| Project::find(&cwd).ok());
    let entry = game.as_ref().and_then(|g| listed(&g.dir).ok()).and_then(|l| l.get(&name).cloned());
    let in_game = entry.as_ref().map(|e| e.version.clone());
    let mut pack = pack;
    if pack.hosted.is_none() {
        // Found on this computer by name: where the game got it, if it says.
        pack.hosted = entry.and_then(|e| e.hosted).filter(|_| in_game.as_deref() == Some(pack.version()));
    }
    let parts: Vec<serde_json::Value> = pack
        .engines()
        .into_iter()
        .map(|kind| {
            let files: Vec<String> = pack.files(kind).into_iter().map(|(to, _)| to).filter(|f| !f.starts_with(".claude/")).collect();
            json!({ "engine": engine_key(kind), "crate": (kind == Kind::Z3d).then(|| pack.crate_dir().map(|_| pack.crate_name())).flatten(), "skills": pack.skills(kind), "files": files })
        })
        .collect();
    let version_rows: Vec<serde_json::Value> = versions
        .iter()
        .map(|l| json!({ "version": l.version, "z3d": l.z3d, "fits": fits_z3d(&name, &l.version, &l.z3d).err(), "tested": tested_with(&l.z3d, &engine_in_use()) }))
        .collect();
    if json {
        emit(json!({ "event": "pack", "name": name, "version": pack.version(), "description": pack.manifest.description, "official": official, "author": pack.manifest.author, "z3d": pack.manifest.z3d, "requires": pack.manifest.requires, "size_bytes": pack.size(), "folder": pack.dir, "hosted": pack.hosted, "in_game": in_game, "parts": parts, "versions": version_rows }));
        return Ok(0);
    }
    println!("{} {}: {}", name, pack.version(), pack.manifest.description);
    if official {
        println!("  Official: one of z3d's own packs.");
    } else {
        let from = pack.hosted.as_ref().map_or("this computer".to_string(), |h| h.url.clone());
        println!("  Not official: from {from}.");
    }
    println!("  By {}.", pack.manifest.author);
    println!("  Made for z3d {} (and works upwards); {} on disk, at {}", pack.manifest.z3d, human_size(pack.size()), pack.dir.display());
    if !pack.manifest.requires.is_empty() {
        let needs: Vec<String> = pack.manifest.requires.iter().map(|(n, r)| format!("{n} {r}")).collect();
        println!("  Needs the packs: {}", needs.join(", "));
    }
    if let Some(version) = &in_game {
        println!("  This game has {version}.");
    }
    if versions.len() > 1 || versions.iter().any(|l| !tested_with(&l.z3d, &engine_in_use())) {
        println!("\nVersions (for engine {}):", engine_in_use());
        for l in &versions {
            let status = match fits_z3d(&name, &l.version, &l.z3d) {
                Ok(()) if tested_with(&l.z3d, &engine_in_use()) => "tested with this one".to_string(),
                Ok(()) => "for an older one; not tested with this one, but can be tried".to_string(),
                Err(_) => format!("needs a newer one: {}", how_to_upgrade()),
            };
            println!("  {:<10} z3d {:<14} {status}", l.version, l.z3d);
        }
    }
    for (kind, part) in pack.engines().into_iter().zip(&parts) {
        println!("\nFor {} games:", engine_name(kind));
        if let Some(crate_name) = part["crate"].as_str() {
            println!("  code: the crate {crate_name} (its plugin is added for the game in src/packs.rs)");
        }
        let skills: Vec<String> = pack.skills(kind);
        if !skills.is_empty() {
            println!("  skills: {}", skills.join(", "));
        }
        for file in part["files"].as_array().into_iter().flatten() {
            println!("  {}", file.as_str().unwrap_or(""));
        }
    }
    Ok(0)
}

/// `z3d pack install <name, URL, archive or folder>`: puts a pack on this computer without
/// adding it to a game (for working offline later, or a pack someone sent).
pub fn install(what: &str, sha256: Option<String>, json: bool) -> Result<u8> {
    let pack = obtain(what, sha256.as_deref(), json)?;
    if json {
        emit(json!({ "event": "pack_installed", "name": pack.name(), "version": pack.version(), "folder": pack.dir }));
    } else {
        eprintln!("The {} pack {} is on this computer ({}).", pack.name(), pack.version(), pack.dir.display());
    }
    Ok(0)
}

/// `z3d pack build <folder>`: packs a pack folder into an archive anyone can install.
pub fn build(folder: &Path, output: Option<PathBuf>, json: bool) -> Result<u8> {
    let output = output.unwrap_or_else(|| folder.join("target"));
    let (path, listing) = pack_archive(folder, &output, true)?;
    if json {
        emit(json!({ "event": "pack_built", "path": path, "listing": listing }));
    } else {
        eprintln!("Packed {} {} ({})", listing.name, listing.version, human_size(listing.size));
        eprintln!("  {}", path.display());
        eprintln!("  sha256 {}", listing.sha256);
        eprintln!("Put the archive and its .sha256 file side by side at any address; games then take it with");
        eprintln!("`z3d pack add <the archive's URL>`. On this computer: `z3d pack add {}`.", path.display());
    }
    Ok(0)
}

/// Which engines `z3d pack new` makes a part for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parts {
    Z3d,
    Threejs,
    Both,
}

/// `z3d pack new <folder>`: a working pack to start from, named after its folder, with a part
/// for Z3D games, three.js games, or both. Its maker gives two things, the pack's description
/// and their name or alias (asked for in a terminal when the flags leave them out); z3d fills
/// in the rest.
pub fn new_pack(folder: &Path, parts: Parts, description: Option<String>, author: Option<String>, json: bool) -> Result<u8> {
    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("Give the pack a folder name, such as `fire-trails`.")?;
    check_name(&name)?;
    if folder.exists() {
        return Err(format!("{} already exists. Pick a new folder name.", folder.display()));
    }
    let ask = |given: Option<String>, flag: &str, question: &str| -> Result<String> {
        if let Some(text) = given.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            return Ok(text);
        }
        if json || !std::io::stdin().is_terminal() {
            return Err(format!("A pack needs {question}: pass it with {flag}."));
        }
        loop {
            eprint!("{}: ", capitalised(question));
            let mut answer = String::new();
            std::io::stdin().read_line(&mut answer).map_err(|e| e.to_string())?;
            let answer = answer.trim().to_string();
            if !answer.is_empty() {
                return Ok(answer);
            }
        }
    };
    let description = ask(description, "--description", "a description (one sentence: what it adds to a game)")?;
    let author = ask(author, "--author", "your name or an alias (everyone who adds the pack sees it)")?;
    let quoted = |text: &str| toml_edit::Value::from(text).to_string().trim().to_string();
    let this = engine_in_use();
    let krate = crate_name(&name);
    let skill = format!("z3d-pack-{name}");
    let title = crate::export::title_case(&name);
    // A skill's description is on one line of its frontmatter.
    let skill_description = description.replace(['\n', '\r'], " ");
    let mut files: Vec<(String, String)> = vec![
        (
            MANIFEST.into(),
            format!(
                "# A z3d pack: games take it with `z3d pack add <its URL>` (or this folder, to try it).\n\
                 # `z3d pack check` checks it; `z3d pack build` makes the archive to host.\n\
                 name = \"{name}\"\n\
                 description = {description}\n\
                 author = {author}\n\
                 # Raise it whenever the contents change (games pin versions).\n\
                 version = \"0.1.0\"\n\
                 # The z3d versions you tested it with. It works from the oldest upwards; people on a later one\n\
                 # see a note until you add it: \">={major}.{minor}, <{major}.{next}\" is {major}.{minor} up to (not including) {major}.{next}.\n\
                 z3d = \"{major}.{minor}\"\n",
                description = quoted(&description),
                author = quoted(&author),
                major = this.major,
                minor = this.minor,
                next = this.minor + 2
            ),
        ),
        (
            "README.md".into(),
            format!(
                "# {title}\n\n\
                 {description}\n\n\
                 By {author}. A pack for z3d games. In a game's folder:\n\n\
                 ```bash\nz3d pack add <the archive's URL>\n```\n\n\
                 ## Making it\n\n\
                 - `z3d pack check` checks the pack and compiles each part in a test game.\n\
                 - Try it in a game of your own: `z3d pack add ../{name}` (again with `--force` after changes).\n\
                 - `z3d pack build` writes `target/z3d-pack-{name}-<version>.tar.gz` and its `.sha256`: host both\n\
                 \x20 side by side at any address (a GitHub release works) and share the archive's URL.\n\
                 - Raise `version` in pack.toml (and z3d/crate/Cargo.toml) whenever the contents change.\n"
            ),
        ),
    ];
    if matches!(parts, Parts::Z3d | Parts::Both) {
        files.push((
            "z3d/crate/Cargo.toml".into(),
            format!(
                "[package]\nname = \"{krate}\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n\
                 [dependencies]\n\
                 # A version, not a path: each game points it at the engine on that computer. \">=\", so\n\
                 # games on later engines can take the pack.\n\
                 z3d_engine = \">={this}\"\n\n\
                 [lints.rust]\n\
                 unexpected_cfgs = {{ level = \"warn\", check-cfg = [\"cfg(z3d_reflect_trim)\", \"cfg(z3d_keep, values(any()))\"] }}\n"
            ),
        ));
        files.push((
            "z3d/crate/src/lib.rs".into(),
            format!(
                "//! The {name} pack's code for Z3D games. A game that takes the pack adds [`Pack`] (z3d\n\
                 //! writes its src/packs.rs), so scene files and code can use what's here.\n\n\
                 use z3d_engine::prelude::*;\n\n\
                 /// The pack's plugin. Every pack's crate has one named `Pack`.\n\
                 pub struct Pack;\n\n\
                 impl Plugin for Pack {{\n    fn build(&self, app: &mut App) {{\n        app.add_systems(Update, bob);\n    }}\n}}\n\n\
                 /// An example to replace: moves an entity up and down. In a scene file: `Bob {{ height: 0.2 }}`.\n\
                 #[derive(Component, Reflect, Debug, Clone, PartialEq)]\n\
                 #[reflect(Component, Default)]\n\
                 pub struct Bob {{\n    /// How far it moves, up and down.\n    pub height: f32,\n    /// Seconds into the movement.\n    pub phase: f32,\n}}\n\n\
                 impl Default for Bob {{\n    fn default() -> Self {{\n        Self {{ height: 0.2, phase: 0.0 }}\n    }}\n}}\n\n\
                 fn bob(time: Res<Time>, mut bobbing: Query<(&mut Transform, &mut Bob)>) {{\n\
                 \x20   for (mut transform, mut bob) in &mut bobbing {{\n\
                 \x20       let before = bob.height * bob.phase.sin();\n\
                 \x20       bob.phase += time.delta_secs() * 2.0;\n\
                 \x20       transform.translation.y += bob.height * bob.phase.sin() - before;\n\
                 \x20   }}\n}}\n"
            ),
        ));
        files.push((
            format!("z3d/assets/{name}.md"),
            format!("Files here are copied into each game as assets/packs/{name}/ (effects, textures, sounds, looks).\nReplace this file with the pack's own.\n"),
        ));
        files.push((
            format!("z3d/skills/{skill}/SKILL.md"),
            format!(
                "---\nname: {skill}\ndescription: The {name} pack in a z3d game. {skill_description}\n---\n\n\
                 # The {name} pack\n\n\
                 This game has the {name} pack (z3d.toml's `[packs]`). `z3d pack info {name}` lists what's in it.\n\n\
                 ## Bob\n\n\
                 ```bsn\n#Coin\nMesh3d(Sphere {{ radius: 0.2 }})\nTransform::from_xyz(0.0, 1.0, 0.0)\nBob {{ height: 0.2 }}\n```\n\n\
                 - `height`: how far it moves up and down.\n\
                 - `z3d query Bob` lists what bobs.\n"
            ),
        ));
    }
    if matches!(parts, Parts::Threejs | Parts::Both) {
        files.push((
            "threejs/src/index.ts".into(),
            format!(
                "// The {name} pack for three.js games: z3d copies this folder into a game as src/packs/{name}/.\n\
                 import * as THREE from \"three/webgpu\";\n\
                 import {{ component, type Game }} from \"../../z3d\";\n\n\
                 /** An example to replace: moves `object` up and down on the game's clock. */\n\
                 export function bob(game: Game, object: THREE.Object3D, height = 0.2) {{\n\
                 \x20 const state = component(object, \"Bob\", {{ height, phase: 0 }});\n\
                 \x20 const base = object.position.y;\n\
                 \x20 game.each((time) => {{\n\
                 \x20   state.phase += time.delta * 2;\n\
                 \x20   object.position.y = base + state.height * Math.sin(state.phase);\n\
                 \x20 }});\n\
                 \x20 return state;\n}}\n"
            ),
        ));
        files.push((format!("threejs/public/{name}.md"), format!("Files here are copied into each game as public/packs/{name}/ (textures, models, sounds).\nReplace this file with the pack's own.\n")));
        files.push((
            format!("threejs/skills/{skill}/SKILL.md"),
            format!(
                "---\nname: {skill}\ndescription: The {name} pack in a three.js game made with z3d. {skill_description}\n---\n\n\
                 # The {name} pack (three.js)\n\n\
                 Its code is in `src/packs/{name}/`; `z3d pack info {name}` lists what's in it.\n\n\
                 ```ts\nimport * as THREE from \"three/webgpu\";\nimport type {{ Game }} from \"../z3d\";\nimport {{ bob }} from \"../packs/{name}\";\n\n\
                 export function coin(game: Game) {{\n  const mesh = new THREE.Mesh(new THREE.SphereGeometry(0.2), new THREE.MeshStandardMaterial({{ color: 0xffcc33 }}));\n  game.scene.add(mesh);\n  bob(game, mesh, 0.2);\n}}\n```\n"
            ),
        ));
    }
    for (relative, contents) in &files {
        write(&folder.join(relative), contents.as_bytes())?;
    }
    Pack::load(folder)?;
    if json {
        emit(json!({ "event": "pack_created", "name": name, "folder": folder, "files": files.iter().map(|(f, _)| f).collect::<Vec<_>>() }));
    } else {
        println!("Created the {name} pack at {}:", folder.display());
        for (relative, _) in &files {
            println!("  {relative}");
        }
        println!("Replace the examples with the pack's own, then `z3d pack check {}`.", folder.display());
    }
    Ok(0)
}

/// `z3d pack check <folder>`: what a pack's maker runs before putting it out. Checks pack.toml,
/// the layout and the skills, then compiles each part in a test game (with this z3d): the
/// crate in a Z3D game, the TypeScript and the skills' samples in a three.js game.
pub fn check(folder: &Path, json: bool) -> Result<u8> {
    let folder = folder.canonicalize().map_err(|e| format!("Couldn't open {}: {e}", folder.display()))?;
    let pack = Pack::load(&folder)?;
    let mut passed: Vec<String> = vec![format!("pack.toml and the folder are a valid pack ({} {})", pack.name(), pack.version())];
    let mut warnings: Vec<String> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    for kind in pack.engines() {
        let skills = pack.skills(kind);
        if skills.is_empty() {
            warnings.push(format!("the {} part has no skill: agents won't know the pack is there or how to use it", engine_name(kind)));
        }
        for skill in skills {
            let text = fs::read_to_string(pack.part(kind).join("skills").join(&skill).join("SKILL.md")).unwrap_or_default();
            let description = crate::skills::split_frontmatter(&text)
                .and_then(|(front, _)| front.lines().find_map(|l| l.strip_prefix("description:").map(|d| d.trim().to_string())))
                .unwrap_or_default();
            if description.is_empty() {
                problems.push(format!("the {} part's {skill}/SKILL.md has no description: agents choose skills by it", engine_name(kind)));
            } else if description.len() > 1024 {
                problems.push(format!("the {} part's {skill}/SKILL.md's description is {} characters; agents read at most 1024", engine_name(kind), description.len()));
            }
        }
    }
    let big: Vec<String> = walk(&pack.dir).into_iter().filter(|f| fs::metadata(pack.dir.join(f)).is_ok_and(|m| m.len() > 20 * 1_048_576)).collect();
    if !big.is_empty() {
        warnings.push(format!("files over 20 MB (every game that takes the pack carries them): {}", big.join(", ")));
    }
    if let Some(problem) = pack.crate_problem() {
        problems.push(problem);
    }
    if !pack.tested() && pack.fits_this_z3d().is_ok() {
        warnings.push(format!("pack.toml's z3d = \"{}\" doesn't name this z3d ({}): games on it see a note. If the pack works with it, {}", pack.manifest.z3d, engine_in_use(), say_tested(&pack)));
    }
    match pack.fits_this_z3d() {
        Err(problem) => warnings.push(format!("not compiled: {problem}")),
        Ok(()) => {
            let (compiled, found) = compile(&pack, json);
            passed.extend(compiled);
            problems.extend(found);
        }
    }
    if json {
        emit(json!({ "event": "pack_checked", "name": pack.name(), "version": pack.version(), "passed": passed, "warnings": warnings, "problems": problems }));
    } else {
        for line in &passed {
            println!("ok       {line}");
        }
        for line in &warnings {
            println!("warning  {line}");
        }
        for line in &problems {
            println!("problem  {line}");
        }
        if problems.is_empty() {
            println!("The {} pack is ready to build (`z3d pack build {}`).", pack.name(), folder.display());
        }
    }
    Ok(if problems.is_empty() { 0 } else { 1 })
}

/// Compiles each of a pack's parts in a test game. Returns what compiled, and the problems.
fn compile(pack: &Pack, json: bool) -> (Vec<String>, Vec<String>) {
    set_checking(&pack.dir);
    let (mut passed, mut problems) = (Vec::new(), Vec::new());
    for kind in pack.engines() {
        if !json {
            eprintln!("Compiling its {} part in a test game...", engine_name(kind));
        }
        let compiled = match kind {
            Kind::Z3d => compile_z3d(pack, json),
            Kind::Threejs => compile_threejs(pack, json),
        };
        match compiled {
            Ok(Ok(what)) => passed.push(what),
            Ok(Err(found)) => problems.extend(found),
            Err(problem) => problems.push(format!("couldn't compile the {} part: {problem}", engine_name(kind))),
        }
    }
    (passed, problems)
}

// ---------------------------------------------------------------------------------------
// The official packs and a new z3d.

/// How an official pack stands with the z3d about to be released.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Standing {
    pub name: String,
    pub version: String,
    /// The z3d versions its pack.toml says it works with.
    pub z3d: String,
    pub state: State,
    /// What stopped it from compiling.
    pub problems: Vec<String>,
    /// What to do about it (empty when there's nothing to do).
    pub todo: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Works, and a version tested with this z3d is out.
    Ready,
    /// Works, but no version for this z3d is out.
    NotPublished,
    /// Works, but its pack.toml doesn't name this z3d: people on it see a note.
    Untested,
    /// Made for a newer z3d than this one, so not compiled.
    ForNewer,
    /// Doesn't compile with this z3d.
    Broken,
}

/// Checks every official pack against this z3d, before it's released: whether it compiles,
/// whether it says it's tested with it, and whether a version for it is out. Returns the
/// packs, and what couldn't be looked up. (Everyone else's packs are their makers' to check.)
pub fn for_release(json: bool) -> Result<(Vec<Standing>, Option<String>)> {
    let dir = sources_dir().ok_or_else(|| format!("the packs repository ({REPOSITORY}) isn't checked out beside the engine as {CHECKOUT}/"))?;
    let (catalog, unknown) = match published_catalog() {
        Ok(list) => (Some(list), None),
        Err(problem) => (None, Some(problem)),
    };
    let mut standings = Vec::new();
    for pack in folder_packs(&dir)? {
        if !json {
            eprintln!("Checking the {} pack with z3d {}...", pack.name(), engine_in_use());
        }
        let problems = if pack.fits_this_z3d().is_err() {
            Vec::new()
        } else if let Some(problem) = pack.crate_problem() {
            vec![problem]
        } else {
            compile(&pack, json).1
        };
        standings.push(standing(&pack, problems, catalog.as_deref()));
    }
    Ok((standings, unknown))
}

/// What a maker writes once a pack works with this z3d too.
fn say_tested(pack: &Pack) -> String {
    let this = engine_in_use();
    let from = semver::VersionReq::parse(&pack.manifest.z3d).map(|r| crate::engine::lower_bound(&r)).unwrap_or_else(|_| this.clone());
    let from = if from.patch == 0 { format!("{}.{}", from.major, from.minor) } else { from.to_string() };
    let below = if this.major == 0 { format!("0.{}", this.minor + 1) } else { (this.major + 1).to_string() };
    format!("set z3d = \">={from}, <{below}\" there")
}

fn standing(pack: &Pack, problems: Vec<String>, catalog: Option<&[Listing]>) -> Standing {
    let this = engine_in_use();
    let out: Vec<&Listing> = catalog.unwrap_or_default().iter().filter(|l| l.name == pack.name()).collect();
    let usable_out = out.iter().any(|l| fits_z3d(&l.name, &l.version, &l.z3d).is_ok());
    let tested_out = out.iter().any(|l| tested_with(&l.z3d, &this));
    // A version that's out never changes: new contents need a new one.
    let raise = if out.iter().any(|l| l.version == pack.version()) { format!(", raise its version ({} is out)", pack.version()) } else { String::new() };
    let publish = format!("`z3d pack publish {}`", pack.name());
    let (state, todo) = if pack.fits_this_z3d().is_err() {
        (State::ForNewer, String::new())
    } else if !problems.is_empty() {
        (State::Broken, format!("fix it for z3d {this}{raise}, then {publish}"))
    } else if catalog.is_some() && !(if pack.tested() { tested_out } else { usable_out }) {
        (State::NotPublished, if raise.is_empty() { publish } else { format!("{}, then {publish}", raise.trim_start_matches(", ")) })
    } else if !pack.tested() {
        (State::Untested, format!("try it in a game, {} in its pack.toml{raise}, then {publish}", say_tested(pack).trim_end_matches(" there")))
    } else {
        (State::Ready, String::new())
    };
    Standing { name: pack.name().into(), version: pack.version().into(), z3d: pack.manifest.z3d.clone(), state, problems, todo }
}

/// Points a Cargo.toml's z3d_engine dependency at `version`, keeping its features.
pub fn set_engine_version(doc: &mut DocumentMut, version: &str) {
    let Some(engine) = doc.get_mut("dependencies").and_then(|d| d.get_mut("z3d_engine")) else { return };
    match engine.as_table_like_mut() {
        Some(table) => {
            table.insert("version", toml_edit::value(version));
        }
        None => *engine = toml_edit::value(version),
    }
}

/// The test games `z3d pack check` compiles packs in (kept, so later checks are quick).
fn check_game(kind: Kind) -> Result<PathBuf> {
    Ok(store()?.join(".check").join(match kind {
        Kind::Z3d => "z3d-game",
        Kind::Threejs => "threejs-game",
    }))
}

/// Gives the test game exactly `pack` (and the packs it needs).
fn put_in_check_game(dir: &Path, kind: Kind, pack: &Pack, json: bool) -> Result<Project> {
    let project = Project::find(dir)?;
    // A clean start: no files of packs checked before (whatever state they were left in).
    for folder in ["src/packs", "public/packs", "assets/packs"] {
        let _ = fs::remove_dir_all(dir.join(folder));
    }
    for folder in SKILL_FOLDERS {
        for entry in fs::read_dir(dir.join(folder)).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("z3d-pack-") {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    let new = with_needs(vec![pack.clone()], json)?;
    apply(&project, kind, &[], &new, &BTreeMap::new(), true)?;
    Ok(project)
}

fn compile_z3d(pack: &Pack, json: bool) -> Result<std::result::Result<String, Vec<String>>> {
    let dir = check_game(Kind::Z3d)?;
    if !dir.join("Cargo.toml").is_file() {
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.parent().unwrap()).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        crate::new::create(&dir, None, z3d_presets::Look::parse("realistic").expect("a built-in look"), false)?;
    }
    // A test game made by an earlier z3d asks for that one's engine.
    let cargo = dir.join("Cargo.toml");
    let text = fs::read_to_string(&cargo).map_err(|e| format!("Couldn't read {}: {e}", cargo.display()))?;
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("Cargo.toml isn't valid TOML: {e}"))?;
    set_engine_version(&mut doc, &engine_in_use().to_string());
    if doc.to_string() != text {
        fs::write(&cargo, doc.to_string()).map_err(|e| format!("Couldn't write {}: {e}", cargo.display()))?;
    }
    let project = put_in_check_game(&dir, Kind::Z3d, pack, json)?;
    let engine = crate::engine::Engine::locate()?;
    ensure_game(&project, json)?;
    project.link(&engine)?;
    let profile = crate::run::BuildProfile {
        release: false,
        target: None,
        extra_args: Vec::new(),
        env: Vec::new(),
        shared_library: false,
        final_args: Vec::new(),
        trim_reflection: false,
    };
    let outcome = crate::run::build(&project, &engine, &profile, json)?;
    if outcome.success {
        let what = if pack.crate_dir().is_some() { format!("its crate {} builds in a Z3D game with z3d {}", pack.crate_name(), engine_in_use()) } else { "its Z3D part goes into a Z3D game".to_string() };
        Ok(Ok(what))
    } else {
        crate::run::report_build(&outcome, json);
        Ok(Err(vec![format!("its Z3D part doesn't build in a Z3D game with z3d {} (the compiler's messages are above)", engine_in_use())]))
    }
}

fn compile_threejs(pack: &Pack, json: bool) -> Result<std::result::Result<String, Vec<String>>> {
    if crate::threejs::node_version().is_none() {
        return Err("Node.js isn't installed (three.js games need it); install it, then check again".into());
    }
    let dir = check_game(Kind::Threejs)?;
    if !dir.join("package.json").is_file() {
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.parent().unwrap()).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        crate::threejs::new_game(&dir, json)?;
    }
    // z3d's runtime in the check game follows this z3d (it was made by an earlier one).
    for (path, text) in crate::threejs::RUNTIME {
        let file = dir.join(path);
        if fs::read_to_string(&file).ok().as_deref() != Some(*text) {
            let _ = fs::create_dir_all(file.parent().unwrap());
            fs::write(&file, text).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
        }
    }
    let project = put_in_check_game(&dir, Kind::Threejs, pack, json)?;
    crate::threejs::ensure_packages(&project, json)?;
    // The skills' TypeScript samples, as modules of the game (like z3d's own skills' samples).
    // In src/game/ itself, so their `../z3d` and `../packs/...` imports resolve.
    let samples_dir = dir.join("src/game");
    let clear = || {
        for entry in fs::read_dir(&samples_dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("pack-sample__") {
                let _ = fs::remove_file(entry.path());
            }
        }
    };
    clear();
    let mut samples = Vec::new();
    for skill in pack.skills(Kind::Threejs) {
        let skill_dir = pack.part(Kind::Threejs).join("skills").join(&skill);
        for file in walk(&skill_dir).into_iter().filter(|f| f.ends_with(".md")) {
            let text = fs::read_to_string(skill_dir.join(&file)).unwrap_or_default();
            for (n, code) in typescript_blocks(&text).into_iter().enumerate() {
                let name = format!("pack-sample__{}__{}__{}.ts", skill, file.replace(['/', '.'], "_"), n + 1);
                write(&samples_dir.join(&name), code.as_bytes())?;
                samples.push((name, format!("{skill}/{file}, TypeScript sample {}", n + 1)));
            }
        }
    }
    let result = crate::threejs::typecheck(&project);
    clear();
    let own = format!("src/packs/{}/", pack.name());
    match result {
        Ok(()) => Ok(Ok(format!("its TypeScript compiles in a three.js game{}", if samples.is_empty() { String::new() } else { format!(", with its skills' {} sample(s)", samples.len()) }))),
        Err(found) => Ok(Err(found
            .iter()
            .map(|p| {
                let file = p["file"].as_str().unwrap_or("");
                let place = if let Some(rest) = file.strip_prefix(&own) {
                    pack.dir.join("threejs/src").join(rest).display().to_string()
                } else if let Some((_, what)) = samples.iter().find(|(name, _)| file.ends_with(name.as_str())) {
                    what.clone()
                } else {
                    file.to_string()
                };
                format!("{place}:{}:{}: {}", p["line"], p["column"], p["message"].as_str().unwrap_or(""))
            })
            .collect())),
    }
}

/// The ```ts blocks of a Markdown file (blocks tagged `ts rapier` and the like are left out).
fn typescript_blocks(text: &str) -> Vec<String> {
    enum At {
        Text,
        Ts(String),
        Other,
    }
    let mut blocks = Vec::new();
    let mut at = At::Text;
    for line in text.lines() {
        let fence = line.trim_start().starts_with("```");
        at = match at {
            At::Text if fence => {
                let tag = line.trim_start().trim_start_matches('`').trim();
                if tag == "ts" || tag == "typescript" { At::Ts(String::new()) } else { At::Other }
            }
            At::Text => At::Text,
            At::Ts(code) if fence => {
                blocks.push(code);
                At::Text
            }
            At::Ts(mut code) => {
                code.push_str(line);
                code.push('\n');
                At::Ts(code)
            }
            At::Other if fence => At::Text,
            At::Other => At::Other,
        };
    }
    blocks
}

/// After `z3d setup`: downloads the packs `Z3D_PACKS` names, or, in a terminal, offers the
/// catalog's packs. Never fails setup: a pack that can't be had is said and skipped.
pub fn offer_at_setup(json: bool) {
    let named: Vec<String> = env::var(SETUP_VAR).unwrap_or_default().split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    let chosen = if !named.is_empty() {
        named
    } else if json || !std::io::stdin().is_terminal() {
        return;
    } else {
        let Ok(list) = available(&source()) else { return };
        let mut seen = BTreeSet::new();
        let offer: Vec<&Listing> = list.iter().filter(|l| seen.insert(l.name.clone()) && fits_z3d(&l.name, &l.version, &l.z3d).is_ok()).collect();
        if offer.is_empty() {
            return;
        }
        eprintln!("\nOptional packs (add-ons for your games; a game takes one with `z3d pack add <name>`):");
        for listing in &offer {
            eprintln!("  {:<14} {:>7}  {}", listing.name, human_size(listing.size), listing.description);
        }
        eprint!("Download any now, for working offline? Type their names (or press Enter for none): ");
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err() {
            return;
        }
        answer.split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
    };
    for name in chosen {
        if let Err(problem) = install(&name, None, json) {
            if json {
                emit(json!({ "event": "notice", "kind": "pack", "message": problem }));
            } else {
                eprintln!("Skipped the {name} pack: {problem}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("z3d-packs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The official packs: the packs repository's checkout beside the engine's. None there:
    /// the tests that read them have nothing to check (they say so).
    fn repo_packs() -> Option<PathBuf> {
        let dir = sources_dir();
        if dir.is_none() {
            eprintln!("skipped: no checkout of {REPOSITORY} beside the engine's");
        }
        dir
    }

    /// Packs only the tests use: `pulse`, small, with every part (not one of z3d's packs).
    fn fixture_packs() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/packs")
    }

    #[test]
    fn the_engines_packs_load() {
        let Some(dir) = repo_packs() else { return };
        let packs = folder_packs(&dir).unwrap();
        assert!(packs.iter().any(|p| p.name() == "elements"));
        for pack in &packs {
            pack.fits_this_z3d().unwrap();
            assert!(!pack.files(pack.engines()[0]).is_empty(), "{}", pack.name());
        }
    }

    #[test]
    fn the_elements_spell_files_are_the_same_for_both_engines() {
        // One file per spell, read by both engines: the pack carries it in each part.
        let Some(dir) = repo_packs() else { return };
        let pack = dir.join("elements");
        let native = walk(&pack.join("z3d/assets/spells"));
        assert!(native.iter().any(|f| f == "lightning.spell.toml"));
        assert_eq!(native, walk(&pack.join("threejs/public/spells")), "the same spell files in z3d/assets/spells and threejs/public/spells");
        for file in &native {
            assert_eq!(fs::read(pack.join("z3d/assets/spells").join(file)).unwrap(), fs::read(pack.join("threejs/public/spells").join(file)).unwrap(), "{file} differs between the two parts");
        }
        // Both parts list the same spells, and every listed spell has its file.
        let listed = |path: &str, start: &str| -> Vec<String> {
            let text = fs::read_to_string(pack.join(path)).unwrap();
            let from = text.find(start).unwrap_or_else(|| panic!("{path} has no {start}"));
            let from = from + text[from..].find('=').unwrap();
            let list = &text[from..from + text[from..].find(']').unwrap()];
            list.split('"').skip(1).step_by(2).map(str::to_string).collect()
        };
        let mut rust = listed("z3d/crate/src/spells/mod.rs", "pub const SPELLS");
        let mut web = listed("threejs/src/spells/index.ts", "export const SPELLS");
        rust.sort();
        web.sort();
        assert_eq!(rust, web, "the same spells in spells/mod.rs and spells/index.ts");
        for id in rust {
            assert!(native.contains(&format!("{id}.spell.toml")), "{id} is listed but has no {id}.spell.toml");
        }
    }

    #[test]
    fn files_land_in_the_game_and_edits_are_kept() {
        let pulse = Pack::load(&fixture_packs().join("pulse")).unwrap();
        let files = pulse.files(Kind::Z3d);
        assert!(files.iter().any(|(to, _)| to == "assets/packs/pulse/ring.png"));
        assert!(files.iter().any(|(to, _)| to == ".agents/skills/z3d-pack-pulse/SKILL.md"));
        assert!(files.iter().any(|(to, _)| to == ".claude/skills/z3d-pack-pulse/SKILL.md"));
        let web = pulse.files(Kind::Threejs);
        assert!(web.iter().any(|(to, _)| to == "src/packs/pulse/index.ts"));
        assert!(web.iter().any(|(to, _)| to == "public/packs/pulse/ring.png"));

        let game = scratch("game");
        let changes = sync_files(&game, Kind::Z3d, std::slice::from_ref(&pulse), &[], false).unwrap();
        assert!(changes.iter().all(|c| c.action == "written"));
        // Unchanged the second time; a changed file is kept; removing takes the rest away.
        let again = sync_files(&game, Kind::Z3d, std::slice::from_ref(&pulse), std::slice::from_ref(&pulse), false).unwrap();
        assert!(again.iter().all(|c| c.action == "unchanged"));
        let fx = game.join("assets/packs/pulse/fx/ring-burst.fx.toml");
        fs::write(&fx, "# mine\n").unwrap();
        let removed = sync_files(&game, Kind::Z3d, &[], std::slice::from_ref(&pulse), false).unwrap();
        assert!(removed.iter().any(|c| c.action == "kept" && c.path.ends_with("ring-burst.fx.toml")));
        assert!(fx.is_file() && !game.join("assets/packs/pulse/ring.png").exists());
        assert!(!game.join(".agents/skills/z3d-pack-pulse").exists());
        let forced = sync_files(&game, Kind::Z3d, &[], std::slice::from_ref(&pulse), true).unwrap();
        assert!(forced.iter().any(|c| c.action == "removed"));
        assert!(!game.join("assets/packs").exists() || fs::read_dir(game.join("assets/packs")).unwrap().next().is_none());
        let _ = fs::remove_dir_all(&game);
    }

    #[test]
    fn the_list_and_crates_follow_the_packs() {
        let pulse = Pack::load(&fixture_packs().join("pulse")).unwrap();
        let settings = "name = \"x\"\n\n[window]\nwidth = 640 # wide\n";
        let entry = |version: &str| Listed { version: version.into(), hosted: None };
        let with = with_listed(settings, &BTreeMap::from([("pulse".to_string(), entry("0.1.0"))])).unwrap();
        assert!(with.contains("[packs]") && with.contains("pulse = \"0.1.0\"") && with.contains("# wide"));
        let toml: toml::Table = with.parse().unwrap();
        assert_eq!(toml["packs"]["pulse"].as_str(), Some("0.1.0"));
        assert_eq!(with_listed(&with, &BTreeMap::new()).unwrap().trim(), settings.trim());

        // A pack from its own address keeps it, with its checksum, and reads back the same.
        let hosted = Listed { version: "1.2.0".into(), hosted: Some(Hosted { url: "https://example.com/sparks.tar.gz".into(), sha256: "ab".repeat(32) }) };
        let both = with_listed(&with, &BTreeMap::from([("pulse".to_string(), entry("0.1.0")), ("sparks".to_string(), hosted.clone())])).unwrap();
        assert!(both.contains("sparks = { version = \"1.2.0\", url = \"https://example.com/sparks.tar.gz\""), "{both}");
        let game = scratch("listed");
        fs::write(game.join("z3d.toml"), &both).unwrap();
        let read = listed(&game).unwrap();
        assert_eq!(read["sparks"], hosted);
        assert_eq!(read["pulse"], entry("0.1.0"));
        fs::write(game.join("z3d.toml"), "[packs]\nsparks = { version = \"1.0.0\", url = \"https://x\" }\n").unwrap();
        assert!(listed(&game).unwrap_err().contains("both url and sha256"));
        let _ = fs::remove_dir_all(&game);

        let cargo = "[package]\nname = \"x\"\n\n[dependencies]\nz3d_engine = \"0.1.0\"\nz3d_pack_old = \"1.0.0\"\n";
        let updated = with_crates(cargo, std::slice::from_ref(&pulse)).unwrap().unwrap();
        assert!(updated.contains("z3d_pack_pulse = \"0.1.0\"") && !updated.contains("z3d_pack_old"));
        assert!(with_crates(&updated, std::slice::from_ref(&pulse)).unwrap().is_none());
        assert!(packs_rs(std::slice::from_ref(&pulse)).contains("app.add_plugins(z3d_pack_pulse::Pack);"));
        assert!(packs_rs(&[]).contains("fn build(&self, _app: &mut App) {}"));
    }

    #[test]
    fn old_games_get_the_hook() {
        let game = scratch("hook");
        fs::create_dir_all(game.join("src")).unwrap();
        let lib = include_str!("../../../templates/game/src/lib.rs").replace("mod packs;\n\n", "").replace("        // The game's packs (z3d.toml's [packs]; z3d writes src/packs.rs).\n        .add_plugins(packs::Packs)\n", "");
        assert!(!lib.contains("packs"));
        fs::write(game.join("src/lib.rs"), &lib).unwrap();
        assert!(hook_lib(&game).unwrap());
        let hooked = fs::read_to_string(game.join("src/lib.rs")).unwrap();
        assert_eq!(hooked, include_str!("../../../templates/game/src/lib.rs"));
        assert!(!hook_lib(&game).unwrap());
        let _ = fs::remove_dir_all(&game);
    }

    #[test]
    fn archives_unpack_to_the_same_pack() {
        let out = scratch("out");
        let (archive, listing) = pack_archive(&fixture_packs().join("pulse"), &out, true).unwrap();
        assert_eq!(listing.file, "z3d-pack-pulse-0.1.0.tar.gz");
        assert!(out.join("z3d-pack-pulse-0.1.0.tar.gz.sha256").is_file());
        // Packing again gives the same archive (fixed times and owners).
        let (_, again) = pack_archive(&fixture_packs().join("pulse"), &scratch("out2"), false).unwrap();
        assert_eq!(listing.sha256, again.sha256);
        let incoming = out.join("incoming");
        download::unpack(&archive, &incoming).unwrap();
        let unpacked = Pack::load(&incoming.join("pulse-0.1.0")).unwrap();
        assert_eq!(unpacked.version(), "0.1.0");
        assert_eq!(unpacked.files(Kind::Z3d).len(), Pack::load(&fixture_packs().join("pulse")).unwrap().files(Kind::Z3d).len());
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn a_publish_lists_its_packs() {
        // Into target/, where a person can serve it as packs releases to try (Z3D_PACKS_URL).
        let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/z3d-pack-publish-test");
        let _ = fs::remove_dir_all(&out);
        let (upload, made) = pack_into(&fixture_packs(), &[], "packs-2026-12-20", &out, Vec::new()).unwrap();
        assert!(made.contains(&"pulse 0.1.0 (new)".to_string()), "{made:?}");
        assert!(upload.iter().any(|p| p.ends_with(CATALOG)), "{upload:?}");
        let catalog: Catalog = toml::from_str(&fs::read_to_string(out.join(CATALOG)).unwrap()).unwrap();
        let pulse = catalog.packs.iter().find(|l| l.name == "pulse").unwrap();
        assert_eq!(pulse.release, "packs-2026-12-20");
        assert_eq!(crate::bundle::sha256_of(&out.join(&pulse.file)).unwrap(), pulse.sha256);
        // Published again: the same contents, nothing new to upload but the catalog.
        let (upload, made) = pack_into(&fixture_packs(), &[], "packs-2026-12-21", &out.join("again"), catalog.packs.clone()).unwrap();
        assert_eq!(made, ["pulse 0.1.0 (already published)"]);
        assert_eq!(upload.len(), 1);
        assert!(today().len() == 10 && today().starts_with("20"), "{}", today());
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn versions_say_what_to_do() {
        let this = engine_in_use();
        let next_minor = format!(">={}.{}", this.major, this.minor + 1);
        assert!(fits_z3d("x", "1.0.0", &format!("{}.{}", this.major, this.minor)).is_ok());
        assert!(tested_with(&format!("{}.{}", this.major, this.minor), &this));
        assert!(needs_newer_z3d(&next_minor));
        assert!(fits_z3d("x", "1.0.0", &next_minor).unwrap_err().contains("z3d upgrade"));
        // Made for an older z3d: not tested with this one, and never refused for it.
        for older in ["0.0.1", "<0.0.2", "=0.0.3", "0.0"] {
            assert!(fits_z3d("x", "1.0.0", older).is_ok(), "{older}");
            assert!(!tested_with(older, &this), "{older}");
        }
        // A range with an upper end: newer than this one is still an upgrade.
        assert!(needs_newer_z3d(&format!(">={}.{}, <{}.{}", this.major, this.minor + 1, this.major, this.minor + 4)));
    }

    #[test]
    fn crates_take_later_engines() {
        let takes = |line: &str| {
            let manifest: toml::Table = format!("[dependencies]\n{line}").parse().unwrap();
            engine_line_problem(&manifest).is_none()
        };
        assert!(takes("z3d_engine = \">=0.1.0\""));
        assert!(takes("z3d_engine = { version = \">=0.1.0\", features = [\"vfx\"] }"));
        assert!(takes("rand = \"0.9\""), "a crate without the engine");
        assert!(!takes("z3d_engine = \"0.1.0\""));
        assert!(!takes("z3d_engine = \">=0.1, <0.3\""));
        assert!(!takes("z3d_engine = { path = \"../engine\" }"));
        assert!(!takes("z3d_engine = \">=0.1.0\"\nbevy = { version = \"0.20.1\", default-features = false }"));
        assert!(takes("z3d_engine = \">=0.1.0\"\nbevy = { version = \">=0.20.1\", default-features = false }"));
    }

    #[test]
    fn a_release_says_which_packs_need_work() {
        let this = engine_in_use();
        let mut pack = Pack::load(&fixture_packs().join("pulse")).unwrap();
        let out = |version: &str, z3d: &str| Listing { version: version.into(), z3d: z3d.into(), ..pack.listing() };
        let tested = out(pack.version(), &format!("={this}"));
        let older = out(pack.version(), "0.0.1");
        let newer = out("9.0.0", ">=99");
        let broken = || vec!["its Z3D part doesn't build".to_string()];

        assert_eq!(standing(&pack, Vec::new(), Some(std::slice::from_ref(&tested))).state, State::Ready);
        assert_eq!(standing(&pack, Vec::new(), Some(&[])).state, State::NotPublished);
        assert_eq!(standing(&pack, Vec::new(), Some(std::slice::from_ref(&older))).state, State::NotPublished, "what's out isn't tested with this one");
        assert_eq!(standing(&pack, broken(), Some(&[tested])).state, State::Broken);
        // The catalog couldn't be read: nothing is claimed about what's out.
        assert_eq!(standing(&pack, Vec::new(), None).state, State::Ready);

        pack.manifest.z3d = "0.0.1".into();
        let behind = standing(&pack, Vec::new(), Some(std::slice::from_ref(&older)));
        assert_eq!(behind.state, State::Untested);
        assert!(behind.todo.contains("raise its version") && behind.todo.contains("z3d pack publish pulse"), "{}", behind.todo);
        assert_eq!(standing(&pack, Vec::new(), Some(&[newer])).state, State::NotPublished, "nobody on this z3d can take what's out");

        pack.manifest.z3d = ">=99".into();
        assert_eq!(standing(&pack, Vec::new(), Some(&[older])).state, State::ForNewer);
    }

    #[test]
    fn published_versions_never_change() {
        let listing = |version: &str, sha: &str| Listing {
            name: "sparks".into(),
            version: version.into(),
            description: "d".into(),
            z3d: "0.1".into(),
            engines: vec!["z3d".into()],
            author: "Zetta 3D".into(),
            requires: BTreeMap::new(),
            release: "0.1.0".into(),
            file: format!("z3d-pack-sparks-{version}.tar.gz"),
            sha256: sha.into(),
            size: 1,
        };
        let mut catalog = vec![listing("1.0.0", "aa")];
        assert_eq!(merge_listing(&mut catalog, listing("1.0.0", "aa")).unwrap(), Merged::Same);
        assert!(merge_listing(&mut catalog, listing("1.0.0", "bb")).unwrap_err().contains("raise the version"));
        assert_eq!(merge_listing(&mut catalog, listing("1.1.0", "bb")).unwrap(), Merged::New);
        // Every version stays listed, newest first, so games pinned to the old one still get it.
        assert_eq!(catalog.iter().map(|l| l.version.as_str()).collect::<Vec<_>>(), ["1.1.0", "1.0.0"]);
    }

    #[test]
    fn requests_name_where_a_pack_comes_from() {
        assert!(matches!(parse_request("https://example.com/p.tar.gz").unwrap(), Request::Url(_)));
        assert!(matches!(parse_request("pulse@0.1").unwrap(), Request::Named(_, Some(_))));
        assert!(matches!(parse_request(fixture_packs().join("pulse").to_str().unwrap()).unwrap(), Request::Folder(_)));
        assert!(parse_request("Not A Pack").is_err());
        let a = fixture_packs().join("pulse");
        assert!(same_files(&a, &a));
        assert!(!same_files(&a, &a.join("z3d")));
    }

    #[test]
    fn new_packs_load_and_say_what_to_fill_in() {
        let dir = scratch("new").join("fire-trails");
        new_pack(&dir, Parts::Both, Some("Trails of fire behind \"fast\" things.".into()), Some("alice".into()), true).unwrap();
        let pack = Pack::load(&dir).unwrap();
        assert_eq!(pack.engines(), [Kind::Z3d, Kind::Threejs]);
        assert_eq!(pack.crate_name(), "z3d_pack_fire_trails");
        assert_eq!(pack.skills(Kind::Threejs), ["z3d-pack-fire-trails"]);
        pack.fits_this_z3d().unwrap();
        assert!(pack.files(Kind::Threejs).iter().any(|(to, _)| to == "src/packs/fire-trails/index.ts"));
        assert_eq!(typescript_blocks(&fs::read_to_string(dir.join("threejs/skills/z3d-pack-fire-trails/SKILL.md")).unwrap()).len(), 1);
        assert_eq!(pack.manifest.author, "alice");
        assert_eq!(pack.manifest.description, "Trails of fire behind \"fast\" things.");
        assert!(new_pack(&dir, Parts::Both, Some("x".into()), Some("a".into()), true).is_err(), "an existing folder is left alone");
        assert!(new_pack(&scratch("new-none").join("p"), Parts::Both, None, Some("a".into()), true).unwrap_err().contains("--description"));
        let warning = outside_pack_warning(&pack, Kind::Z3d);
        assert!(warning.contains("isn't an official z3d pack: it's by alice") && warning.contains("Rust code"), "{warning}");
        let only = scratch("new-web").join("ui-kit");
        new_pack(&only, Parts::Threejs, Some("Buttons and menus.".into()), Some("bob".into()), true).unwrap();
        assert_eq!(Pack::load(&only).unwrap().engines(), [Kind::Threejs]);
        let _ = fs::remove_dir_all(dir.parent().unwrap());
        let _ = fs::remove_dir_all(only.parent().unwrap());
    }

    #[test]
    fn typescript_blocks_skip_other_languages() {
        let text = "a\n```bsn\nBob {}\n```\n```ts\nconst a = 1;\n```\n```ts rapier\nx\n```\n```typescript\nconst b = 2;\n```\n";
        assert_eq!(typescript_blocks(text), ["const a = 1;\n", "const b = 2;\n"]);
    }

    #[test]
    fn uses_are_found() {
        let pulse = Pack::load(&fixture_packs().join("pulse")).unwrap();
        let game = scratch("uses");
        fs::create_dir_all(game.join("assets/scenes")).unwrap();
        fs::create_dir_all(game.join("src")).unwrap();
        fs::write(game.join("assets/scenes/main.bsn"), "#Cube\nPulse { speed: 1.0 }\n--\n#Rings\nParticles { file: \"packs/pulse/fx/ring-burst.fx.toml\" }\n").unwrap();
        fs::write(game.join("src/lib.rs"), "// PulseMeter isn't the pack's\nstruct PulseMeter;\n").unwrap();
        fs::write(game.join(PACKS_RS), packs_rs(std::slice::from_ref(&pulse))).unwrap();
        let found = uses(&game, &pulse);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].starts_with("assets/scenes/main.bsn:2:") && found[1].starts_with("assets/scenes/main.bsn:5:"));
        let _ = fs::remove_dir_all(&game);
    }

    #[test]
    fn bad_packs_are_refused() {
        let dir = scratch("bad");
        fs::create_dir_all(dir.join("z3d/skills/other-skill")).unwrap();
        fs::write(dir.join("z3d/skills/other-skill/SKILL.md"), "---\nname: other-skill\ndescription: x\n---\n").unwrap();
        fs::write(dir.join(MANIFEST), "name = \"bad\"\nversion = \"1.0.0\"\ndescription = \"A pack.\"\nz3d = \"0.1\"\n").unwrap();
        assert!(Pack::load(&dir).unwrap_err().contains("needs an author"));
        fs::write(dir.join(MANIFEST), "name = \"bad\"\nversion = \"1.0.0\"\ndescription = \"A pack.\"\nauthor = \"me\"\nz3d = \"0.1\"\n").unwrap();
        assert!(Pack::load(&dir).unwrap_err().contains("must be named z3d-pack-bad"));
        fs::write(dir.join(MANIFEST), "name = \"Bad\"\nversion = \"1.0.0\"\ndescription = \"A pack.\"\nauthor = \"me\"\nz3d = \"0.1\"\n").unwrap();
        assert!(Pack::load(&dir).unwrap_err().contains("isn't a pack name"));
        assert!(fits_z3d("x", "1.0.0", "99").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
