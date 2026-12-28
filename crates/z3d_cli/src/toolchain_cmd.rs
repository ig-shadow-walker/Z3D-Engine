//! `z3d toolchain list | update | clean`: the tools z3d keeps in `~/.z3d`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::android::tools::AndroidTools;
use crate::cache::BuildCache;
use crate::download::z3d_home;
use crate::engine::{Engine, Result};
use crate::export::size_on_disk;
use crate::linux::tools::{self as linux, LinuxTools};
use crate::run::emit;
use crate::rust::PrivateRust;
use crate::toolchain::{self, Toolchain};
use crate::windows::tools::{self as windows, WindowsTools};

/// One group of tools: z3d's Rust, or a platform's tools.
struct Group {
    id: &'static str,
    title: &'static str,
    folder: PathBuf,
    /// (name, installed)
    pieces: Vec<(String, bool)>,
    /// How much it may hold, for caches z3d keeps within a size limit.
    limit: Option<u64>,
}

fn groups(engine: &Engine) -> Result<Vec<Group>> {
    let home = z3d_home()?;
    let rust = PrivateRust::new(engine)?;
    let mut rust_pieces = vec![(format!("Rust {}", rust.version), rust.installed())];
    let mut targets: Vec<String> = rust
        .sysroot()
        .and_then(|s| fs::read_dir(s.join("lib/rustlib")).ok())
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().join("lib").is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|t| Some(t.as_str()) != rust.host().as_deref())
                .collect()
        })
        .unwrap_or_default();
    targets.sort();
    rust_pieces.extend(targets.into_iter().map(|t| (format!("Rust target {t}"), true)));

    let android = AndroidTools::locate(engine)?;
    let windows_tools = WindowsTools::locate(engine)?;
    let linux_tools = LinuxTools::locate(engine)?;
    let cache = BuildCache::locate(engine)?;
    let limits = crate::build_folder::Limits::load();
    let engines: Vec<(String, bool)> =
        crate::bundle::installed_versions().into_iter().map(|version| (format!("z3d_engine {version}"), true)).collect();
    Ok(vec![
        Group { id: "engines", title: "Engines", folder: home.join("engines"), pieces: engines, limit: None },
        Group { id: "rust", title: "Rust (z3d's own)", folder: home.join("rust"), pieces: rust_pieces, limit: None },
        Group {
            id: "build",
            title: "Shared build folder",
            folder: home.join("build"),
            pieces: vec![("Libraries compiled for your games".to_string(), home.join("build/games.toml").is_file())],
            limit: Some(limits.folder_bytes()),
        },
        Group {
            id: "cache",
            title: "Build cache (sccache)",
            folder: home.join("cache"),
            pieces: vec![(cache.name(), cache.installed())],
            limit: Some(limits.sccache_bytes()),
        },
        Group {
            id: "android",
            title: "Android",
            folder: home.join("android"),
            pieces: android.pieces().into_iter().map(|p| (p.name, p.installed)).collect(),
            limit: None,
        },
        Group {
            id: "windows",
            title: "Windows",
            folder: home.join("windows"),
            pieces: windows_tools.pieces(&[&windows::X64, &windows::ARM64]).into_iter().map(|p| (p.name, p.installed)).collect(),
            limit: None,
        },
        Group {
            id: "linux",
            title: "Linux",
            folder: home.join("linux"),
            pieces: linux_tools.pieces(&[&linux::X64, &linux::ARM64]).into_iter().map(|p| (p.name, p.installed)).collect(),
            limit: None,
        },
    ])
}

fn megabytes(bytes: u64) -> String {
    if bytes >= 1 << 30 { format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64) } else { format!("{} MB", bytes >> 20) }
}

