//! Engine bundles: the engine and its Bevy fork (with the patched winit) packed as one
//! versioned download, so people need nothing but z3d to make games.
//!
//! A bundle is `z3d-engine-<version>.tar.gz` holding one folder:
//!
//! ```text
//! z3d-engine-<version>/
//!   bundle.toml          what's inside: versions and the Git commits it was packed from
//!   Cargo.toml           the engine's workspace settings (without its development patches)
//!   toolchain.toml       the tool versions games are built with
//!   crates/z3d_engine/   the engine
//!   crates/z3d_bsn/      its scene file reader
//!   crates/z3d_physics/  its physics interface and engines
//!   crates/z3d_jolt_sys/ its Jolt bindings (Jolt's own source is downloaded when a game picks it)
//!   crates/z3d_physx_sys/ its PhysX bindings (likewise)
//!   bevy/                the Bevy fork: its crates, the root bevy package, patches/ (winit, wgpu-hal)
//! ```
//!
//! z3d installs it into `~/.z3d/engines/<version>/`, and a z3d release uses the engine
//! of its own version from there (see `Engine::locate`). Bundles hold source, not compiled
//! libraries: compiled Rust libraries only fit the exact compiler settings and features
//! they were built with, and each game picks its own. The shared build cache (cache.rs)
//! makes the engine compile once per computer instead.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;
use sha2::Digest as _;

use crate::download::{self, Checksum, Download, z3d_home};
use crate::engine::{Engine, Result};
use crate::run::emit;

/// What a bundle holds, at its top.
pub const MANIFEST: &str = "bundle.toml";

/// The engine version this z3d works with: z3d and the engine are released together.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The engine's crates that games build with: the engine, and what it depends on.
const ENGINE_CRATES: [&str; 8] = ["z3d_engine", "z3d_bsn", "z3d_physics", "z3d_presets", "z3d_jolt_sys", "z3d_physx_sys", "z3d_sdl_sys", "z3d_recast_sys"];

/// Files from the engine's checkout that go into a bundle. `Cargo.toml` is added
/// separately, without the patches that point at a development checkout of the fork.
fn engine_file(path: &str) -> bool {
    ENGINE_CRATES.iter().any(|name| path.starts_with(&format!("crates/{name}/"))) || matches!(path, "toolchain.toml") || path.starts_with("LICENSE")
}

/// Files from the Bevy fork that go into a bundle: its crates, the patched winit and the
/// root `bevy` package (its `src/`, and `docs/`, which its documentation includes).
/// Examples, assets, benchmarks and tools stay out (assets alone are 57 MB).
fn bevy_file(path: &str) -> bool {
    ["crates/", "patches/", "src/", "docs/"].iter().any(|dir| path.starts_with(dir))
        || path == "Cargo.toml"
        || path.starts_with("LICENSE")
}

/// Where installed engines live: `~/.z3d/engines`.
pub fn engines_dir() -> Result<PathBuf> {
    Ok(z3d_home()?.join("engines"))
}

/// The installed engine of `version`, if there is one.
pub fn installed(version: &str) -> Option<PathBuf> {
    let dir = engines_dir().ok()?.join(version);
    dir.join("crates/z3d_engine/Cargo.toml").is_file().then_some(dir)
}

/// The versions installed in `~/.z3d/engines`.
pub fn installed_versions() -> Vec<String> {
    let Ok(dir) = engines_dir() else { return Vec::new() };
    let mut versions: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| !name.starts_with('.') && installed(name).is_some())
                .collect()
        })
        .unwrap_or_default();
    versions.sort();
    versions
}

/// Whether `engine` is an installed bundle (rather than a development checkout).
pub fn is_bundle(engine: &Engine) -> bool {
    engine.root.join(MANIFEST).is_file()
}

