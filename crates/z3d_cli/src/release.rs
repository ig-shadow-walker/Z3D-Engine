//! z3d's releases on GitHub: where they are, downloading the engine of z3d's own version,
//! and `z3d upgrade`.
//!
//! Each release (tag `v<version>`) holds:
//!
//! - `z3d-<computer>.tar.gz` (`.zip` on Windows): the `z3d` program, for `macos-aarch64`,
//!   `macos-x86_64`, `windows-x86_64`, `windows-aarch64`, `linux-x86_64`, `linux-aarch64`;
//! - `z3d-engine-<version>.tar.gz`: the engine bundle (see bundle.rs);
//! - `install.sh` and `install.ps1`: the one-line installers;
//! - `z3d-version.txt`: the release's version, so the newest one can be found;
//! - `SHA256SUMS`: every file's checksum.
//!
//! Names without a version let `.../releases/latest/download/<name>` always point at the
//! newest release, which is what the installers use. Releases are made with
//! `z3d release` (see release_build.rs) and uploaded by hand.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

use crate::download::{self, Checksum, Download, z3d_home};
use crate::engine::Result;
use crate::run::emit;
use crate::toolchain::this_computer;

/// The GitHub repository z3d is released from.
pub const REPOSITORY: &str = "ig-shadow-walker/Z3D-Engine";

/// Overrides where releases are downloaded from (for testing a release before uploading
/// it, from a local web server): laid out like GitHub's, `<url>/download/v<version>/<file>`
/// and `<url>/latest/download/<file>`.
pub const RELEASES_VAR: &str = "Z3D_RELEASES_URL";

/// The engine bundle's checksum, built into release builds of z3d (see release_build.rs),
/// so the engine z3d downloads is exactly the one released with it.
const ENGINE_SHA256: Option<&str> = option_env!("Z3D_ENGINE_SHA256");

pub fn releases_url() -> String {
    env::var(RELEASES_VAR).unwrap_or_else(|_| format!("https://github.com/{REPOSITORY}/releases"))
}

/// A file of release `version`.
pub(crate) fn file_url(version: &str, name: &str) -> String {
    format!("{}/download/v{version}/{name}", releases_url())
}

/// The name of the archive holding `z3d` for `computer` (`macos-aarch64`, ...).
pub fn program_archive(computer: &str) -> String {
    let extension = if computer.starts_with("windows") { "zip" } else { "tar.gz" };
    format!("z3d-{computer}.{extension}")
}

pub fn engine_archive(version: &str) -> String {
    format!("z3d-engine-{version}.tar.gz")
}

/// Downloads and installs a released engine (this z3d's own, or the older one a game is made
/// with) into `~/.z3d/engines/<version>`. Progress goes to stderr, so it never mixes with
/// JSON output.
pub fn install_engine(version: &str) -> Result<()> {
    let url = file_url(version, &engine_archive(version));
    eprintln!("Installing the Z3D engine {version} (once, about 10 MB)");
    let sha256 = match ENGINE_SHA256.filter(|_| version == crate::bundle::ENGINE_VERSION) {
        Some(hash) => hash.to_string(),
        None => checksum_from_list(version, &engine_archive(version))?,
    };
    crate::bundle::install_bundle(&url, Some(sha256), false)
        .map(|_| ())
        .map_err(|e| format!("Couldn't install the Z3D engine {version}: {e}"))
}

/// A file's checksum from a release's `SHA256SUMS`.
fn checksum_from_list(version: &str, name: &str) -> Result<String> {
    let url = file_url(version, "SHA256SUMS");
    let list = fetch_text(&url)?;
    list.lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, file)| file.trim().trim_start_matches('*') == name)
        .map(|(hash, _)| hash.to_string())
        .ok_or_else(|| format!("{url} has no checksum for {name}."))
}

/// A small text file from a release.
pub(crate) fn fetch_text(url: &str) -> Result<String> {
    ureq::get(url)
        .call()
        .and_then(|response| response.into_body().read_to_string())
        .map_err(|e| format!("Couldn't download {url}: {e}"))
}

/// The newest released version.
pub(crate) fn latest_version() -> Result<semver::Version> {
    let url = format!("{}/latest/download/z3d-version.txt", releases_url());
    let text = fetch_text(&url)?;
    semver::Version::parse(text.trim()).map_err(|e| format!("{url} doesn't hold a version ({e})."))
}

