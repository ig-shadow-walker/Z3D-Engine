//! Finding the engine on this machine and wiring game projects to it.
//!
//! A game's `Cargo.toml` only says `z3d_engine = "<version>"`, so it stays the same on
//! every machine. The machine-specific part lives in the game's `.cargo/config.toml`,
//! which this module writes: a patch list that points `z3d_engine` and every Bevy crate
//! (including Bevy crates pulled in by third-party libraries) at the engine and its
//! Bevy fork on this machine, and `winit` (Bevy's window library) at the patched copy
//! in the fork.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, String>;

/// Overrides where the engine lives: a Z3D-Engine checkout or an engine bundle,
/// meaning a folder that holds `crates/z3d_engine`.
pub const ENGINE_DIR_VAR: &str = "Z3D_ENGINE_DIR";
/// Overrides where the Bevy fork lives.
pub const BEVY_DIR_VAR: &str = "Z3D_BEVY_DIR";
/// Overrides where the patched winit lives.
pub const WINIT_DIR_VAR: &str = "Z3D_WINIT_DIR";

/// Where the Bevy fork keeps its patched winit.
const WINIT_IN_FORK: &str = "patches/winit";

/// The winit version Bevy uses; the patched copy must be a release in the same series.
const WINIT_SERIES: &str = "0.30";

/// First line of every `.cargo/config.toml` that z3d writes. A config without it was
/// written by someone else, so z3d leaves it alone.
const CONFIG_HEADER: &str = "# Written by z3d. It connects this game to the Z3D engine on this machine.";

/// The engine and its Bevy fork, as found on this machine.
pub struct Engine {
    /// Folder holding `crates/z3d_engine`.
    pub root: PathBuf,
    /// The `z3d_engine` crate.
    pub engine_crate: PathBuf,
    /// Version of the `z3d_engine` crate.
    pub version: String,
    /// Root of the Bevy fork: Bevy's own `Cargo.toml` and its `crates/` folder.
    pub bevy_fork: PathBuf,
    /// Version of the Bevy fork.
    pub bevy_version: String,
    /// The Bevy version the engine asks for, such as `0.20.1`.
    pub bevy_required: Option<String>,
    /// Our patched copy of winit, Bevy's window library, with the fixes iPhone and iPad
    /// games need. It lives in the Bevy fork. `None` when it isn't there: desktop games
    /// still build.
    pub winit_fork: Option<WinitFork>,
}

/// The patched winit, as found on this machine.
pub struct WinitFork {
    pub path: PathBuf,
    pub version: String,
}

/// The result of linking a game to the engine.
pub struct Linked {
    /// How many crates the patch list covers.
    pub patched: usize,
    /// Whether `.cargo/config.toml` was written; false when it was already up to date.
    pub changed: bool,
}

/// One crate to patch: its package name and its folder.
pub struct PatchedCrate {
    pub name: String,
    pub path: PathBuf,
}

impl Engine {
    /// Finds the engine and its Bevy fork.
    ///
    /// The engine folder is `Z3D_ENGINE_DIR` if set, otherwise the Z3D-Engine checkout
    /// this `z3d` binary was built in (development), otherwise the installed engine bundle
    /// of z3d's own version, in `~/.z3d/engines/<version>` (see bundle.rs), which is
    /// downloaded from z3d's release the first time it's needed. The Bevy fork is
    /// `Z3D_BEVY_DIR` if set, otherwise `bevy/` inside the engine folder (an engine
    /// bundle), otherwise `ZettaBevy/` next to the engine folder (a development checkout).
    pub fn locate() -> Result<Self> {
        let downloadable = env::var_os(ENGINE_DIR_VAR).is_none()
            && checkout_of_this_binary().is_none()
            && crate::bundle::installed(crate::bundle::ENGINE_VERSION).is_none();
        if downloadable {
            crate::release::install_engine()?;
        }
        Self::find()
    }