/// `z3d engine pack`: packs the engine on this machine (a development checkout) into a
/// bundle. Used by the release pipeline; files not committed yet are packed too, and
/// `bundle.toml` says so.
pub fn pack(output: Option<PathBuf>, json: bool) -> Result<u8> {
    let engine = Engine::find()?;
    let packed = pack_bundle(&engine, output)?;
    if json {
        emit(json!({ "event": "engine_packed", "version": engine.version, "path": packed.path, "sha256": packed.sha256, "size_bytes": packed.size, "files": packed.files }));
    } else {
        eprintln!("Packed z3d_engine {} with Bevy {} ({} files)", engine.version, engine.bevy_version, packed.files);
        eprintln!("  {} ({:.1} MB)", packed.path.display(), packed.size as f64 / 1_048_576.0);
        eprintln!("  sha256 {}", packed.sha256);
    }
    Ok(0)
}

/// A packed bundle.
pub struct Packed {
    pub path: PathBuf,
    pub sha256: String,
    pub size: u64,
    pub files: usize,
}

/// Packs `engine` (a development checkout) into `output` (default: the engine's
/// `target/engine-bundles`), with a `.sha256` file next to it.
pub fn pack_bundle(engine: &Engine, output: Option<PathBuf>) -> Result<Packed> {
    if is_bundle(engine) {
        return Err(format!("{} is an installed bundle; pack from the engine's Git checkout.", engine.root.display()));
    }
    let name = format!("z3d-engine-{}", engine.version);
    let output = match output {
        Some(dir) => dir,
        None => engine.root.join("target/engine-bundles"),
    };
    fs::create_dir_all(&output).map_err(|e| format!("Couldn't create {}: {e}", output.display()))?;
    let archive_path = output.join(format!("{name}.tar.gz"));

    let engine_files: Vec<String> = git_files(&engine.root)?.into_iter().filter(|f| engine_file(f)).collect();
    let bevy_files: Vec<String> = git_files(&engine.bevy_fork)?.into_iter().filter(|f| bevy_file(f)).collect();
    if !bevy_files.iter().any(|f| f.starts_with("patches/winit/")) {
        return Err(format!("The Bevy fork at {} has no patches/winit, which iPhone and iPad games need.", engine.bevy_fork.display()));
    }

    let manifest = format!(
        "# What this engine bundle holds. Written by `z3d engine pack`.\n\
         version = {}\n\
         bevy_version = {}\n\
         \n\
         [engine]\n{}\
         \n\
         [bevy]\n{}",
        toml_string(&engine.version),
        toml_string(&engine.bevy_version),
        git_origin(&engine.root),
        git_origin(&engine.bevy_fork),
    );

    let file = File::create(&archive_path).map_err(|e| format!("Couldn't create {}: {e}", archive_path.display()))?;
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::best()));
    let top = Path::new(&name);
    add_bytes(&mut tar, &top.join(MANIFEST), manifest.as_bytes(), false)?;
    add_bytes(&mut tar, &top.join("Cargo.toml"), bundle_workspace_manifest(&engine.root)?.as_bytes(), false)?;
    for path in &engine_files {
        add_file(&mut tar, &engine.root.join(path), &top.join(path))?;
    }
    for path in &bevy_files {
        add_file(&mut tar, &engine.bevy_fork.join(path), &top.join("bevy").join(path))?;
    }
    tar.into_inner()
        .and_then(|gz| gz.finish())
        .map_err(|e| format!("Couldn't write {}: {e}", archive_path.display()))?;

    let sha256 = sha256_of(&archive_path)?;
    let size = fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0);
    let checksum_path = output.join(format!("{name}.tar.gz.sha256"));
    fs::write(&checksum_path, format!("{sha256}  {name}.tar.gz\n"))
        .map_err(|e| format!("Couldn't write {}: {e}", checksum_path.display()))?;
    let files = engine_files.len() + bevy_files.len() + 2;
    Ok(Packed { path: archive_path, sha256, size, files })
}

