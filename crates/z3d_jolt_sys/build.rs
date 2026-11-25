//! Compiles Jolt Physics and z3d's C interface to it (wrapper/z3d_jolt.cpp) into one
//! library.
//!
//! Jolt's source comes from `Z3D_JOLT_DIR` when set (z3d sets it), otherwise from where z3d
//! keeps it: `~/.z3d/physics/jolt/<version>`. z3d downloads it the first time a game picks
//! Jolt; `z3d setup jolt` downloads it ahead of time.

use std::env;
use std::path::{Path, PathBuf};

/// The Jolt version z3d's interface is written for.
const JOLT_VERSION: &str = "5.7.0";

fn main() {
    println!("cargo:rerun-if-changed=wrapper/z3d_jolt.cpp");
    println!("cargo:rerun-if-env-changed=Z3D_JOLT_DIR");
    let source = source_dir();
    println!("cargo:rerun-if-changed={}", source.join("Jolt").display());

    let mut files = Vec::new();
    collect_cpp(&source.join("Jolt"), &mut files);
    files.sort();

    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .include(&source)
        .files(&files)
        .file("wrapper/z3d_jolt.cpp")
        .warnings(false)
        // Physics is far too slow unoptimised, so Jolt is always optimised, as Rust
        // libraries are in z3d's development builds.
        .opt_level(3)
        // Same settings for Jolt and the interface, or their structures wouldn't agree:
        // no debug drawing, profiler or object streams (smaller games).
        .define("NDEBUG", None);
    // Flags by compiler: Microsoft's, or clang (which also builds Windows games on a Mac).
    let msvc_style = build.get_compiler().is_like_msvc();
    if msvc_style {
        build.flag_if_supported("/GR-").flag_if_supported("/EHs-c-").flag_if_supported("/D_HAS_EXCEPTIONS=0");
    } else {
        build.flag("-fno-exceptions").flag("-fno-rtti");
    }
    // x86 games run on any x86-64 computer from about 2010 on (SSE 4.2); Arm always has NEON.
    if target_arch == "x86_64" {
        if msvc_style {
            build.define("JPH_USE_SSE4_1", None).define("JPH_USE_SSE4_2", None);
        } else {
            build.flag("-msse4.1").flag("-msse4.2").flag("-mpopcnt");
        }
    }
    build.compile("z3d_jolt");
}

/// Where Jolt's source is: a folder holding `Jolt/Jolt.h`.
fn source_dir() -> PathBuf {
    let dir = match env::var_os("Z3D_JOLT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => home().join(".z3d").join("physics").join("jolt").join(JOLT_VERSION),
    };
    if !dir.join("Jolt").join("Jolt.h").is_file() {
        panic!(
            "\n\nJolt Physics {JOLT_VERSION}'s source isn't at {}.\nz3d downloads it when a game picks Jolt \
             (z3d.toml: [physics] engine = \"jolt\"); `z3d setup jolt` downloads it now. To use another copy, set \
             Z3D_JOLT_DIR to the folder holding Jolt/Jolt.h.\n\n",
            dir.display()
        );
    }
    dir
}

fn home() -> PathBuf {
    env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

/// Every .cpp file under `dir` (Jolt's GPU backends compile to nothing without their
/// settings; Objective-C and shader files are left out).
fn collect_cpp(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_cpp(&path, files);
        } else if path.extension().is_some_and(|e| e == "cpp") {
            files.push(path);
        }
    }
}
