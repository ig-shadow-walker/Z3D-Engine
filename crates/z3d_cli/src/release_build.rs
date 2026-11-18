//! `z3d release`: makes a complete release in one folder, on a Mac, for a person to upload
//! to GitHub (see release.rs for what a release holds). Not shown in z3d's help: it's for
//! whoever releases z3d, from the engine's checkout.
//!
//! 1. Packs the engine and its Bevy fork into the engine bundle.
//! 2. Builds `z3d` for every computer it runs on, with the bundle's checksum built in, so
//!    each z3d downloads exactly the engine released with it. Everything is built on this
//!    Mac with the tools z3d already installs for games: Apple's for Macs, Zig for Linux,
//!    and Rust's linker with Microsoft's libraries (through xwin) for Windows. z3d's own C
//!    code (the `ring` crypto library its downloads use) is compiled by Apple's clang
//!    against Microsoft's headers for Windows.
//! 3. Adds the installers, `z3d-version.txt` and `SHA256SUMS`, then prints the commands
//!    that publish it. It uploads nothing itself.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::json;

use crate::download::z3d_home;
use crate::engine::{Engine, Result};
use crate::linux::tools::{self as linux, LinuxTools};
use crate::release::{REPOSITORY, engine_archive, program_archive};
use crate::run::{cargo_command, emit, ensure_rust_targets};
use crate::windows::tools::{self as windows, WindowsTools};

/// Every computer z3d is released for, with its Rust target.
pub const COMPUTERS: [(&str, &str); 6] = [
    ("macos-aarch64", "aarch64-apple-darwin"),
    ("macos-x86_64", "x86_64-apple-darwin"),
    ("windows-x86_64", "x86_64-pc-windows-msvc"),
    ("windows-aarch64", "aarch64-pc-windows-msvc"),
    ("linux-x86_64", "x86_64-unknown-linux-gnu"),
    ("linux-aarch64", "aarch64-unknown-linux-gnu"),
];

pub struct Options {
    pub output: Option<PathBuf>,
    /// Only these computers (for trying the release builds out); empty means all.
    pub only: Vec<String>,
    pub allow_uncommitted: bool,
    pub json: bool,
}

pub fn build(options: &Options) -> Result<u8> {
    let json = options.json;
    if !cfg!(target_os = "macos") {
        return Err("Releases are made on a Mac: only a Mac can build z3d for Macs.".into());
    }
    let engine = Engine::find()?;
    if crate::bundle::is_bundle(&engine) {
        return Err("Releases are made from the engine's Git checkout, not an installed engine.".into());
    }
    let uncommitted: Vec<String> = [&engine.root, &engine.bevy_fork]
        .into_iter()
        .filter(|dir| has_uncommitted_changes(dir))
        .map(|dir| dir.display().to_string())
        .collect();
    if !uncommitted.is_empty() && !options.allow_uncommitted {
        return Err(format!(
            "These checkouts have changes that aren't committed: {}. Commit them first, so the release matches \
             its Git commits (or pass --allow-uncommitted to try a release out).",
            uncommitted.join(", ")
        ));
    }
    let computers: Vec<(&str, &str)> = COMPUTERS
        .iter()
        .copied()
        .filter(|(computer, _)| options.only.is_empty() || options.only.iter().any(|o| o == computer))
        .collect();
    if computers.is_empty() {
        let known: Vec<&str> = COMPUTERS.iter().map(|(c, _)| *c).collect();
        return Err(format!("--only names no computer z3d is released for ({}).", known.join(", ")));
    }

    let version = engine.version.clone();
    let output = options.output.clone().unwrap_or_else(|| engine.root.join("target/releases").join(format!("v{version}")));
    let _ = fs::remove_dir_all(&output);
    fs::create_dir_all(&output).map_err(|e| format!("Couldn't create {}: {e}", output.display()))?;

    say(json, &format!("Packing the engine {version}..."));
    let packed = crate::bundle::pack_bundle(&engine, Some(output.clone()))?;
    let _ = fs::remove_file(output.join(format!("{}.sha256", engine_archive(&version))));

    for (computer, triple) in &computers {
        say(json, &format!("Building z3d {version} for {computer}..."));
        let program = build_program(&engine, triple, &packed.sha256, json)?;
        archive_program(&program, &output.join(program_archive(computer)))?;
    }

    for installer in ["install.sh", "install.ps1"] {
        let source = engine.root.join("installer").join(installer);
        fs::copy(&source, output.join(installer)).map_err(|e| format!("Couldn't copy {}: {e}", source.display()))?;
    }
    fs::write(output.join("z3d-version.txt"), format!("{version}\n")).map_err(|e| format!("Couldn't write z3d-version.txt: {e}"))?;
    let sums = write_checksums(&output)?;

    let tested = check_programs_run(&output, &computers);
    if json {
        emit(json!({ "event": "release_ready", "version": version, "folder": output, "files": sums, "ran": tested }));
    } else {
        eprintln!("\nRelease v{version} is ready in {}:", output.display());
        for (name, size) in &sums {
            eprintln!("  {name:<28} {:>6.1} MB", *size as f64 / 1_048_576.0);
        }
        if !tested.is_empty() {
            eprintln!("Started on this Mac: {}.", tested.join(", "));
        }
        eprintln!("\nTo publish it, tag the engine's commit and upload the folder:");
        eprintln!("  git tag v{version} && git push origin v{version}");
        eprintln!("  gh release create v{version} --repo {REPOSITORY} --title \"z3d {version}\" {}/*", output.display());
    }
    Ok(0)
}

