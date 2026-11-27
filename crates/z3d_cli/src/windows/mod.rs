//! `z3d build --target windows`: a Windows game, as a folder with the program and its
//! assets, and a zip of it ready to upload.
//!
//! ```text
//! dist/windows/<x64|arm64>/<Name>/<Name>.exe        the game, with its icon and version
//! dist/windows/<x64|arm64>/<Name>/assets/           the game's assets (the engine looks here)
//! dist/windows/<x64|arm64>/<Name>-windows-<arch>.zip
//! ```
//!
//! The program opens no console window. On a Mac or Linux PC it's cross-compiled (see
//! [`tools`]).

pub mod resources;
pub mod tools;

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::engine::{Project, Result};
use crate::export::{AppInfo, ArchChoice, OptimisationFlags, copy_dir, copy_file, release_profile, size_on_disk};
use crate::run::{self, BuildProfile, emit};
use tools::{ARM64, Arch, WindowsTools, X64};

/// The Windows processor families for an `--arch` choice.
fn archs(choice: ArchChoice) -> Vec<&'static Arch> {
    match choice {
        ArchChoice::X64 => vec![&X64],
        ArchChoice::Arm64 => vec![&ARM64],
        ArchChoice::Both => vec![&X64, &ARM64],
    }
}

/// `z3d setup windows`: installs the Windows build tools now.
pub fn setup(accept_license: bool, json: bool) -> Result<u8> {
    let engine = crate::engine::Engine::locate()?;
    let tools = WindowsTools::locate(&engine)?;
    tools.install(&engine, &[&X64, &ARM64], accept_license, json)?;
    if json {
        emit(json!({ "event": "setup_finished", "target": "windows", "path": tools.root }));
    } else {
        eprintln!("Ready to build games for Windows.");
    }
    Ok(0)
}

pub fn export(arch: Option<ArchChoice>, flags: OptimisationFlags, json: bool) -> Result<u8> {
    let archs = archs(arch.unwrap_or(ArchChoice::X64));
    let (project, engine) = run::prepare(json)?;
    let info = AppInfo::read(&project)?;
    let tools = WindowsTools::locate(&engine)?;
    tools.install(&engine, &archs, false, json)?;
    let optimisations = flags.resolve(release_profile(&project)?.as_ref());
    if !json {
        eprintln!("Optimisations: {}", optimisations.summary());
    }
    let icon = project.dir.join(crate::export::ios::ICON_FILE);
    let icon = icon.is_file().then_some(icon);
    if icon.is_none() && !json {
        eprintln!("No app icon yet: add a 1024×1024 {} to the project folder for one.", crate::export::ios::ICON_FILE);
    }
    let name = resources::exe_name(&info);

    for arch in archs {
        if !json {
            eprintln!("Building {} for {}...", info.display_name, arch.label);
        }
        let res = project.dir.join("target/z3d/windows").join(arch.id).join("resources.res");
        fs::create_dir_all(res.parent().expect("has a parent")).map_err(|e| format!("Couldn't create {}: {e}", res.display()))?;
        fs::write(&res, resources::resource_file(&info, icon.as_deref())?)
            .map_err(|e| format!("Couldn't write {}: {e}", res.display()))?;
        let profile = BuildProfile {
            release: true,
            target: Some(arch.triple.to_string()),
            extra_args: flags.cargo_args(),
            env: [tools.cargo_env(arch)?, tools.c_env(&engine, arch, json)?].concat(),
            shared_library: false,
            // A game opens its own window: no console window behind it. Rust's usual
            // `main` stays the starting point.
            final_args: vec![
                "-Clink-arg=/SUBSYSTEM:WINDOWS".into(),
                "-Clink-arg=/ENTRY:mainCRTStartup".into(),
                format!("-Clink-arg={}", res.display()),
            ],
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
        let arch_dir = project.dir.join("dist/windows").join(arch.id);
        let folder = package(&project, &name, &program, &arch_dir)?;
        // A PhysX game takes NVIDIA's GPU library along, so physics runs on players' NVIDIA
        // graphics cards (x64 only; without the library the game runs PhysX on the CPU).
        if arch.id == X64.id && crate::settings::Settings::read(&project).is_ok_and(|settings| crate::physics::wants_physx_gpu(&settings)) {
            match crate::physics::physx_gpu_library() {
                Some(library) => {
                    copy_file(&library, &folder.join(crate::physics::PHYSX_GPU_LIBRARY))?;
                    if !json {
                        eprintln!("Included {} (physics on NVIDIA graphics cards).", crate::physics::PHYSX_GPU_LIBRARY);
                    }
                }
                None if !json => eprintln!(
                    "{} isn't on this computer, so this game runs PhysX on the CPU on every PC.",
                    crate::physics::PHYSX_GPU_LIBRARY
                ),
                None => {}
            }
        }
        let zip = arch_dir.join(format!("{name}-windows-{}.zip", arch.id));
        zip_folder(&folder, &zip)?;
        let size = size_on_disk(&folder);
        let zip_size = size_on_disk(&zip);
        if json {
            emit(json!({
                "event": "export_finished",
                "target": "windows",
                "arch": arch.id,
                "folder": folder,
                "exe": folder.join(format!("{name}.exe")),
                "zip": zip,
                "size_bytes": size,
                "zip_bytes": zip_size,
                "optimisations": optimisations.to_json(),
            }));
        } else {
            eprintln!(
                "Built {} ({:.1} MB; zip {:.1} MB)",
                folder.display(),
                size as f64 / 1_048_576.0,
                zip_size as f64 / 1_048_576.0
            );
        }
    }
    if !json {
        eprintln!(
            "Not signed yet: the first time it runs, Windows shows \"Windows protected your PC\" until a code \
             signing certificate is set up (More info > Run anyway)."
        );
    }
    Ok(0)
}

/// Puts the program and the assets in `<arch_dir>/<name>/`, replacing an earlier build.
fn package(project: &Project, name: &str, program: &Path, arch_dir: &Path) -> Result<PathBuf> {
    let folder = arch_dir.join(name);
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(|e| format!("Couldn't replace {}: {e}", folder.display()))?;
    }
    fs::create_dir_all(&folder).map_err(|e| format!("Couldn't create {}: {e}", folder.display()))?;
    copy_file(program, &folder.join(format!("{name}.exe")))?;
    let assets = project.dir.join("assets");
    if assets.is_dir() {
        copy_dir(&assets, &folder.join("assets"))?;
    }
    Ok(folder)
}

/// Zips `folder` (the folder itself, so unzipping gives `<Name>/...`).
fn zip_folder(folder: &Path, zip_path: &Path) -> Result<()> {
    let file = File::create(zip_path).map_err(|e| format!("Couldn't create {}: {e}", zip_path.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let base = folder.parent().unwrap_or(folder);
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| format!("Couldn't read {}: {e}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for path in entries {
            let name = path.strip_prefix(base).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                zip.add_directory(format!("{name}/"), options).map_err(|e| format!("Couldn't write the zip: {e}"))?;
                pending.push(path);
            } else {
                zip.start_file(name, options).map_err(|e| format!("Couldn't write the zip: {e}"))?;
                let mut source = File::open(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
                io::copy(&mut source, &mut zip).map_err(|e| format!("Couldn't write the zip: {e}"))?;
            }
        }
    }
    zip.finish().map_err(|e| format!("Couldn't finish the zip: {e}"))?.flush().ok();
    Ok(())
}