    /// Like `locate`, but never downloads anything: for reports that only look.
    pub fn find() -> Result<Self> {
        let root = match env::var_os(ENGINE_DIR_VAR) {
            Some(dir) => {
                let dir = PathBuf::from(dir);
                if !dir.join("crates/z3d_engine/Cargo.toml").is_file() {
                    return Err(format!(
                        "{ENGINE_DIR_VAR} is set to {}, but that folder has no crates/z3d_engine. \
                         Point it at a Z3D-Engine checkout or an engine bundle.",
                        dir.display()
                    ));
                }
                dir
            }
            None => checkout_of_this_binary()
                .or_else(|| crate::bundle::installed(crate::bundle::ENGINE_VERSION))
                .ok_or_else(|| {
                    format!(
                        "The Z3D engine {version} isn't installed yet. z3d downloads it the first time \
                         a command needs it (`z3d setup` does it now), or set {ENGINE_DIR_VAR} to a \
                         Z3D-Engine checkout.",
                        version = crate::bundle::ENGINE_VERSION
                    )
                })?,
        };
        let root = canonical(&root)?;
        let engine_crate = root.join("crates/z3d_engine");
        let version = engine_version(&root)?;

        let bevy_fork = match env::var_os(BEVY_DIR_VAR) {
            Some(dir) => PathBuf::from(dir),
            None => [root.join("bevy"), root.join("../ZettaBevy")]
                .into_iter()
                .find(|dir| dir.join("Cargo.toml").is_file())
                .ok_or_else(|| {
                    format!(
                        "Couldn't find the Bevy fork next to the engine at {}. Expected bevy/ \
                         inside it or ZettaBevy/ beside it, or set {BEVY_DIR_VAR}.",
                        root.display()
                    )
                })?,
        };
        let bevy_fork = canonical(&bevy_fork)?;
        let bevy_manifest = read_manifest(&bevy_fork.join("Cargo.toml"))?;
        if package_field(&bevy_manifest, "name") != Some("bevy") {
            return Err(format!(
                "{} is not a Bevy checkout: its Cargo.toml isn't the `bevy` package.",
                bevy_fork.display()
            ));
        }
        let bevy_version = package_field(&bevy_manifest, "version")
            .unwrap_or("unknown")
            .to_string();

        let bevy_required = engine_bevy_requirement(&root)?;

        let winit_fork = locate_winit_fork(&bevy_fork)?;

        Ok(Engine { root, engine_crate, version, bevy_fork, bevy_version, bevy_required, winit_fork })
    }

    /// Why games can't be built for iPhone and iPad with this engine, if they can't.
    pub fn ios_problem(&self) -> Option<String> {
        match &self.winit_fork {
            None => Some(format!(
                "iPhone and iPad games need the patched winit (Bevy's window library): without it \
                 they close as soon as they start on iOS 27. Expected it in the Bevy fork at {}, \
                 which the fork's working branch has: `git -C {} checkout dev`",
                self.bevy_fork.join(WINIT_IN_FORK).display(),
                self.bevy_fork.display(),
            )),
            Some(fork) if !winit_fits(&fork.version) => Some(format!(
                "The patched winit at {} is winit {}, but Bevy uses winit {WINIT_SERIES}.",
                fork.path.display(),
                fork.version,
            )),
            Some(_) => None,
        }
    }

    /// Why the Bevy fork can't be used with this engine, if it can't: for example when
    /// the fork's folder has a branch checked out that's on a different Bevy version.
    /// Cargo would then quietly ignore the fork and download Bevy instead.
    pub fn fork_problem(&self) -> Option<String> {
        let required = self.bevy_required.as_deref()?;
        let fits = match (semver::VersionReq::parse(required), semver::Version::parse(&self.bevy_version)) {
            (Ok(req), Ok(version)) => req.matches(&version),
            _ => true,
        };
        if fits {
            return None;
        }
        let branch = self
            .fork_branch()
            .map(|b| format!(" (branch `{b}`)"))
            .unwrap_or_default();
        Some(format!(
            "The Bevy fork at {}{branch} is Bevy {}, but the engine needs Bevy {required}. \
             Check out the fork's working branch: `git -C {} checkout dev`",
            self.bevy_fork.display(),
            self.bevy_version,
            self.bevy_fork.display(),
        ))
    }