fn say(json: bool, message: &str) {
    if !json {
        eprintln!("{message}");
    }
}

fn has_uncommitted_changes(dir: &Path) -> bool {
    Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(dir)
        .output()
        .is_ok_and(|o| !o.status.success() || !o.stdout.is_empty())
}

/// Builds `z3d` for `triple` and returns the program's path.
fn build_program(engine: &Engine, triple: &str, engine_sha256: &str, json: bool) -> Result<PathBuf> {
    ensure_rust_targets(engine, &[triple], json)?;
    let mut command = cargo_command(engine, json)?;
    command
        .args(["build", "--release", "-p", "z3d_cli", "--target", triple])
        // A smaller program, and the engine checksum built in (see release.rs).
        .args(["--config", "profile.release.strip=\"symbols\"", "--config", "profile.release.lto=\"thin\""])
        .env("Z3D_ENGINE_SHA256", engine_sha256)
        .envs(platform_env(engine, triple, json)?)
        .current_dir(&engine.root)
        .stdin(Stdio::null());
    if json {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let status = command.status().map_err(|e| format!("Couldn't start Cargo: {e}"))?;
    if !status.success() {
        return Err(format!("Building z3d for {triple} failed."));
    }
    let name = if triple.contains("windows") { "z3d.exe" } else { "z3d" };
    let program = engine.root.join("target").join(triple).join("release").join(name);
    if program.is_file() { Ok(program) } else { Err(format!("Cargo didn't produce {}.", program.display())) }
}

/// What building for `triple` on this Mac needs besides Cargo.
fn platform_env(engine: &Engine, triple: &str, json: bool) -> Result<Vec<(String, String)>> {
    if triple.ends_with("apple-darwin") {
        return Ok(Vec::new());
    }
    if let Some(arch) = [&linux::X64, &linux::ARM64].into_iter().find(|a| a.triple == triple) {
        let tools = LinuxTools::locate(engine)?;
        tools.install(&[arch], json)?;
        return tools.cargo_env(arch);
    }
    let arch = [&windows::X64, &windows::ARM64]
        .into_iter()
        .find(|a| a.triple == triple)
        .ok_or_else(|| format!("z3d isn't released for {triple}."))?;
    let tools = WindowsTools::locate(engine)?;
    tools.install(engine, &[arch], false, json)?;
    let mut env = tools.cargo_env(arch)?;
    // C code (ring) for Windows: Apple's clang, Microsoft's headers, and Zig's `lib` to
    // make the library archive.
    let linux_tools = LinuxTools::locate(engine)?;
    linux_tools.install(&[], json)?;
    let zig = linux_tools.zig().ok_or("Zig isn't available on this Mac.")?;
    let lib_script = z3d_home()?.join("windows/bin/lib");
    fs::create_dir_all(lib_script.parent().unwrap_or(Path::new(".")))
        .map_err(|e| format!("Couldn't create {}: {e}", lib_script.display()))?;
    fs::write(&lib_script, format!("#!/bin/sh\nexec '{}' lib \"$@\"\n", zig.display()))
        .map_err(|e| format!("Couldn't write {}: {e}", lib_script.display()))?;
    make_executable(&lib_script)?;
    let sdk = tools.root.join("sdk");
    let includes = ["crt/include", "sdk/include/ucrt", "sdk/include/um", "sdk/include/shared"]
        .iter()
        .map(|dir| format!("-isystem{}", sdk.join(dir).display()))
        .collect::<Vec<_>>()
        .join(" ");
    let lower = triple.replace('-', "_");
    env.push((format!("CC_{lower}"), "clang".to_string()));
    env.push((format!("CFLAGS_{lower}"), includes));
    env.push((format!("AR_{lower}"), lib_script.to_string_lossy().into_owned()));
    Ok(env)
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|e| format!("Couldn't make {} runnable: {e}", path.display()))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<()> {
    Ok(())
}

/// Packs the program alone: `.zip` for Windows, `.tar.gz` (keeping it runnable) otherwise.
fn archive_program(program: &Path, archive: &Path) -> Result<()> {
    let bytes = fs::read(program).map_err(|e| format!("Couldn't read {}: {e}", program.display()))?;
    let name = program.file_name().and_then(|n| n.to_str()).unwrap_or("z3d");
    let file = File::create(archive).map_err(|e| format!("Couldn't create {}: {e}", archive.display()))?;
    let written: io::Result<()> = if archive.extension().is_some_and(|e| e == "zip") {
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o755);
        zip.start_file(name, options)
            .map_err(io::Error::other)
            .and_then(|()| zip.write_all(&bytes))
            .and_then(|()| zip.finish().map(|_| ()).map_err(io::Error::other))
    } else {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::best()));
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        header.set_mtime(0);
        tar.append_data(&mut header, name, bytes.as_slice())
            .and_then(|()| tar.into_inner())
            .and_then(|gz| gz.finish().map(|_| ()))
    };
    written.map_err(|e| format!("Couldn't write {}: {e}", archive.display()))
}

