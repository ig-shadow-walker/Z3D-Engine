//! What building Linux games needs, which z3d installs for itself the first time:
//!
//! - **Zig**, used only as a C compiler and linker for Linux. It can target an older glibc
//!   from any computer, so games run on practically every Linux system.
//! - **Linux's audio (ALSA) and device (udev) libraries**, from Debian 11 (the base of
//!   Valve's Steam Runtime), which games link against.
//!
//! Everything is open source; there's no license to accept. They live in `~/.z3d/linux`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::download::{self, Download, z3d_home};
use crate::engine::{Engine, Result};
use crate::rust::PrivateRust;
use crate::toolchain::{LinuxPins, Toolchain};

/// One Linux processor family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arch {
    pub id: &'static str,
    pub label: &'static str,
    pub triple: &'static str,
    zig_target: &'static str,
    /// Where Debian keeps this processor's libraries.
    multiarch: &'static str,
}

const DEBIAN: &str = "https://deb.debian.org/debian/";
/// Where Debian moves packages once a release is retired.
const DEBIAN_ARCHIVE: &str = "https://archive.debian.org/debian/";

pub const X64: Arch = Arch {
    id: "x64",
    label: "64-bit Linux PCs and the Steam Deck",
    triple: "x86_64-unknown-linux-gnu",
    zig_target: "x86_64-linux-gnu",
    multiarch: "x86_64-linux-gnu",
};

pub const ARM64: Arch = Arch {
    id: "arm64",
    label: "64-bit ARM Linux",
    triple: "aarch64-unknown-linux-gnu",
    zig_target: "aarch64-linux-gnu",
    multiarch: "aarch64-linux-gnu",
};

/// The libraries games link against, as `pkg-config` names, link names and versions.
pub const SYSTEM_LIBRARIES: [(&str, &str, &str); 2] = [("alsa", "asound", "1.2.4"), ("libudev", "udev", "247")];

pub struct LinuxTools {
    pub root: PathBuf,
    /// The versions the engine wants (from its `toolchain.toml`).
    pub pins: LinuxPins,
    rust: PrivateRust,
}

pub struct Piece {
    pub name: String,
    pub installed: bool,
}

impl LinuxTools {
    pub fn locate(engine: &Engine) -> Result<Self> {
        Ok(LinuxTools {
            root: z3d_home()?.join("linux"),
            pins: Toolchain::load(engine)?.linux,
            rust: PrivateRust::new(engine)?,
        })
    }

    pub fn zig(&self) -> Option<PathBuf> {
        let folder = self.pins.zig.archive_stem()?;
        Some(self.root.join("zig").join(folder).join(if cfg!(windows) { "zig.exe" } else { "zig" }))
    }

    /// Where an architecture's system libraries are.
    pub fn libraries(&self, arch: &Arch) -> PathBuf {
        self.root.join("libs").join(arch.id)
    }

    fn libraries_installed(&self, arch: &Arch) -> bool {
        let dir = self.libraries(arch);
        SYSTEM_LIBRARIES.iter().all(|(_, link, _)| dir.join(format!("lib{link}.so")).is_file())
    }

    pub fn pieces(&self, archs: &[&Arch]) -> Vec<Piece> {
        let mut pieces = vec![Piece {
            name: format!("Zig {} (C compiler and linker for Linux)", self.pins.zig.version),
            installed: self.zig().is_some_and(|z| z.is_file()),
        }];
        for arch in archs {
            pieces.push(Piece {
                name: format!("Linux audio and device libraries ({})", arch.id),
                installed: self.libraries_installed(arch),
            });
            pieces.push(Piece { name: format!("Rust target {}", arch.triple), installed: self.rust.target_installed(arch.triple) });
        }
        pieces
    }

    pub fn ready(&self, archs: &[&Arch]) -> bool {
        self.pieces(archs).iter().all(|p| p.installed)
    }

    pub fn install(&self, archs: &[&Arch], json: bool) -> Result<()> {
        if self.ready(archs) {
            return Ok(());
        }
        // Only Rust targets missing: no Linux downloads to announce.
        if self.pieces(archs).iter().all(|p| p.installed || p.name.starts_with("Rust target")) {
            return self.rust.ensure_targets(&archs.iter().map(|a| a.triple).collect::<Vec<_>>(), json);
        }
        let zig = self.pins.zig.download().ok_or("z3d can't install the Linux build tools on this kind of computer yet.")?;
        let _lock = download::lock(&self.root, json)?;
        say(json, &format!("Installing the tools Linux builds need (once, about 55 MB) into {}", self.root.display()));
        let downloads = self.root.join("downloads");
        if !self.zig().is_some_and(|z| z.is_file()) {
            say(json, &format!("Zig {}", self.pins.zig.version));
            let archive = download::fetch(&zig, &downloads, "Zig", json)?;
            download::unpack(&archive, &self.root.join("zig"))?;
        }
        for arch in archs {
            if !self.libraries_installed(arch) {
                say(json, &format!("Linux audio and device libraries ({}), from Debian 11", arch.id));
                self.install_libraries(arch, &downloads, json)?;
            }
        }
        self.rust.ensure_targets(&archs.iter().map(|a| a.triple).collect::<Vec<_>>(), json)?;
        let _ = fs::remove_dir_all(&downloads);
        if !self.ready(archs) {
            let missing: Vec<String> = self.pieces(archs).into_iter().filter(|p| !p.installed).map(|p| p.name).collect();
            return Err(format!("Some Linux tools still aren't installed: {}.", missing.join(", ")));
        }
        Ok(())
    }