    /// The branch checked out in the fork's folder, if it's a Git checkout.
    pub fn fork_branch(&self) -> Option<String> {
        let head = fs::read_to_string(self.bevy_fork.join(".git/HEAD")).ok()?;
        head.trim().strip_prefix("ref: refs/heads/").map(str::to_string)
    }

    /// Every crate a game's patch list must cover: `z3d_engine`, `bevy`, and each crate
    /// in the fork's `crates/` folder, read from the fork itself so the list stays
    /// correct when Bevy adds or renames crates.
    pub fn patched_crates(&self) -> Result<Vec<PatchedCrate>> {
        let mut bevy_crates = Vec::new();
        let crates_dir = self.bevy_fork.join("crates");
        let entries = fs::read_dir(&crates_dir)
            .map_err(|e| format!("Couldn't read {}: {e}", crates_dir.display()))?;
        for entry in entries.flatten() {
            let manifest_path = entry.path().join("Cargo.toml");
            if !manifest_path.is_file() {
                continue;
            }
            let manifest = read_manifest(&manifest_path)?;
            if let Some(name) = package_field(&manifest, "name") {
                bevy_crates.push(PatchedCrate { name: name.to_string(), path: entry.path() });
            }
        }
        bevy_crates.sort_by(|a, b| a.name.cmp(&b.name));

        let mut all = vec![
            PatchedCrate { name: "z3d_engine".into(), path: self.engine_crate.clone() },
            PatchedCrate { name: "bevy".into(), path: self.bevy_fork.clone() },
        ];
        all.extend(bevy_crates);
        if let Some(fork) = self.winit_fork.as_ref().filter(|fork| winit_fits(&fork.version)) {
            all.push(PatchedCrate { name: "winit".into(), path: fork.path.clone() });
        }
        // The fork's other patched libraries (patches/<name>; its README says why each is
        // there), such as wgpu-hal. winit is handled above.
        let mut patches = Vec::new();
        if let Ok(entries) = fs::read_dir(self.bevy_fork.join("patches")) {
            for entry in entries.flatten() {
                let manifest_path = entry.path().join("Cargo.toml");
                if !manifest_path.is_file() {
                    continue;
                }
                let manifest = read_manifest(&manifest_path)?;
                if let Some(name) = package_field(&manifest, "name").filter(|name| *name != "winit") {
                    patches.push(PatchedCrate { name: name.to_string(), path: entry.path() });
                }
            }
        }
        patches.sort_by(|a, b| a.name.cmp(&b.name));
        all.extend(patches);
        Ok(all)
    }
}

/// A Z3D game: a Cargo package that depends on `z3d_engine`.
pub struct Project {
    pub dir: PathBuf,
    pub name: String,
}

impl Project {
    /// Finds the game in `start` or the nearest parent folder.
    pub fn find(start: &Path) -> Result<Self> {
        // The nearest game wins, whichever kind it is: a three.js game (its z3d.toml says so)
        // or a Z3D game (Cargo.toml with z3d_engine). A game is one kind, never both.
        for dir in start.ancestors() {
            if crate::threejs::is_game(dir) {
                return Ok(crate::threejs::project_at(dir));
            }
            let manifest_path = dir.join("Cargo.toml");
            if !manifest_path.is_file() {
                continue;
            }
            let manifest = read_manifest(&manifest_path)?;
            let uses_engine = manifest
                .get("dependencies")
                .and_then(|deps| deps.get("z3d_engine"))
                .is_some();
            if uses_engine {
                let name = package_field(&manifest, "name").unwrap_or("game").to_string();
                return Ok(Project { dir: dir.to_path_buf(), name });
            }
        }
        Err(format!(
            "No Z3D game found in {} or its parent folders. A Z3D game is a Cargo project \
             that depends on z3d_engine; create one with `z3d new <name>`.",
            start.display()
        ))
    }

