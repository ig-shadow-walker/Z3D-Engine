//! The build folder every game shares (`~/.z3d/build`), and keeping it within a size
//! limit. See cache.rs for how it fits with sccache.
//!
//! Cargo keeps each compiled library in its own folder, `<profile>/build/<package>/<hash>`
//! (or `<target>/<profile>/build/...` when building for another platform). After every
//! build z3d marks the folders that build used (a `.z3d-used` file), and when the shared
//! folder is over its limit it deletes the folders used least recently. Deleting is always
//! safe: Cargo compiles a library again when it's missing. z3d never deletes what the build
//! that just finished used, and leaves alone any profile folder a running build has locked
//! (Cargo's own `.cargo-build-lock`).
//!
//! The limit is `size_gb` under `[build_cache]` in `~/.z3d/config.toml`, for the shared
//! folder and sccache together.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use crate::cache::BuildCache;
use crate::download::z3d_home;
use crate::engine::{Project, Result};
use crate::export::size_on_disk;
use crate::run::emit;

/// The limit when the person hasn't set one, in GB: room for one engine version compiled
/// for this computer and a couple of export platforms.
const DEFAULT_SIZE_GB: f64 = 25.0;
/// sccache's share of the limit.
const SCCACHE_SHARE: f64 = 0.2;
/// Trimming goes this far under the limit, so it doesn't run again after the next build.
const TRIM_TO: f64 = 0.8;
/// The mark z3d leaves in each library's folder when a build uses it.
const USED_MARK: &str = ".z3d-used";

/// How much the build cache may hold on this computer.
pub struct Limits {
    pub total_bytes: u64,
}

impl Limits {
    /// Reads `[build_cache] size_gb` from `~/.z3d/config.toml`.
    pub fn load() -> Self {
        let size_gb = z3d_home()
            .ok()
            .and_then(|home| fs::read_to_string(home.join("config.toml")).ok())
            .and_then(|text| text.parse::<toml::Table>().ok())
            .and_then(|config| {
                let value = config.get("build_cache")?.get("size_gb")?;
                value.as_float().or_else(|| value.as_integer().map(|n| n as f64))
            })
            .filter(|gb| *gb >= 1.0)
            .unwrap_or(DEFAULT_SIZE_GB);
        Limits { total_bytes: (size_gb * 1e9) as u64 }
    }

    pub fn sccache_bytes(&self) -> u64 {
        (self.total_bytes as f64 * SCCACHE_SHARE) as u64
    }

    /// What the shared build folder may hold.
    pub fn folder_bytes(&self) -> u64 {
        self.total_bytes - self.sccache_bytes()
    }
}

/// `~/.z3d/build`.
pub fn dir() -> Result<PathBuf> {
    Ok(z3d_home()?.join("build"))
}

/// The build folder every game shares, for `project`: `~/.z3d/build`, unless another game
/// with the same name owns it there, or the cache is switched off. `None` means the game
/// builds in its own `target/` (with sccache still helping).
pub fn shared_build_dir(project: &Project, json: bool) -> Option<PathBuf> {
    if BuildCache::switched_off() || std::env::var_os("CARGO_BUILD_BUILD_DIR").is_some() {
        return None;
    }
    let dir = dir().ok()?;
    match claim_name(&dir, project) {
        Ok(true) => Some(dir),
        Ok(false) => {
            let message = format!(
                "Another game named {} already uses z3d's shared build folder, so this one builds on its own \
                 (slower the first time). Give it a different `name` in Cargo.toml to share.",
                project.name
            );
            if json {
                emit(json!({ "event": "warning", "what": "build_cache", "message": message }));
            } else {
                eprintln!("{message}");
            }
            None
        }
        Err(_) => None,
    }
}

/// Serialises z3d's own changes to the shared folder (claiming names, trimming).
fn lock_games(dir: &Path) -> Result<File> {
    fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    let lock = File::create(dir.join(".games.lock")).map_err(|e| format!("Couldn't lock {}: {e}", dir.display()))?;
    lock.lock().map_err(|e| format!("Couldn't lock {}: {e}", dir.display()))?;
    Ok(lock)
}

fn read_owners(dir: &Path) -> toml::Table {
    fs::read_to_string(dir.join("games.toml")).ok().and_then(|text| text.parse().ok()).unwrap_or_default()
}

fn write_owners(dir: &Path, owners: &toml::Table) -> Result<()> {
    let path = dir.join("games.toml");
    let text = format!(
        "# Which game folder owns each game name in z3d's shared build folder. Written by z3d.\n{}",
        toml::to_string(owners).map_err(|e| e.to_string())?
    );
    fs::write(&path, text).map_err(|e| format!("Couldn't write {}: {e}", path.display()))
}