    /// Downloads Debian's packages and keeps just their libraries, named the way the
    /// linker looks for them (`libasound.so`).
    fn install_libraries(&self, arch: &Arch, downloads: &Path, json: bool) -> Result<()> {
        let target = self.libraries(arch);
        let _ = fs::remove_dir_all(&target);
        fs::create_dir_all(&target).map_err(|e| format!("Couldn't create {}: {e}", target.display()))?;
        let packages = self.pins.libraries.get(arch.id).cloned().unwrap_or_default();
        for package in &packages {
            let deb = fetch_debian(package, downloads, json)?;
            let unpacked = downloads.join("deb");
            download::unpack(&deb, &unpacked)?;
            let data = fs::read_dir(&unpacked)
                .map_err(|e| format!("Couldn't read {}: {e}", unpacked.display()))?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("data.tar")))
                .ok_or_else(|| format!("{} has no data archive.", deb.display()))?;
            let files = downloads.join("deb-data");
            download::unpack(&data, &files)?;
            for dir in [format!("usr/lib/{}", arch.multiarch), format!("lib/{}", arch.multiarch)] {
                let Ok(entries) = fs::read_dir(files.join(&dir)) else { continue };
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    // The real file, such as libasound.so.2.0.0; the links next to it
                    // are recreated as copies below.
                    if let Some((link_name, _)) = name.split_once(".so.")
                        && entry.path().is_file()
                        && !entry.path().is_symlink()
                    {
                        let link = format!("{link_name}.so");
                        fs::copy(entry.path(), target.join(&link))
                            .map_err(|e| format!("Couldn't copy {name}: {e}"))?;
                    }
                }
            }
            let _ = fs::remove_dir_all(&unpacked);
            let _ = fs::remove_dir_all(&files);
        }
        if self.libraries_installed(arch) {
            Ok(())
        } else {
            Err(format!("Debian's packages didn't contain the expected libraries for {}.", arch.id))
        }
    }

    /// The scripts Cargo calls as the C compiler, linker, archiver and pkg-config for
    /// `arch`. Each runs z3d, which calls Zig with the right settings (see `wrap`).
    fn write_scripts(&self, arch: &Arch) -> Result<PathBuf> {
        let z3d = std::env::current_exe().map_err(|e| format!("Couldn't find z3d itself: {e}"))?;
        let dir = self.root.join("bin").join(arch.id);
        fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        let zig_target = format!("{}.{}", arch.zig_target, self.pins.glibc);
        let libraries = self.libraries(arch);
        let scripts = [
            ("cc", format!("__zig cc {zig_target}")),
            ("c++", format!("__zig c++ {zig_target}")),
            ("ar", format!("__zig ar {zig_target}")),
            ("pkg-config", format!("__pkg-config {}", quote(&libraries.to_string_lossy()))),
        ];
        for (name, args) in scripts {
            if cfg!(windows) {
                let text = format!("@\"{}\" {args} %*\r\n", z3d.display());
                fs::write(dir.join(format!("{name}.cmd")), text)
            } else {
                let text = format!("#!/bin/sh\nexec {} {args} \"$@\"\n", quote(&z3d.to_string_lossy()));
                fs::write(dir.join(name), text).and_then(|()| make_executable(&dir.join(name)))
            }
            .map_err(|e| format!("Couldn't write the {name} script: {e}"))?;
        }
        Ok(dir)
    }

    /// Environment for Cargo when building for `arch`. Every game gets the same values, so
    /// builds share their compiled engine.
    pub fn cargo_env(&self, arch: &Arch) -> Result<Vec<(String, String)>> {
        let scripts = self.write_scripts(arch)?;
        let script = |name: &str| {
            let file = if cfg!(windows) { format!("{name}.cmd") } else { name.to_string() };
            scripts.join(file).to_string_lossy().into_owned()
        };
        let zig = self.zig().ok_or("Zig isn't available for this computer.")?;
        let target_upper = arch.triple.to_uppercase().replace('-', "_");
        let target_lower = arch.triple.replace('-', "_");
        Ok(vec![
            (format!("CARGO_TARGET_{target_upper}_LINKER"), script("cc")),
            (format!("CC_{target_lower}"), script("cc")),
            (format!("CXX_{target_lower}"), script("c++")),
            (format!("AR_{target_lower}"), script("ar")),
            (format!("PKG_CONFIG_{target_lower}"), script("pkg-config")),
            (format!("PKG_CONFIG_ALLOW_CROSS_{target_lower}"), "1".to_string()),
            (crate::linux::wrap::ZIG_VAR.to_string(), zig.to_string_lossy().into_owned()),
            ("ZIG_GLOBAL_CACHE_DIR".to_string(), self.root.join("zig-cache").to_string_lossy().into_owned()),
        ])
    }
}

/// Downloads a Debian package, from the archive if Debian has retired the release.
fn fetch_debian(package: &crate::toolchain::DebianPackage, downloads: &Path, json: bool) -> Result<PathBuf> {
    let name = package.path.rsplit('/').next().unwrap_or(&package.path).to_string();
    let mut last_error = String::new();
    for mirror in [DEBIAN, DEBIAN_ARCHIVE] {
        let download: Download = package.download(mirror);
        match download::fetch(&download, downloads, &name, json) {
            Ok(path) => return Ok(path),
            Err(e) => last_error = e,
        }
    }
    Err(last_error)
}

fn quote(text: &str) -> String {
    if cfg!(windows) {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

fn say(json: bool, message: &str) {
    if !json {
        eprintln!("{message}");
    }
}