    /// Writes `.cargo/config.toml` so the game builds against `engine`. Replaces a config
    /// z3d wrote earlier (only when its contents would change, so builds aren't disturbed),
    /// and refuses to touch one written by someone else.
    pub fn link(&self, engine: &Engine) -> Result<Linked> {
        let config_dir = self.dir.join(".cargo");
        let config_path = config_dir.join("config.toml");
        let (state, config, patched) = self.link_state(engine)?;
        match state {
            LinkState::UpToDate => return Ok(Linked { patched, changed: false }),
            LinkState::WrittenBySomeoneElse => {
                return Err(format!(
                    "{} already exists and wasn't written by z3d, so it was left unchanged. \
                     Move your settings elsewhere or delete the file, then run `z3d link` again.",
                    config_path.display()
                ));
            }
            LinkState::Missing | LinkState::Outdated => {}
        }
        fs::create_dir_all(&config_dir)
            .map_err(|e| format!("Couldn't create {}: {e}", config_dir.display()))?;
        fs::write(&config_path, config)
            .map_err(|e| format!("Couldn't write {}: {e}", config_path.display()))?;
        Ok(Linked { patched, changed: true })
    }

    /// Whether the game's `.cargo/config.toml` matches `engine`, without changing anything.
    /// Also returns the config z3d would write and how many crates it patches.
    pub fn link_state(&self, engine: &Engine) -> Result<(LinkState, String, usize)> {
        let packs = crate::packs::patched_crates(&self.dir);
        let config = engine.cargo_config(&packs)?;
        let patched = engine.patched_crates()?.len() + packs.len();
        let state = match fs::read_to_string(self.dir.join(".cargo/config.toml")) {
            Err(_) => LinkState::Missing,
            Ok(existing) if !existing.starts_with(CONFIG_HEADER) => LinkState::WrittenBySomeoneElse,
            Ok(existing) if existing == config => LinkState::UpToDate,
            Ok(_) => LinkState::Outdated,
        };
        Ok((state, config, patched))
    }
}

/// How a game's `.cargo/config.toml` relates to the engine on this machine.
#[derive(Debug, PartialEq, Eq)]
pub enum LinkState {
    UpToDate,
    /// Written by z3d for a different engine location or version.
    Outdated,
    Missing,
    WrittenBySomeoneElse,
}

impl Engine {
    /// The `.cargo/config.toml` that links a game to this engine, and to the crates of its
    /// packs (`packs`, on this machine too).
    pub fn cargo_config(&self, packs: &[PatchedCrate]) -> Result<String> {
        let engine = self;
        let crates = engine.patched_crates()?;
        let mut config = format!(
            "{CONFIG_HEADER}\n\
             # z3d rewrites this file, so edits here are lost. Don't commit it: the paths\n\
             # are specific to this machine.\n\
             #\n\
             # Engine: z3d_engine {} at {}\n\
             # Bevy fork: bevy {} at {}\n\
             {}\
             \n\
             [patch.crates-io]\n",
            engine.version,
            engine.root.display(),
            engine.bevy_version,
            engine.bevy_fork.display(),
            match &engine.winit_fork {
                Some(fork) => format!("# Patched winit: winit {} at {}\n", fork.version, fork.path.display()),
                None => String::new(),
            },
        );
        for krate in &crates {
            config.push_str(&format!(
                "{} = {{ path = {} }}\n",
                krate.name,
                toml_string(&krate.path)?
            ));
        }
        if !packs.is_empty() {
            config.push_str("# The game's packs (z3d.toml's [packs]), on this machine.\n");
        }
        for krate in packs {
            config.push_str(&format!("{} = {{ path = {} }}\n", krate.name, toml_string(&krate.path)?));
        }
        // Libraries compiled incrementally can't go in the shared build cache (cache.rs),
        // and Cargo compiles the engine and Bevy incrementally because they're local
        // folders. The game's own code stays incremental, for quick rebuilds.
        config.push_str(
            "\n# The engine and every other library go in z3d's shared build cache, which\n\
             # needs them compiled in one piece. The game's own code stays incremental.\n\
             [profile.dev.package.\"*\"]\n\
             incremental = false\n",
        );
        Ok(config)
    }
}