/// Whether `project` may use the shared build folder under its package name: the name is
/// free, already this game's, or owned by a folder that's gone (the game was moved or
/// deleted; its compiled files are removed so they can't be mistaken for this game's).
fn claim_name(dir: &Path, project: &Project) -> Result<bool> {
    let _lock = lock_games(dir)?;
    let mut owners = read_owners(dir);
    let this = project.dir.canonicalize().unwrap_or_else(|_| project.dir.clone());
    match owners.get(&project.name).and_then(|v| v.as_str()).map(PathBuf::from) {
        Some(owner) if owner == this => return Ok(true),
        Some(owner) if owner.join("Cargo.toml").is_file() => return Ok(false),
        Some(_) => remove_compiled(dir, &project.name),
        None => {}
    }
    owners.insert(project.name.clone(), toml::Value::String(this.to_string_lossy().into_owned()));
    write_owners(dir, &owners)?;
    Ok(true)
}

/// Games recorded in the shared folder whose folders are gone (deleted or moved), with how
/// much was compiled for each.
pub fn gone_games(dir: &Path) -> Vec<(String, u64)> {
    read_owners(dir)
        .iter()
        .filter(|(_, owner)| owner.as_str().is_none_or(|path| !Path::new(path).join("Cargo.toml").is_file()))
        .map(|(name, _)| (name.clone(), compiled_size(dir, name)))
        .collect()
}

/// `z3d toolchain clean`: removes what was compiled for games that are gone. Returns the
/// bytes freed.
pub fn clean_gone_games(dir: &Path) -> u64 {
    let Ok(_lock) = lock_games(dir) else { return 0 };
    let before = size_on_disk(dir);
    forget_gone_games(dir);
    before.saturating_sub(size_on_disk(dir))
}

/// Forgets games whose folders are gone and removes what was compiled for them. Returns
/// their names. The caller holds the games lock.
fn forget_gone_games(dir: &Path) -> Vec<String> {
    let mut owners = read_owners(dir);
    let gone: Vec<String> = gone_games(dir).into_iter().map(|(name, _)| name).collect();
    for name in &gone {
        remove_compiled(dir, name);
        owners.remove(name);
    }
    if !gone.is_empty() {
        let _ = write_owners(dir, &owners);
    }
    gone
}

/// The profile folders in the shared folder: `<profile>` and `<target>/<profile>`, each
/// holding `build/` (and maybe `incremental/`).
fn profile_dirs(dir: &Path) -> Vec<PathBuf> {
    let children = |path: &Path| -> Vec<PathBuf> {
        fs::read_dir(path).map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
    };
    let mut profiles = Vec::new();
    for child in children(dir) {
        if child.join("build").is_dir() {
            profiles.push(child.clone());
        }
        profiles.extend(children(&child).into_iter().filter(|p| p.join("build").is_dir()));
    }
    profiles
}

/// A package's compiled files in the shared build folder, for every profile and target,
/// with its incremental-compilation files.
fn compiled_files(dir: &Path, name: &str) -> Vec<PathBuf> {
    let crate_prefix = format!("{}-", name.replace('-', "_"));
    let mut found = Vec::new();
    for profile in profile_dirs(dir) {
        found.push(profile.join("build").join(name));
        found.extend(
            read_dirs(&profile.join("incremental"))
                .into_iter()
                .filter(|path| path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&crate_prefix))),
        );
    }
    found.retain(|path| path.exists());
    found
}

fn compiled_size(dir: &Path, name: &str) -> u64 {
    compiled_files(dir, name).iter().map(|path| size_on_disk(path)).sum()
}

/// Removes a package's compiled files from the shared build folder.
fn remove_compiled(dir: &Path, name: &str) {
    for path in compiled_files(dir, name) {
        let _ = fs::remove_dir_all(path);
    }
}

/// The library folders one build used, collected from Cargo's messages.
#[derive(Default)]
pub struct Usage {
    units: BTreeSet<PathBuf>,
}