/// `z3d upgrade`: replaces this z3d with the newest release (or `to`), then sets up what
/// that version needs: its engine, its Rust and tool versions. Platforms set up before stay
/// set up.
pub fn upgrade(to: Option<String>, json: bool) -> Result<u8> {
    let exe = env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| format!("Couldn't find z3d itself: {e}"))?;
    if crate::engine::checkout_of_this_binary().is_some() {
        return Err(format!(
            "This z3d was built from the engine's source at {}; update it with Git and Cargo instead.",
            exe.display()
        ));
    }
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION")).map_err(|e| e.to_string())?;
    let target = match to {
        Some(version) => semver::Version::parse(version.trim_start_matches('v')).map_err(|e| format!("{version} isn't a version: {e}"))?,
        None => latest_version()?,
    };
    if target == current {
        if json {
            emit(json!({ "event": "upgrade", "version": current.to_string(), "changed": false }));
        } else {
            eprintln!("z3d {current} is the newest version.");
        }
        return Ok(0);
    }
    let version = target.to_string();
    let computer = this_computer();
    let name = program_archive(&computer);
    let checksum = checksum_from_list(&version, &name)?;
    if !json {
        eprintln!("Upgrading z3d {current} to {version}");
    }
    let staging = z3d_home()?.join("upgrade");
    let _ = fs::remove_dir_all(&staging);
    let archive = download::fetch(&Download { url: file_url(&version, &name), checksum: Checksum::Sha256(checksum) }, &staging, "z3d", json)?;
    let unpacked = staging.join("unpacked");
    download::unpack(&archive, &unpacked)?;
    let program_name = exe.file_name().map(|n| n.to_os_string()).unwrap_or_else(|| "z3d".into());
    let new_program = find_file(&unpacked, &program_name).ok_or("The release's archive doesn't contain z3d.")?;
    replace_program(&new_program, &exe)?;
    let _ = fs::remove_dir_all(&staging);

    // The new z3d installs its engine and the tool versions it pins.
    let status = Command::new(&exe)
        .args(["toolchain", "update"])
        .args(json.then_some("--json"))
        .status()
        .map_err(|e| format!("Upgraded to z3d {version}, but couldn't start it: {e}"))?;
    if json {
        emit(json!({ "event": "upgrade", "from": current.to_string(), "version": version, "changed": true }));
    } else {
        eprintln!("Upgraded to z3d {version}.");
        eprintln!("Games stay on the engine they're made with: in a game's folder, `z3d engine upgrade` tries it with the new one.");
    }
    Ok(if status.success() { 0 } else { 1 })
}

fn find_file(dir: &Path, name: &std::ffi::OsStr) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if path.file_name() == Some(name) {
            return Some(path);
        }
    }
    None
}

/// Puts the new program where the running one is. Unix lets a running program's file be
/// replaced; Windows only lets it be renamed, so the old one is moved aside first (and
/// removed the next time).
fn replace_program(new: &Path, current: &Path) -> Result<()> {
    let incoming = current.with_extension("incoming");
    fs::copy(new, &incoming).map_err(|e| format!("Couldn't write {}: {e}", incoming.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&incoming, fs::Permissions::from_mode(0o755));
    }
    if cfg!(windows) {
        let old = current.with_extension("old.exe");
        let _ = fs::remove_file(&old);
        fs::rename(current, &old).map_err(|e| format!("Couldn't move the old z3d aside: {e}"))?;
    }
    fs::rename(&incoming, current).map_err(|e| format!("Couldn't put the new z3d in place at {}: {e}", current.display()))
}

/// Removes the program an upgrade on Windows moved aside.
pub fn remove_old_program() {
    if cfg!(windows)
        && let Ok(exe) = env::current_exe()
    {
        let _ = fs::remove_file(exe.with_extension("old.exe"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_release_files_for_every_computer() {
        assert_eq!(program_archive("macos-aarch64"), "z3d-macos-aarch64.tar.gz");
        assert_eq!(program_archive("windows-x86_64"), "z3d-windows-x86_64.zip");
        assert_eq!(engine_archive("0.2.0"), "z3d-engine-0.2.0.tar.gz");
        // Every computer z3d is released for is one the tool version list knows.
        let toolchain = crate::toolchain::Toolchain::parse(
            &fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../toolchain.toml")).unwrap(),
        )
        .unwrap();
        for (computer, _) in crate::release_build::COMPUTERS {
            assert!(toolchain.rustup.downloads.contains_key(computer), "{computer}");
        }
    }

    #[test]
    fn the_installers_download_what_releases_hold() {
        let installer = |name: &str| fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer").join(name)).unwrap();
        let (sh, ps1) = (installer("install.sh"), installer("install.ps1"));
        for text in [&sh, &ps1] {
            assert!(text.contains(&format!("https://github.com/{REPOSITORY}/releases")), "installers download from z3d's repository");
            assert!(text.contains("SHA256SUMS") && text.contains("latest/download"));
        }
        assert!(sh.contains("z3d-$os-$arch.tar.gz") && ps1.contains("z3d-windows-$arch.zip"));
    }
}
