//! `z3d build --target linux`: a Linux game, as a folder with the program and its
//! assets, and a `.tar.gz` of it ready to upload.
//!
//! ```text
//! dist/linux/<x64|arm64>/<Name>/<program>    the game
//! dist/linux/<x64|arm64>/<Name>/assets/      the game's assets (the engine looks here)
//! dist/linux/<x64|arm64>/<Name>/icon.png     the game's icon, when it has one
//! dist/linux/<x64|arm64>/<Name>-linux-<arch>.tar.gz
//! ```
//!
//! Games are built against an older glibc (2.31, set in the engine's `toolchain.toml`) (Debian 11, Ubuntu 20.04, Steam Runtime 3), so
//! they run on practically every Linux system and on the Steam Deck. Wayland, X11 and
//! Vulkan are loaded when the game starts, so the program only needs the C library, ALSA
//! (audio) and udev (devices) to be installed, which every desktop Linux has.

pub mod tools;
pub mod wrap;

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::engine::{Engine, Project, Result};
use crate::export::{AppInfo, ArchChoice, OptimisationFlags, copy_dir, copy_file, release_profile, size_on_disk};
use crate::run::{self, BuildProfile, emit};
use tools::{ARM64, Arch, LinuxTools, X64};

fn archs(choice: ArchChoice) -> Vec<&'static Arch> {
    match choice {
        ArchChoice::X64 => vec![&X64],
        ArchChoice::Arm64 => vec![&ARM64],
        ArchChoice::Both => vec![&X64, &ARM64],
    }
}

/// `z3d setup linux`: installs the Linux build tools now.
pub fn setup(json: bool) -> Result<u8> {
    let engine = Engine::locate()?;
    let tools = LinuxTools::locate(&engine)?;
    tools.install(&[&X64, &ARM64], json)?;
    if json {
        emit(json!({ "event": "setup_finished", "target": "linux", "path": tools.root }));
    } else {
        eprintln!("Ready to build games for Linux.");
    }
    Ok(0)
}

pub fn export(arch: Option<ArchChoice>, flags: OptimisationFlags, json: bool) -> Result<u8> {
    let archs = archs(arch.unwrap_or(ArchChoice::X64));
    let (project, engine) = run::prepare(json)?;
    let info = AppInfo::read(&project)?;
    let tools = LinuxTools::locate(&engine)?;
    tools.install(&archs, json)?;
    let optimisations = flags.resolve(release_profile(&project)?.as_ref());
    if !json {
        eprintln!("Optimisations: {}", optimisations.summary());
    }
    let name = info.display_name.replace(['/', '\0'], "-");

    for arch in archs {
        if !json {
            eprintln!("Building {} for {}...", info.display_name, arch.label);
        }
        let profile = BuildProfile {
            release: true,
            target: Some(arch.triple.to_string()),
            extra_args: flags.cargo_args(),
            env: tools.cargo_env(arch)?,
            shared_library: false,
            final_args: Vec::new(),
            trim_reflection: true,
        };
        let outcome = run::build(&project, &engine, &profile, json)?;
        run::report_build(&outcome, json);
        if !outcome.success {
            return Ok(1);
        }
        let program = outcome
            .executable
            .ok_or_else(|| format!("The build finished, but Cargo didn't report a program for {}.", project.name))?;
        let arch_dir = project.dir.join("dist/linux").join(arch.id);
        let folder = package(&project, &info, &name, &program, &arch_dir)?;
        let archive = arch_dir.join(format!("{name}-linux-{}.tar.gz", arch.id));
        tar_folder(&folder, &archive)?;
        let size = size_on_disk(&folder);
        let archive_size = size_on_disk(&archive);
        if json {
            emit(json!({
                "event": "export_finished",
                "target": "linux",
                "arch": arch.id,
                "folder": folder,
                "program": folder.join(&info.executable),
                "archive": archive,
                "size_bytes": size,
                "archive_bytes": archive_size,
                "glibc": tools.pins.glibc,
                "optimisations": optimisations.to_json(),
            }));
        } else {
            eprintln!(
                "Built {} ({:.1} MB; .tar.gz {:.1} MB)",
                folder.display(),
                size as f64 / 1_048_576.0,
                archive_size as f64 / 1_048_576.0
            );
        }
    }
    Ok(0)
}

/// Puts the program, the assets and the icon in `<arch_dir>/<name>/`, replacing an
/// earlier build.
fn package(project: &Project, info: &AppInfo, name: &str, program: &Path, arch_dir: &Path) -> Result<PathBuf> {
    let folder = arch_dir.join(name);
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(|e| format!("Couldn't replace {}: {e}", folder.display()))?;
    }
    fs::create_dir_all(&folder).map_err(|e| format!("Couldn't create {}: {e}", folder.display()))?;
    let installed = folder.join(&info.executable);
    copy_file(program, &installed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&installed, fs::Permissions::from_mode(0o755));
    }
    let assets = project.dir.join("assets");
    if assets.is_dir() {
        copy_dir(&assets, &folder.join("assets"))?;
    }
    let icon = project.dir.join(crate::export::ios::ICON_FILE);
    if icon.is_file() {
        copy_file(&icon, &folder.join("icon.png"))?;
    }
    Ok(folder)
}

/// Packs `folder` (the folder itself, so unpacking gives `<Name>/...`), keeping the
/// program's permission to run.
fn tar_folder(folder: &Path, archive: &Path) -> Result<()> {
    let file = File::create(archive).map_err(|e| format!("Couldn't create {}: {e}", archive.display()))?;
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::best());
    let mut tar = tar::Builder::new(encoder);
    tar.mode(tar::HeaderMode::Deterministic);
    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    tar.append_dir_all(&name, folder).map_err(|e| format!("Couldn't write {}: {e}", archive.display()))?;
    tar.into_inner()
        .and_then(|encoder| encoder.finish())
        .map(|_| ())
        .map_err(|e| format!("Couldn't finish {}: {e}", archive.display()))
}