/// `z3d engine install <file or URL>`: installs a bundle into `~/.z3d/engines/<version>`,
/// replacing that version if it's there. A download is checked against `sha256`, or the
/// `.sha256` file published next to it.
pub fn install(source: &str, sha256: Option<String>, json: bool) -> Result<u8> {
    let (version, destination) = install_bundle(source, sha256, json)?;
    if json {
        emit(json!({ "event": "engine_installed", "version": version, "path": destination }));
    } else {
        eprintln!("Installed z3d_engine {version} into {}", destination.display());
        if version != ENGINE_VERSION {
            eprintln!(
                "This z3d uses engine {ENGINE_VERSION}; to build with {version}, set Z3D_ENGINE_DIR={}",
                destination.display()
            );
        }
    }
    Ok(0)
}

/// Installs a bundle (a file, or a URL checked against `sha256` or its published `.sha256`)
/// into `~/.z3d/engines/<version>`. Returns its version and folder.
pub fn install_bundle(source: &str, sha256: Option<String>, json: bool) -> Result<(String, PathBuf)> {
    let engines = engines_dir()?;
    let _lock = download::lock(&engines, json)?;
    let downloads = engines.join(".downloads");
    let archive = if source.starts_with("https://") || source.starts_with("http://") {
        let expected = match sha256 {
            Some(hash) => hash,
            None => published_checksum(source)?,
        };
        if !json {
            eprintln!("Downloading the engine from {source}");
        }
        download::fetch(&Download { url: source.to_string(), checksum: Checksum::Sha256(expected) }, &downloads, "the engine", json)?
    } else {
        let path = PathBuf::from(source);
        if !path.is_file() {
            return Err(format!("There's no engine bundle at {}.", path.display()));
        }
        let expected = sha256.or_else(|| {
            let sidecar = PathBuf::from(format!("{source}.sha256"));
            fs::read_to_string(sidecar).ok().and_then(|text| text.split_whitespace().next().map(str::to_string))
        });
        if let Some(expected) = expected {
            let actual = sha256_of(&path)?;
            if !actual.eq_ignore_ascii_case(&expected) {
                return Err(format!("{} doesn't match its checksum (expected {expected}, got {actual}).", path.display()));
            }
        }
        path
    };

    let incoming = engines.join(".incoming");
    download::unpack(&archive, &incoming)?;
    let top = fs::read_dir(&incoming)
        .map_err(|e| format!("Couldn't read {}: {e}", incoming.display()))?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join(MANIFEST).is_file())
        .ok_or("That file isn't an engine bundle: it has no bundle.toml.")?;
    let manifest = crate::engine::read_manifest(&top.join(MANIFEST))?;
    let version = manifest
        .get("version")
        .and_then(|v| v.as_str())
        .filter(|v| semver::Version::parse(v).is_ok())
        .ok_or("The bundle's bundle.toml has no valid version.")?
        .to_string();
    if !top.join("crates/z3d_engine/Cargo.toml").is_file() || !top.join("bevy/Cargo.toml").is_file() {
        return Err("The bundle is incomplete: it needs crates/z3d_engine and bevy/.".into());
    }
    let destination = engines.join(&version);
    if destination.exists() {
        fs::remove_dir_all(&destination).map_err(|e| format!("Couldn't replace {}: {e}", destination.display()))?;
    }
    fs::rename(&top, &destination).map_err(|e| format!("Couldn't move the engine into {}: {e}", destination.display()))?;
    let _ = fs::remove_dir_all(&incoming);
    let _ = fs::remove_dir_all(&downloads);
    Ok((version, destination))
}

/// The checksum published next to a download, as `<url>.sha256`.
fn published_checksum(url: &str) -> Result<String> {
    let checksum_url = format!("{url}.sha256");
    let text = ureq::get(&checksum_url)
        .call()
        .and_then(|response| response.into_body().read_to_string())
        .map_err(|e| format!("Couldn't get the engine's checksum from {checksum_url} ({e}). Pass it with --sha256."))?;
    text.split_whitespace()
        .next()
        .filter(|hash| hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_string)
        .ok_or_else(|| format!("{checksum_url} doesn't hold a sha256 checksum."))
}