/// Writes `SHA256SUMS` for every file in the release. Returns each file's name and size.
fn write_checksums(output: &Path) -> Result<Vec<(String, u64)>> {
    let mut names: Vec<String> = fs::read_dir(output)
        .map_err(|e| format!("Couldn't read {}: {e}", output.display()))?
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "SHA256SUMS")
        .collect();
    names.sort();
    let mut list = String::new();
    let mut sizes = Vec::new();
    for name in &names {
        let path = output.join(name);
        list.push_str(&format!("{}  {name}\n", crate::bundle::sha256_of(&path)?));
        sizes.push((name.clone(), fs::metadata(&path).map(|m| m.len()).unwrap_or(0)));
    }
    fs::write(output.join("SHA256SUMS"), list).map_err(|e| format!("Couldn't write SHA256SUMS: {e}"))?;
    Ok(sizes)
}

/// Starts the Mac builds (`--version`), Intel ones through Rosetta when it's installed.
/// Returns the computers whose z3d started.
fn check_programs_run(output: &Path, computers: &[(&str, &str)]) -> Vec<String> {
    let mut started = Vec::new();
    for (computer, _) in computers.iter().filter(|(c, _)| c.starts_with("macos")) {
        let unpacked = output.join(format!(".check-{computer}"));
        let archive = output.join(program_archive(computer));
        if crate::download::unpack(&archive, &unpacked).is_err() {
            continue;
        }
        let program = unpacked.join("z3d");
        let mut command = if computer.ends_with("x86_64") && cfg!(target_arch = "aarch64") {
            let mut c = Command::new("arch");
            c.arg("-x86_64").arg(&program);
            c
        } else {
            Command::new(&program)
        };
        if command.arg("--version").output().is_ok_and(|o| o.status.success()) {
            started.push(computer.to_string());
        }
        let _ = fs::remove_dir_all(&unpacked);
    }
    started
}
