//! What every build needs on the computer z3d runs on, besides z3d's own Rust: a linker,
//! and the libraries the game's program (and Cargo's build scripts) link against. z3d sets
//! up only this computer's kit, the first time anything is built; other platforms' tools
//! come the first time a game is built for them.
//!
//! - **macOS**: Apple's command-line tools (or Xcode). Only Apple hands them out, so z3d
//!   starts Apple's installer and a person clicks Install.
//! - **Windows**: the kit z3d uses to build Windows games on any computer: Rust's own
//!   linker and Microsoft's libraries (through xwin). No Visual Studio needed.
//! - **Linux**: the kit z3d uses to build Linux games on any computer: Zig and Debian 11's
//!   audio and device libraries. No system packages needed.

use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::engine::{Engine, Result};
use crate::linux::tools::{self as linux, LinuxTools};
use crate::run::emit;
use crate::windows::tools::{self as windows, WindowsTools};

/// One piece of this computer's kit, for reports.
pub struct Piece {
    pub name: String,
    pub installed: bool,
}

/// This computer's operating system, as people call it.
pub fn name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        std::env::consts::OS
    }
}

fn windows_arch() -> Result<&'static windows::Arch> {
    match std::env::consts::ARCH {
        "x86_64" => Ok(&windows::X64),
        "aarch64" => Ok(&windows::ARM64),
        other => Err(format!("z3d can't build games on {other} Windows PCs yet.")),
    }
}

fn linux_arch() -> Result<&'static linux::Arch> {
    match std::env::consts::ARCH {
        "x86_64" => Ok(&linux::X64),
        "aarch64" => Ok(&linux::ARM64),
        other => Err(format!("z3d can't build games on {other} Linux PCs yet.")),
    }
}

/// What this computer's kit is made of, and whether each piece is installed.
pub fn pieces(engine: &Engine) -> Result<Vec<Piece>> {
    if cfg!(target_os = "macos") {
        return Ok(vec![Piece { name: "Apple's command-line tools".into(), installed: apple::installed() }]);
    }
    if cfg!(windows) {
        let pieces = WindowsTools::locate(engine)?.pieces(&[windows_arch()?]);
        return Ok(pieces.into_iter().map(|p| Piece { name: p.name, installed: p.installed }).collect());
    }
    if cfg!(target_os = "linux") {
        let pieces = LinuxTools::locate(engine)?.pieces(&[linux_arch()?]);
        return Ok(pieces.into_iter().map(|p| Piece { name: p.name, installed: p.installed }).collect());
    }
    Ok(Vec::new())
}

/// Installs this computer's kit if anything is missing. On Windows, Microsoft's license is
/// shown to accept, unless `accept_license` says a person already agreed.
pub fn ensure(engine: &Engine, accept_license: bool, json: bool) -> Result<()> {
    if cfg!(target_os = "macos") {
        return apple::ensure(json);
    }
    if cfg!(windows) {
        return WindowsTools::locate(engine)?.install(engine, &[windows_arch()?], accept_license, json);
    }
    if cfg!(target_os = "linux") {
        return LinuxTools::locate(engine)?.install(&[linux_arch()?], json);
    }
    Ok(())
}

/// Settings for Cargo that every build on this computer needs, whatever it's for: which
/// linker builds this computer's programs, and where its libraries are.
pub fn cargo_env(engine: &Engine) -> Result<Vec<(String, String)>> {
    if cfg!(windows) {
        return WindowsTools::locate(engine)?.this_computer_env(windows_arch()?);
    }
    if cfg!(target_os = "linux") {
        return LinuxTools::locate(engine)?.cargo_env(linux_arch()?);
    }
    Ok(Vec::new())
}

/// `z3d setup` with no platform: z3d's own Rust, this computer's kit and the shared build
/// cache, ready for the first build. Run by z3d's installer.
pub fn setup(accept_license: bool, json: bool) -> Result<u8> {
    let engine = Engine::locate()?;
    crate::rust::PrivateRust::new(&engine)?.ensure(json)?;
    ensure(&engine, accept_license, json)?;
    crate::cache::BuildCache::locate(&engine)?.install(json)?;
    if json {
        emit(json!({ "event": "setup_finished", "target": "this_computer", "os": name() }));
    } else {
        eprintln!("Ready to build games on this computer ({}).", name());
    }
    Ok(0)
}

/// Apple's command-line tools: the compiler and linker every Mac build uses.
pub mod apple {
    use super::*;

    /// How long z3d waits for a person to finish Apple's installer.
    const WAIT: Duration = Duration::from_secs(60 * 60);

    /// The active Apple developer folder, if Xcode or its command-line tools are installed.
    pub fn developer_dir() -> Option<PathBuf> {
        let output = Command::new("xcode-select").arg("-p").stderr(Stdio::null()).output().ok()?;
        if !output.status.success() {
            return None;
        }
        let dir = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        dir.join("usr/bin").is_dir().then_some(dir)
    }

    pub fn installed() -> bool {
        developer_dir().is_some()
    }

    pub fn ensure(json: bool) -> Result<()> {
        if let Some(dir) = developer_dir() {
            return license_accepted(&dir);
        }
        // Opens Apple's own window, which downloads and installs the tools.
        let _ = Command::new("xcode-select").arg("--install").stdout(Stdio::null()).stderr(Stdio::null()).status();
        let message = "Building games on a Mac needs Apple's command-line tools, which only Apple can install. \
                       macOS is showing a window for them: click Install and agree to Apple's license.";
        if json || !io::stdin().is_terminal() {
            if json {
                emit(json!({ "event": "needs_person", "what": "apple_command_line_tools", "message": message }));
            }
            return Err(format!("{message} Once they're installed, run this again."));
        }
        eprintln!("{message}\nz3d carries on when they're installed (usually a few minutes)...");
        let start = Instant::now();
        while start.elapsed() < WAIT {
            thread::sleep(Duration::from_secs(3));
            if let Some(dir) = developer_dir() {
                eprintln!("Apple's command-line tools are installed.");
                return license_accepted(&dir);
            }
        }
        Err("Apple's command-line tools still aren't installed. Install them with `xcode-select --install`, \
             then run this again."
            .into())
    }

    /// A full Xcode refuses to run its compiler until its license is accepted, which needs
    /// an administrator's password, so a person has to do it.
    fn license_accepted(dir: &std::path::Path) -> Result<()> {
        if !dir.to_string_lossy().contains(".app/Contents/Developer") {
            return Ok(());
        }
        let Ok(output) = Command::new("xcrun").args(["clang", "--version"]).stdin(Stdio::null()).output() else {
            return Ok(());
        };
        if !output.status.success() && String::from_utf8_lossy(&output.stderr).contains("license") {
            return Err("Xcode's license hasn't been accepted yet. Accept it once with \
                        `sudo xcodebuild -license accept` (it asks for your password), then run this again."
                .into());
        }
        Ok(())
    }
}