/// Files Git knows in a checkout (committed or not, minus ignored ones), sorted.
pub fn git_files(dir: &Path) -> Result<Vec<String>> {
    let output = Command::new("git")
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("Packing the engine needs Git: {e}"))?;
    if !output.status.success() {
        return Err(format!("{} isn't a Git checkout: {}", dir.display(), String::from_utf8_lossy(&output.stderr).trim()));
    }
    let mut files: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|f| !f.is_empty())
        // Deleted files Git still lists.
        .filter(|f| dir.join(f).symlink_metadata().is_ok())
        .map(str::to_string)
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// The commit, branch and whether anything wasn't committed, as `bundle.toml` lines.
fn git_origin(dir: &Path) -> String {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let commit = git(&["rev-parse", "HEAD"]).unwrap_or_default();
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let uncommitted = git(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
    format!(
        "commit = {}\nbranch = {}\nuncommitted_changes = {uncommitted}\n",
        toml_string(&commit),
        toml_string(&branch)
    )
}

/// The engine's root `Cargo.toml` for a bundle: its workspace settings (which the engine
/// crate inherits its version and dependencies from), without the patches and build
/// profiles, which only apply when building inside the engine's own checkout.
fn bundle_workspace_manifest(root: &Path) -> Result<String> {
    let mut manifest = crate::engine::read_manifest(&root.join("Cargo.toml"))?;
    manifest.remove("patch");
    manifest.remove("profile");
    if let Some(workspace) = manifest.get_mut("workspace").and_then(|w| w.as_table_mut()) {
        workspace.insert(
            "members".into(),
            toml::Value::Array(ENGINE_CRATES.iter().map(|name| format!("crates/{name}").into()).collect()),
        );
        workspace.remove("exclude");
    }
    let text = toml::to_string(&manifest).map_err(|e| format!("Couldn't write the bundle's Cargo.toml: {e}"))?;
    Ok(format!("# The engine's workspace settings, packed by `z3d engine pack`.\n{text}"))
}

fn add_bytes<W: io::Write>(tar: &mut tar::Builder<W>, path: &Path, bytes: &[u8], executable: bool) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(if executable { 0o755 } else { 0o644 });
    header.set_mtime(0);
    header.set_entry_type(tar::EntryType::Regular);
    tar.append_data(&mut header, path, bytes).map_err(|e| format!("Couldn't pack {}: {e}", path.display()))
}

/// Adds a file with fixed times and owners, so packing the same files gives the same bundle.
pub(crate) fn add_file<W: io::Write>(tar: &mut tar::Builder<W>, source: &Path, path: &Path) -> Result<()> {
    let metadata = source.symlink_metadata().map_err(|e| format!("Couldn't read {}: {e}", source.display()))?;
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(source).map_err(|e| format!("Couldn't read {}: {e}", source.display()))?;
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_mtime(0);
        return tar.append_link(&mut header, path, &target).map_err(|e| format!("Couldn't pack {}: {e}", source.display()));
    }
    let bytes = fs::read(source).map_err(|e| format!("Couldn't read {}: {e}", source.display()))?;
    add_bytes(tar, path, &bytes, is_executable(&metadata))
}

#[cfg(unix)]
fn is_executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &fs::Metadata) -> bool {
    false
}

pub fn sha256_of(path: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let read = io::Read::read(&mut file, &mut buffer).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn toml_string(text: &str) -> String {
    toml::Value::String(text.to_string()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_files_a_game_needs() {
        assert!(engine_file("crates/z3d_engine/src/lib.rs"));
        assert!(engine_file("toolchain.toml"));
        assert!(engine_file("crates/z3d_bsn/src/parse.rs"));
        assert!(!engine_file("crates/z3d_cli/src/main.rs"));
        assert!(!engine_file("benchmarks/run.sh"));
        assert!(bevy_file("crates/bevy_ecs/src/lib.rs"));
        assert!(bevy_file("patches/winit/Cargo.toml"));
        assert!(bevy_file("Cargo.toml"));
        assert!(bevy_file("src/lib.rs"));
        assert!(bevy_file("docs/cargo_features.md"));
        assert!(!bevy_file("assets/models/FlightHelmet.gltf"));
        assert!(!bevy_file("examples/3d/3d_scene.rs"));
    }
}