/// `z3d toolchain list`.
pub fn list(json: bool) -> Result<u8> {
    let engine = Engine::locate()?;
    let groups = groups(&engine)?;
    if json {
        let groups: Vec<Value> = groups
            .iter()
            .map(|g| {
                json!({
                    "id": g.id,
                    "folder": g.folder,
                    "size_bytes": size_on_disk(&g.folder),
                    "limit_bytes": g.limit,
                    "tools": g.pieces.iter().map(|(name, installed)| json!({ "name": name, "installed": installed })).collect::<Vec<_>>(),
                })
            })
            .collect();
        emit(json!({ "event": "toolchain", "versions": engine.root.join(toolchain::FILE), "groups": groups }));
        return Ok(0);
    }
    println!("Tool versions: {}\n", engine.root.join(toolchain::FILE).display());
    let mut total = 0;
    for group in &groups {
        let size = size_on_disk(&group.folder);
        total += size;
        let used = group.pieces.iter().any(|(_, installed)| *installed);
        let status = match (size == 0 || !used, group.limit) {
            (true, _) => "not set up".to_string(),
            (false, Some(limit)) => format!("{} (limit {})", megabytes(size), crate::build_folder::gigabytes(limit)),
            (false, None) => megabytes(size),
        };
        println!("{:<20}{status}", group.title);
        for (name, installed) in &group.pieces {
            println!("  {} {name}", if *installed { "✓" } else { "–" });
        }
        println!();
    }
    println!("Total: {} in {}", megabytes(total), z3d_home()?.display());
    println!(
        "The build cache is kept within {} in all; change it with [build_cache] size_gb in {}.",
        crate::build_folder::gigabytes(crate::build_folder::Limits::load().total_bytes),
        z3d_home()?.join("config.toml").display()
    );
    Ok(0)
}

/// `z3d toolchain update`: installs the versions the engine wants, for Rust, this
/// computer's own build tools, the shared build cache, and every platform already set up on this computer. Platforms not set up yet stay that way.
pub fn update(accept_licenses: bool, json: bool) -> Result<u8> {
    let engine = Engine::locate()?;
    let rust = PrivateRust::new(&engine)?;
    rust.ensure(json)?;
    crate::host::ensure(&engine, accept_licenses, json)?;
    // Targets installed for earlier Rust versions are added to the current one.
    let mut earlier: Vec<String> = rust
        .other_versions()
        .iter()
        .filter_map(|s| fs::read_dir(s.join("lib/rustlib")).ok())
        .flat_map(|entries| entries.flatten().filter(|e| e.path().join("lib").is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|t| Some(t.as_str()) != rust.host().as_deref())
        .collect();
    earlier.sort();
    earlier.dedup();
    rust.ensure_targets(&earlier.iter().map(String::as_str).collect::<Vec<_>>(), json)?;
    BuildCache::locate(&engine)?.install(json)?;

    let mut updated = vec!["rust", "cache"];
    let home = z3d_home()?;
    if home.join("android").is_dir() {
        AndroidTools::locate(&engine)?.install(accept_licenses, json)?;
        updated.push("android");
    }
    if home.join("windows").is_dir() {
        WindowsTools::locate(&engine)?.install(&engine, &[&windows::X64, &windows::ARM64], accept_licenses, json)?;
        updated.push("windows");
    }
    if home.join("linux").is_dir() {
        LinuxTools::locate(&engine)?.install(&[&linux::X64, &linux::ARM64], json)?;
        updated.push("linux");
    }
    if json {
        emit(json!({ "event": "toolchain_updated", "groups": updated }));
    } else {
        eprintln!("Up to date with the engine's tool versions: {}.", updated.join(", "));
    }
    Ok(0)
}

/// Something `z3d toolchain clean` removes.
struct Leftover {
    path: PathBuf,
    /// For Rust versions, removed with rustup rather than deleted directly.
    rust_version: bool,
}

/// Versions and leftovers the engine's tool list no longer uses.
fn leftovers(engine: &Engine, rust: &PrivateRust) -> Result<Vec<Leftover>> {
    let home = z3d_home()?;
    let pins = Toolchain::load(engine)?;
    let mut found: Vec<Leftover> = rust.other_versions().into_iter().map(|path| Leftover { path, rust_version: true }).collect();
    let mut stale = |dir: PathBuf, keep: &[String]| {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with('.') && !keep.contains(&name) {
                    found.push(Leftover { path: entry.path(), rust_version: false });
                }
            }
        }
    };
    let android = &pins.android;
    stale(home.join("android/jdk"), &[format!("jdk-{}", android.java.version)]);
    stale(home.join("android/gradle"), &[format!("gradle-{}", android.gradle.version)]);
    stale(home.join("android/sdk/ndk"), std::slice::from_ref(&android.ndk));
    stale(home.join("android/sdk/build-tools"), std::slice::from_ref(&android.build_tools));
    stale(home.join("android/sdk/platforms"), &[format!("android-{}", android.compile_sdk)]);
    stale(home.join("windows/xwin"), std::slice::from_ref(&pins.windows.xwin.version));
    stale(home.join("linux/zig"), &pins.linux.zig.archive_stem().into_iter().collect::<Vec<_>>());
    stale(home.join("cache/sccache"), &pins.cache.sccache.archive_stem().into_iter().collect::<Vec<_>>());
    // Engines other than this z3d's own. A game that stays on one downloads it again at its
    // next build (about 10 MB).
    stale(home.join("engines"), &[crate::bundle::ENGINE_VERSION.to_string()]);
    for dir in [
        home.join("rust/downloads"),
        home.join("android/downloads"),
        home.join("linux/downloads"),
        home.join("cache/downloads"),
        home.join("engines/.downloads"),
        home.join("engines/.incoming"),
        home.join("windows/xwin-cache"),
        // Where xwin went before versions had their own folders.
        home.join("windows/bin"),
    ] {
        if dir.exists() {
            found.push(Leftover { path: dir, rust_version: false });
        }
    }
    Ok(found)
}

