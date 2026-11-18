//! z3d's own private Rust, in `~/.z3d/rust`: rustup and the engine's pinned Rust version,
//! installed the first time a game is built, with targets added as platforms need them.
//! It never uses or changes any other Rust on the computer.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::download::{self, z3d_home};
use crate::engine::{Engine, Result};
use crate::toolchain::Toolchain;

pub struct PrivateRust {
    /// `~/.z3d/rust`.
    pub home: PathBuf,
    /// The engine's pinned Rust version, such as `1.100.0`.
    pub version: String,
    toolchain: Toolchain,
}

impl PrivateRust {
    pub fn new(engine: &Engine) -> Result<Self> {
        let toolchain = Toolchain::load(engine)?;
        Ok(PrivateRust { home: z3d_home()?.join("rust"), version: toolchain.rust.version.clone(), toolchain })
    }

    fn rustup_home(&self) -> PathBuf {
        self.home.join("rustup")
    }

    fn cargo_home(&self) -> PathBuf {
        self.home.join("cargo")
    }

    pub fn rustup(&self) -> PathBuf {
        self.cargo_home().join("bin").join(if cfg!(windows) { "rustup.exe" } else { "rustup" })
    }

    /// The installed toolchain's folder (`toolchains/<version>-<computer>`), if installed.
    pub fn sysroot(&self) -> Option<PathBuf> {
        let prefix = format!("{}-", self.version);
        fs::read_dir(self.rustup_home().join("toolchains"))
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix)))
    }

    /// The computer the toolchain runs on, such as `aarch64-apple-darwin`.
    pub fn host(&self) -> Option<String> {
        let name = self.sysroot()?.file_name()?.to_string_lossy().into_owned();
        name.strip_prefix(&format!("{}-", self.version)).map(str::to_string)
    }

    pub fn installed(&self) -> bool {
        self.rustup().is_file() && self.sysroot().is_some_and(|s| s.join("bin").is_dir())
    }

    pub fn target_installed(&self, triple: &str) -> bool {
        self.sysroot().is_some_and(|s| s.join("lib/rustlib").join(triple).join("lib").is_dir())
    }

    /// Settings that point rustup and Cargo at z3d's own Rust.
    pub fn env(&self) -> Vec<(String, String)> {
        vec![
            ("RUSTUP_HOME".into(), self.rustup_home().to_string_lossy().into_owned()),
            ("CARGO_HOME".into(), self.cargo_home().to_string_lossy().into_owned()),
        ]
    }

    /// Runs `tool` (cargo, rustc) from the pinned Rust version. Settings from another Rust
    /// setup that would change which Rust runs are removed.
    pub fn command(&self, tool: &str) -> Command {
        let mut command = Command::new(self.rustup());
        command.args(["run", &self.version, tool]).envs(self.env()).env_remove("RUSTUP_TOOLCHAIN");
        command
    }

    /// Installs rustup and the pinned Rust version if they're missing.
    pub fn ensure(&self, json: bool) -> Result<()> {
        if self.installed() {
            return Ok(());
        }
        let _lock = download::lock(&self.home, json)?;
        if self.installed() {
            return Ok(());
        }
        if !self.rustup().is_file() {
            let rustup_init = self
                .toolchain
                .rustup
                .download()
                .ok_or("z3d can't install Rust on this kind of computer yet.")?;
            say(json, &format!("Installing Rust {} for z3d (once) into {}", self.version, self.home.display()));
            let downloads = self.home.join("downloads");
            let installer = download::fetch(&rustup_init, &downloads, "rustup", json)?;
            make_executable(&installer)?;
            let output = Command::new(&installer)
                .args(["-y", "--no-modify-path", "--default-toolchain", "none", "--profile", "minimal"])
                .envs(self.env())
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("Couldn't run rustup's installer: {e}"))?;
            if !output.status.success() {
                return Err(format!("rustup's installer failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
            }
            let _ = fs::remove_dir_all(&downloads);
        }
        say(json, &format!("Rust {}", self.version));
        self.rustup_command(&["toolchain", "install", &self.version, "--profile", "minimal", "--no-self-update"])?;
        if self.installed() {
            Ok(())
        } else {
            Err(format!("Rust {} didn't install in {}.", self.version, self.home.display()))
        }
    }

    /// Installs Rust (if needed) and the targets `triples`.
    pub fn ensure_targets(&self, triples: &[&str], json: bool) -> Result<()> {
        self.ensure(json)?;
        let missing: Vec<&str> = triples.iter().copied().filter(|t| !self.target_installed(t)).collect();
        if missing.is_empty() {
            return Ok(());
        }
        let _lock = download::lock(&self.home, json)?;
        let missing: Vec<&str> = missing.into_iter().filter(|t| !self.target_installed(t)).collect();
        if missing.is_empty() {
            return Ok(());
        }
        say(json, &format!("Rust target{} {}", if missing.len() == 1 { "" } else { "s" }, missing.join(", ")));
        let mut args = vec!["target", "add", "--toolchain", &self.version];
        args.extend(missing);
        self.rustup_command(&args)
    }

    fn rustup_command(&self, args: &[&str]) -> Result<()> {
        let output = Command::new(self.rustup())
            .args(args)
            .envs(self.env())
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Couldn't run rustup: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!("rustup {} failed: {}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim()))
        }
    }

    /// Rust versions installed besides the pinned one, for `z3d toolchain clean`.
    pub fn other_versions(&self) -> Vec<PathBuf> {
        let prefix = format!("{}-", self.version);
        fs::read_dir(self.rustup_home().join("toolchains"))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.file_name().is_some_and(|n| !n.to_string_lossy().starts_with(&prefix)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Removes another installed Rust version.
    pub fn remove_version(&self, sysroot: &Path) -> Result<()> {
        let name = sysroot.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.rustup_command(&["toolchain", "uninstall", &name])
    }
}

fn say(json: bool, message: &str) {
    if !json {
        eprintln!("{message}");
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|e| format!("Couldn't make {} runnable: {e}", path.display()))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}
