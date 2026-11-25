//! The engine's tool versions: `toolchain.toml` in the engine folder lists every tool
//! games are built with (Rust, Java, Gradle, the Android SDK pieces, xwin, Zig, Debian's
//! libraries, sccache), with a download and checksum for each kind of computer. z3d installs
//! exactly these, under `~/.z3d`.

use std::collections::BTreeMap;
use std::fs;

use serde::Deserialize;

use crate::download::{Checksum, Download};
use crate::engine::{Engine, Result};

pub const FILE: &str = "toolchain.toml";

#[derive(Deserialize, Debug, Clone)]
pub struct Toolchain {
    pub rust: RustPins,
    pub rustup: Tool,
    pub ios: IosPins,
    pub android: AndroidPins,
    pub windows: WindowsPins,
    pub linux: LinuxPins,
    pub cache: CachePins,
    #[serde(default)]
    pub physics: PhysicsPins,
    #[serde(default)]
    pub input: InputPins,
    #[serde(default)]
    pub navigation: NavigationPins,
}

/// Navigation built from source: Recast and Detour.
#[derive(Deserialize, Debug, Clone, Default)]
pub struct NavigationPins {
    pub recast: Option<Tool>,
}

/// Libraries for game input built from source: SDL's controller code.
#[derive(Deserialize, Debug, Clone, Default)]
pub struct InputPins {
    pub sdl: Option<Tool>,
}

/// Physics engines z3d builds from source, downloaded when a game picks one.
#[derive(Deserialize, Debug, Clone, Default)]
pub struct PhysicsPins {
    pub jolt: Option<Tool>,
    pub physx: Option<Tool>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct CachePins {
    pub sccache: Tool,
}

#[derive(Deserialize, Debug, Clone)]
pub struct RustPins {
    pub version: String,
}

#[derive(Deserialize, Debug, Clone)]
pub struct IosPins {
    pub min_ios: String,
}

#[derive(Deserialize, Debug, Clone)]
pub struct AndroidPins {
    pub compile_sdk: u32,
    pub min_sdk: u32,
    pub build_tools: String,
    pub ndk: String,
    pub android_gradle_plugin: String,
    pub games_activity: String,
    pub appcompat: String,
    pub java: Tool,
    pub cmdline_tools: Tool,
    pub gradle: Tool,
}

#[derive(Deserialize, Debug, Clone)]
pub struct WindowsPins {
    pub xwin: Tool,
}

#[derive(Deserialize, Debug, Clone)]
pub struct LinuxPins {
    pub glibc: String,
    pub zig: Tool,
    /// Debian packages per processor family (`x64`, `arm64`).
    pub libraries: BTreeMap<String, Vec<DebianPackage>>,
}

/// A tool with a download for each kind of computer that runs z3d.
#[derive(Deserialize, Debug, Clone)]
pub struct Tool {
    pub version: String,
    pub downloads: BTreeMap<String, Asset>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Asset {
    pub url: String,
    pub sha256: Option<String>,
    pub sha1: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct DebianPackage {
    /// Under a Debian mirror, such as `pool/main/a/alsa-lib/...deb`.
    pub path: String,
    pub sha256: String,
}

/// This computer, as the version list names it: `macos-aarch64`, `windows-x86_64`, ...
pub fn this_computer() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

impl Asset {
    fn download(&self) -> Option<Download> {
        let checksum = match (&self.sha256, &self.sha1) {
            (Some(hash), _) => Checksum::Sha256(hash.clone()),
            (None, Some(hash)) => Checksum::Sha1(hash.clone()),
            (None, None) => return None,
        };
        Some(Download { url: self.url.clone(), checksum })
    }
}

impl Tool {
    /// The download for this computer (or for any computer), if there is one.
    pub fn download(&self) -> Option<Download> {
        self.downloads.get(&this_computer()).or_else(|| self.downloads.get("any")).and_then(Asset::download)
    }

    /// The tool's archive name without its extension, which is usually the folder it
    /// unpacks to (`zig-aarch64-macos-0.17.1`).
    pub fn archive_stem(&self) -> Option<String> {
        let url = &self.downloads.get(&this_computer()).or_else(|| self.downloads.get("any"))?.url;
        let name = url.rsplit('/').next()?;
        ["tar.xz", "tar.gz", "zip"].iter().find_map(|ext| name.strip_suffix(&format!(".{ext}")).map(str::to_string))
    }
}

impl DebianPackage {
    pub fn download(&self, mirror: &str) -> Download {
        Download { url: format!("{mirror}{}", self.path), checksum: Checksum::Sha256(self.sha256.clone()) }
    }
}

impl Toolchain {
    /// Reads the engine's `toolchain.toml`.
    pub fn load(engine: &Engine) -> Result<Self> {
        let path = engine.root.join(FILE);
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("Couldn't read the engine's tool versions at {}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{} isn't valid: {e}", path.display()))
    }

    pub fn parse(text: &str) -> std::result::Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_file(name: &str) -> String {
        fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(name)).unwrap()
    }

    #[test]
    fn the_engines_list_is_complete() {
        let toolchain = Toolchain::parse(&engine_file(FILE)).unwrap();
        // Every tool has a download, with a checksum, for each computer z3d runs on.
        for computer in ["macos-aarch64", "macos-x86_64", "windows-x86_64", "linux-x86_64"] {
            for (name, tool) in [
                ("rustup", &toolchain.rustup),
                ("java", &toolchain.android.java),
                ("cmdline-tools", &toolchain.android.cmdline_tools),
                ("zig", &toolchain.linux.zig),
                ("sccache", &toolchain.cache.sccache),
            ] {
                let asset = tool.downloads.get(computer).unwrap_or_else(|| panic!("{name} has no download for {computer}"));
                assert!(asset.download().is_some(), "{name} for {computer} has no checksum");
            }
        }
        assert!(toolchain.android.gradle.download().is_some());
        // xwin is downloaded where it's published and built from crates.io on Macs.
        for computer in ["windows-x86_64", "windows-aarch64", "linux-x86_64", "linux-aarch64"] {
            assert!(toolchain.cache.sccache.downloads.get(computer).and_then(Asset::download).is_some(), "sccache for {computer}");
            assert!(toolchain.windows.xwin.downloads.get(computer).and_then(Asset::download).is_some(), "xwin for {computer}");
        }
        assert_eq!(toolchain.linux.libraries.keys().collect::<Vec<_>>(), ["arm64", "x64"]);
    }

    #[test]
    fn rust_matches_the_engines_rust_toolchain_file() {
        let toolchain = Toolchain::parse(&engine_file(FILE)).unwrap();
        let pinned: toml::Table = engine_file("rust-toolchain.toml").parse().unwrap();
        assert_eq!(pinned["toolchain"]["channel"].as_str(), Some(toolchain.rust.version.as_str()));
    }

    #[test]
    fn names_archive_folders() {
        let toolchain = Toolchain::parse(&engine_file(FILE)).unwrap();
        let stem = toolchain.linux.zig.archive_stem().unwrap();
        assert!(stem.starts_with("zig-") && stem.ends_with("-0.17.1"), "{stem}");
    }
}