/// `z3d toolchain clean`: removes tool versions the engine no longer uses, and what was
/// compiled for games that no longer exist. With `builds`, empties the build cache too.
pub fn clean(builds: bool, dry_run: bool, json: bool) -> Result<u8> {
    let engine = Engine::locate()?;
    let rust = PrivateRust::new(&engine)?;
    let found = leftovers(&engine, &rust)?;
    let mut freed = 0;
    let mut removed = Vec::new();
    let verb = if dry_run { "Would remove" } else { "Removed" };
    for leftover in &found {
        let size = size_on_disk(&leftover.path);
        if !dry_run {
            remove(&rust, leftover)?;
        }
        freed += size;
        removed.push(json!({ "path": leftover.path, "size_bytes": size }));
        if !json {
            eprintln!("{verb} {} ({})", leftover.path.display(), megabytes(size));
        }
    }

    let build_dir = crate::build_folder::dir()?;
    if builds {
        let cache = BuildCache::locate(&engine)?;
        let sizes = [(build_dir.clone(), size_on_disk(&build_dir)), (cache.data(), size_on_disk(&cache.data()))];
        let mut cleared = 0;
        if !dry_run {
            cleared += crate::build_folder::clear(&build_dir);
            cache.stop_server();
            let before = size_on_disk(&cache.data());
            let _ = fs::remove_dir_all(cache.data());
            cleared += before.saturating_sub(size_on_disk(&cache.data()));
        } else {
            cleared = sizes.iter().map(|(_, size)| size).sum();
        }
        for (path, size) in &sizes {
            removed.push(json!({ "path": path, "size_bytes": size }));
            if !json && *size > 0 {
                eprintln!("{verb} the compiled libraries in {} ({})", path.display(), megabytes(*size));
            }
        }
        freed += cleared;
    } else {
        for (name, size) in crate::build_folder::gone_games(&build_dir) {
            removed.push(json!({ "game": name, "size_bytes": size }));
            if !json {
                eprintln!("{verb} what was compiled for {name}, whose folder is gone ({})", megabytes(size));
            }
        }
        if !dry_run {
            freed += crate::build_folder::clean_gone_games(&build_dir);
        } else {
            freed += crate::build_folder::gone_games(&build_dir).iter().map(|(_, size)| size).sum::<u64>();
        }
    }

    if json {
        emit(json!({ "event": "toolchain_cleaned", "dry_run": dry_run, "removed": removed, "freed_bytes": freed }));
    } else if removed.is_empty() {
        eprintln!("Nothing to clean: every installed tool is a version the engine uses, and every compiled game still exists.");
    } else {
        eprintln!("{} {}.", if dry_run { "Would free" } else { "Freed" }, megabytes(freed));
        if builds && !dry_run {
            eprintln!("Each game's next build compiles the engine again (a few minutes).");
        }
    }
    Ok(0)
}

fn remove(rust: &PrivateRust, leftover: &Leftover) -> Result<()> {
    if leftover.rust_version {
        return rust.remove_version(&leftover.path);
    }
    let path: &Path = &leftover.path;
    let result = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    result.map_err(|e| format!("Couldn't remove {}: {e}", path.display()))
}