impl Usage {
    /// Notes the library folders a Cargo message names: what a library compiled to (or was
    /// already compiled to), and where a build script wrote its files.
    pub fn note(&mut self, message: &Value, dir: &Path) {
        let mut paths: Vec<&str> = message["filenames"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        paths.extend(message["out_dir"].as_str());
        for path in paths {
            if let Some(unit) = unit_of(Path::new(path), dir) {
                self.units.insert(unit);
            }
        }
    }
}

/// The library folder (`.../build/<package>/<hash>`) a file in the shared folder is in.
fn unit_of(path: &Path, dir: &Path) -> Option<PathBuf> {
    if !path.starts_with(dir) {
        return None;
    }
    path.ancestors()
        .take_while(|a| a.starts_with(dir) && *a != dir)
        .find(|a| a.parent().and_then(Path::parent).and_then(Path::file_name).is_some_and(|n| n == "build"))
        .map(Path::to_path_buf)
}

/// After a build in the shared folder: marks what it used, then trims the folder if it's
/// over its limit. Problems here never fail the build.
pub fn after_build(dir: &Path, usage: &Usage, started: SystemTime, json: bool) {
    let now = SystemTime::now();
    for unit in &usage.units {
        if let Ok(file) = File::options().create(true).write(true).truncate(false).open(unit.join(USED_MARK)) {
            let _ = file.set_modified(now);
        }
    }
    // A minute's grace, in case this computer's clock and the file system's disagree.
    let keep_after = started.checked_sub(Duration::from_secs(60)).unwrap_or(started);
    let limits = Limits::load();
    let trimmed = trim(dir, limits.folder_bytes(), keep_after);
    if trimmed.freed > 0 {
        let message = format!(
            "Freed {} of old compiled libraries from z3d's shared build folder (limit {}; change it with \
             [build_cache] size_gb in {}).",
            gigabytes(trimmed.freed),
            gigabytes(limits.folder_bytes()),
            z3d_home().map(|h| h.join("config.toml").display().to_string()).unwrap_or_default()
        );
        if json {
            emit(json!({ "event": "build_cache_trimmed", "freed_bytes": trimmed.freed, "size_bytes": trimmed.size, "limit_bytes": limits.folder_bytes(), "message": message }));
        } else {
            eprintln!("{message}");
        }
    }
}

pub struct Trimmed {
    pub freed: u64,
    /// The folder's size afterwards.
    pub size: u64,
}

/// Brings the shared folder under `limit` bytes: first the files of games that are gone,
/// then the library folders used least recently, down to `TRIM_TO` of the limit. Keeps
/// everything used since `keep_after`, and skips profile folders a build has locked.
pub fn trim(dir: &Path, limit: u64, keep_after: SystemTime) -> Trimmed {
    let Ok(_lock) = lock_games(dir) else { return Trimmed { freed: 0, size: size_on_disk(dir) } };
    let before = size_on_disk(dir);
    if before <= limit {
        return Trimmed { freed: 0, size: before };
    }
    forget_gone_games(dir);
    let mut size = size_on_disk(dir);
    let target = (limit as f64 * TRIM_TO) as u64;

    // Hold Cargo's own lock on every profile folder trimmed, so no build starts in it
    // meanwhile; a folder that's locked has a build running and is left alone.
    let mut held = Vec::new();
    let mut units: Vec<(SystemTime, PathBuf)> = Vec::new();
    for profile in profile_dirs(dir) {
        let Ok(lock) = File::options().create(true).write(true).truncate(false).open(profile.join(".cargo-build-lock")) else {
            continue;
        };
        if lock.try_lock().is_err() {
            continue;
        }
        held.push(lock);
        for package in read_dirs(&profile.join("build")) {
            for unit in read_dirs(&package) {
                units.push((last_used(&unit), unit));
            }
        }
        for incremental in read_dirs(&profile.join("incremental")) {
            units.push((modified(&incremental), incremental));
        }
    }
    units.sort();
    for (used, unit) in units {
        if size <= target || used >= keep_after {
            break;
        }
        let unit_size = size_on_disk(&unit);
        if fs::remove_dir_all(&unit).is_ok() {
            size = size.saturating_sub(unit_size);
            // An emptied package folder goes too.
            if let Some(package) = unit.parent() {
                let _ = fs::remove_dir(package);
            }
        }
    }
    drop(held);
    Trimmed { freed: before.saturating_sub(size), size }
}

/// Empties the shared folder, except profile folders a build has locked. Returns the bytes
/// freed.
pub fn clear(dir: &Path) -> u64 {
    let Ok(_lock) = lock_games(dir) else { return 0 };
    let before = size_on_disk(dir);
    for profile in profile_dirs(dir) {
        let Ok(lock) = File::options().create(true).write(true).truncate(false).open(profile.join(".cargo-build-lock")) else {
            continue;
        };
        if lock.try_lock().is_ok() {
            let _ = fs::remove_dir_all(profile.join("build"));
            let _ = fs::remove_dir_all(profile.join("incremental"));
        }
    }
    let _ = fs::remove_file(dir.join("games.toml"));
    before.saturating_sub(size_on_disk(dir))
}

fn read_dirs(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path).map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// When a library folder was last used: z3d's mark, which every build that uses it renews
/// (including the build that compiled it), or, for folders without one, when Cargo wrote it.
/// Not the newer of the two: writing the mark changes the folder's own time.
fn last_used(unit: &Path) -> SystemTime {
    let mark = unit.join(USED_MARK);
    if mark.is_file() { modified(&mark) } else { modified(unit) }
}

pub fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("z3d-build-folder-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn unit(dir: &Path, profile: &str, package: &str, hash: &str, bytes: usize, used: SystemTime) -> PathBuf {
        let unit = dir.join(profile).join("build").join(package).join(hash);
        fs::create_dir_all(unit.join("out")).unwrap();
        fs::write(unit.join("out/lib.rlib"), vec![0u8; bytes]).unwrap();
        File::create(unit.join(USED_MARK)).unwrap().set_modified(used).unwrap();
        unit
    }