/// Finds the patched winit: `Z3D_WINIT_DIR` if set, otherwise `patches/winit` in the
/// Bevy fork.
fn locate_winit_fork(bevy_fork: &Path) -> Result<Option<WinitFork>> {
    let dir = match env::var_os(WINIT_DIR_VAR) {
        Some(dir) => PathBuf::from(dir),
        None => {
            let dir = bevy_fork.join(WINIT_IN_FORK);
            if !dir.join("Cargo.toml").is_file() {
                return Ok(None);
            }
            dir
        }
    };
    let path = canonical(&dir)?;
    let manifest = read_manifest(&path.join("Cargo.toml"))?;
    if package_field(&manifest, "name") != Some("winit") {
        return Err(format!("{} is not a winit checkout: its Cargo.toml isn't the `winit` package.", path.display()));
    }
    let version = package_field(&manifest, "version").unwrap_or("unknown").to_string();
    Ok(Some(WinitFork { path, version }))
}

/// Whether a winit version is in the series Bevy uses (Cargo would ignore the patch otherwise).
fn winit_fits(version: &str) -> bool {
    version.strip_prefix(WINIT_SERIES).is_some_and(|rest| rest.starts_with('.'))
}

/// The Bevy version the engine's workspace asks for (`[workspace.dependencies] bevy`).
fn engine_bevy_requirement(root: &Path) -> Result<Option<String>> {
    let manifest = read_manifest(&root.join("Cargo.toml"))?;
    let bevy = manifest
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(|d| d.get("bevy"));
    Ok(bevy
        .and_then(|b| b.as_str().or_else(|| b.get("version").and_then(|v| v.as_str())))
        .map(str::to_string))
}


/// The Z3D-Engine checkout this binary was built in, found by walking up from the
/// binary (`<checkout>/target/<profile>/z3d`).
pub fn checkout_of_this_binary() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors()
        .find(|dir| dir.join("crates/z3d_engine/Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

/// The engine crate's version, following `version.workspace = true` to the root.
fn engine_version(root: &Path) -> Result<String> {
    let manifest = read_manifest(&root.join("crates/z3d_engine/Cargo.toml"))?;
    if let Some(version) = package_field(&manifest, "version") {
        return Ok(version.to_string());
    }
    let workspace = read_manifest(&root.join("Cargo.toml"))?;
    workspace
        .get("workspace")
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get("version"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("Couldn't find z3d_engine's version under {}", root.display()))
}

pub fn read_manifest(path: &Path) -> Result<toml::Table> {
    let text = fs::read_to_string(path)
        .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    text.parse::<toml::Table>()
        .map_err(|e| format!("{} isn't valid TOML: {e}", path.display()))
}

/// A plain string field of `[package]`. Inherited fields (`x.workspace = true`) give `None`.
fn package_field<'a>(manifest: &'a toml::Table, field: &str) -> Option<&'a str> {
    manifest.get("package")?.get(field)?.as_str()
}

fn canonical(path: &Path) -> Result<PathBuf> {
    path.canonicalize()
        .map_err(|e| format!("Couldn't open {}: {e}", path.display()))
}

/// A path as a quoted TOML string, escaped correctly on every platform.
fn toml_string(path: &Path) -> Result<String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("{} isn't valid UTF-8, which Cargo needs.", path.display()))?;
    Ok(toml::Value::String(text.to_string()).to_string())
}
