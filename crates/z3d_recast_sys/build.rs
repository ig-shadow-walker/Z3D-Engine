//! Compiles Recast, Detour and DetourCrowd with z3d's C interface to them
//! (wrapper/z3d_recast.cpp) into one library.
//!
//! Recast's source comes from `Z3D_RECAST_DIR` when set (z3d sets it), otherwise from where z3d
//! keeps it: `~/.z3d/navigation/recast/<version>`. z3d downloads it the first time a game uses
//! navigation (z3d.toml: [navigation]); `z3d setup recast` downloads it ahead of time.

use std::env;
use std::path::{Path, PathBuf};

/// The Recast version z3d's interface is written for.
const RECAST_VERSION: &str = "1.6.0";

fn main() {
    println!("cargo:rerun-if-changed=wrapper/z3d_recast.cpp");
    println!("cargo:rerun-if-env-changed=Z3D_RECAST_DIR");
    let source = source_dir();
    let parts = ["Recast", "Detour", "DetourCrowd"];
    let mut build = cc::Build::new();
    build.cpp(true).std("c++14").warnings(false).file("wrapper/z3d_recast.cpp").define("NDEBUG", None).opt_level(3);
    for part in parts {
        let dir = source.join(part);
        println!("cargo:rerun-if-changed={}", dir.display());
        build.include(dir.join("Include"));
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("Source")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "cpp")).collect();
        files.sort();
        build.files(files);
    }
    if build.get_compiler().is_like_msvc() {
        build.flag_if_supported("/EHsc");
    } else {
        build.flag("-fno-rtti");
    }
    build.compile("z3d_recast");
}

/// Where Recast's source is: a folder holding `Recast/Include/Recast.h`.
fn source_dir() -> PathBuf {
    let dir = match env::var_os("Z3D_RECAST_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => home().join(".z3d").join("navigation").join("recast").join(RECAST_VERSION),
    };
    if !marker(&dir).is_file() {
        panic!(
            "\n\nRecast {RECAST_VERSION}'s source isn't at {}.\nz3d downloads it when a game uses navigation \
             (z3d.toml: [navigation]); `z3d setup recast` downloads it now. To use another copy, set \
             Z3D_RECAST_DIR to the folder holding Recast/Include/Recast.h.\n\n",
            dir.display()
        );
    }
    dir
}

fn marker(dir: &Path) -> PathBuf {
    dir.join("Recast").join("Include").join("Recast.h")
}

fn home() -> PathBuf {
    env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}