    #[test]
    fn finds_the_library_folder_of_a_file() {
        let dir = Path::new("/home/me/.z3d/build");
        let file = dir.join("debug/build/bevy_ecs/0123abcd/out/libbevy_ecs-0123abcd.rlib");
        assert_eq!(unit_of(&file, dir), Some(dir.join("debug/build/bevy_ecs/0123abcd")));
        let cross = dir.join("aarch64-apple-ios/release/build/serde_core/feed/out");
        assert_eq!(unit_of(&cross, dir), Some(dir.join("aarch64-apple-ios/release/build/serde_core/feed")));
        assert_eq!(unit_of(Path::new("/my/game/target/debug/game"), dir), None);
    }

    #[test]
    fn removes_the_least_recently_used_libraries_first() {
        let dir = scratch("trim");
        let day = Duration::from_secs(86_400);
        let now = SystemTime::now();
        let old = unit(&dir, "debug", "old_crate", "aaaa", 400_000, now - day * 30);
        let older = unit(&dir, "release", "older_crate", "bbbb", 400_000, now - day * 60);
        let recent = unit(&dir, "debug", "recent_crate", "cccc", 400_000, now - day);
        let current = unit(&dir, "debug", "current_crate", "dddd", 400_000, now);

        // Limit 1 MB: trims to 0.8 MB, so the two oldest go and the rest stay.
        let trimmed = trim(&dir, 1_000_000, now - Duration::from_secs(60));
        assert!(!older.exists() && !old.exists(), "the least recently used go first");
        assert!(recent.exists() && current.exists());
        assert!(trimmed.freed >= 800_000 && trimmed.size <= 1_000_000, "freed {} size {}", trimmed.freed, trimmed.size);
        assert!(!dir.join("release/build/older_crate").exists(), "empty package folders go too");

        // What the last build used is never removed, even over the limit.
        let trimmed = trim(&dir, 100_000, now - Duration::from_secs(60));
        assert!(current.exists() && !recent.exists());
        assert!(trimmed.size > 100_000);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaves_a_folder_alone_while_a_build_has_it_locked() {
        let dir = scratch("locked");
        let long_ago = SystemTime::now() - Duration::from_secs(86_400 * 90);
        let busy = unit(&dir, "debug", "busy_crate", "aaaa", 500_000, long_ago);
        let idle = unit(&dir, "release", "idle_crate", "bbbb", 500_000, long_ago);
        let cargo = File::create(dir.join("debug/.cargo-build-lock")).unwrap();
        cargo.lock().unwrap();
        trim(&dir, 100_000, SystemTime::now());
        assert!(busy.exists(), "a running build's folder is left alone");
        assert!(!idle.exists());
        drop(cargo);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgets_games_that_are_gone() {
        let dir = scratch("gone");
        let game = dir.join("games/kept");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("Cargo.toml"), "").unwrap();
        let mut owners = toml::Table::new();
        owners.insert("kept".into(), toml::Value::String(game.to_string_lossy().into()));
        owners.insert("deleted".into(), toml::Value::String(dir.join("games/deleted").to_string_lossy().into()));
        write_owners(&dir, &owners).unwrap();
        let now = SystemTime::now();
        let deleted = unit(&dir, "debug", "deleted", "aaaa", 10, now);
        let kept = unit(&dir, "debug", "kept", "bbbb", 10, now);
        assert_eq!(forget_gone_games(&dir), ["deleted"]);
        assert!(!deleted.exists() && kept.exists());
        assert!(read_owners(&dir).get("deleted").is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
