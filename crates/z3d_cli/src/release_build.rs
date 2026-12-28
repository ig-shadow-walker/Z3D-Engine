//! `z3d release`: makes a complete release in one folder, on a Mac, for a person to upload
//! to GitHub (see release.rs for what a release holds). Not shown in z3d's help: it's for
//! whoever releases z3d, from the engine's checkout.
//!
//! 1. Checks the official packs against this z3d (`packs::for_release`): they're released apart,
//!    so a new z3d can leave them behind. It says which need work; the release goes on.
//! 2. Packs the engine and its Bevy fork into the engine bundle.
//! 3. Builds `z3d` for every computer it runs on, with the bundle's checksum built in, so
//!    each z3d downloads exactly the engine released with it. Everything is built on this
//!    Mac with the tools z3d already installs for games: Apple's for Macs, Zig for Linux,
//!    and Rust's linker with Microsoft's libraries (through xwin) for Windows. z3d's own C
//!    code (the `ring` crypto library its downloads use) is compiled by Apple's clang
//!    against Microsoft's headers for Windows.
//! 4. Adds the installers, `z3d-version.txt` and `SHA256SUMS`, then prints the commands
//!    that publish it. It uploads nothing itself.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::json;

use crate::engine::{Engine, Result};
use crate::linux::tools::{self as linux, LinuxTools};
use crate::packs::{Standing, State};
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
    // z3d reads its own skills from the skills repository as tagged for its version: the
    // checkout beside the engine's is what gets tagged.
    let skills = engine.root.parent().map(|p| p.join(crate::skill_repo::CHECKOUT)).filter(|d| d.join(".git").exists()).ok_or_else(|| {
        format!(
            "The skills repository ({}) isn't checked out beside the engine. z3d reads its own skills from it, tagged \
             for each release, so a release needs it there.",
            crate::skill_repo::REPOSITORY
        )
    })?;
    let uncommitted: Vec<String> = [&engine.root, &engine.bevy_fork, &skills]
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
    if version != env!("CARGO_PKG_VERSION") {
        return Err(format!(
            "This z3d is {}, built before the engine's checkout became {version}. Release with one built from it: \
             `cargo run -p z3d_cli -- release`.",
            env!("CARGO_PKG_VERSION")
        ));
    }
    let output = options.output.clone().unwrap_or_else(|| engine.root.join("target/releases").join(format!("v{version}")));
    let _ = fs::remove_dir_all(&output);
    fs::create_dir_all(&output).map_err(|e| format!("Couldn't create {}: {e}", output.display()))?;

    // Packs are released apart, from their own repository (`z3d pack publish`). Checked first:
    // it's quicker than the builds, and what it finds is worth knowing before them.
    let packs = crate::packs::for_release(json);
    say_packs(&packs, &version, json);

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
    let skills_tag = format!("z3d-v{version}");
    if json {
        emit(json!({ "event": "release_ready", "version": version, "folder": output, "files": sums, "ran": tested, "skills_tag": skills_tag, "skills_checkout": skills }));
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
        eprintln!("Tag the skills repository too: this z3d reads its own skills from that tag (before it's pushed, from the main branch).");
        eprintln!("  git -C {} tag {skills_tag} && git -C {} push origin {skills_tag}", skills.display(), skills.display());
        if packs.as_ref().map_or(true, |(all, _)| all.iter().any(|p| p.state != State::Ready)) {
            eprintln!();
            say_packs(&packs, &version, json);
            eprintln!("New pack versions can go out before this release: older z3d versions keep taking the ones made for them.");
        }
        eprintln!("\nThen the release itself:");
        eprintln!("  gh release create v{version} --repo {REPOSITORY} --title \"z3d {version}\" {}/*", output.display());
    }
    Ok(0)
}

/// Says how the official packs stand with this z3d.
fn say_packs(packs: &Result<(Vec<Standing>, Option<String>)>, version: &str, json: bool) {
    let (all, unknown) = match packs {
        Ok(found) => found,
        Err(problem) => {
            if json {
                emit(json!({ "event": "packs_for_release", "version": version, "problem": problem }));
            } else {
                eprintln!("The official packs weren't checked with z3d {version}: {problem}");
            }
            return;
        }
    };
    if json {
        emit(json!({ "event": "packs_for_release", "version": version, "packs": all, "catalog_problem": unknown }));
        return;
    }
    eprintln!("The official packs with z3d {version}:");
    for pack in all {
        let state = match pack.state {
            State::Ready => "ready",
            State::NotPublished => "works, but isn't published",
            State::Untested => "works; people on this z3d see a note that it isn't tested with it",
            State::ForNewer => "made for a newer z3d, so not checked",
            State::Broken => "DOESN'T COMPILE",
        };
        eprintln!("  {} {} (for z3d {}): {state}", pack.name, pack.version, pack.z3d);
        for problem in &pack.problems {
            eprintln!("      {problem}");
        }
        if !pack.todo.is_empty() {
            eprintln!("      To do: {}", pack.todo);
        }
    }
    if let Some(problem) = unknown {
        eprintln!("  Which versions are published isn't known: {problem}");
    }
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
    env.extend(tools.c_env(engine, arch, json)?);
    Ok(env)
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
