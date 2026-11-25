//! What game input needs on this computer: SDL's source, for game controllers (z3d builds its
//! controller code with every game, except on Android).

use std::path::PathBuf;

use serde_json::json;

use crate::engine::{Engine, Result};
use crate::physics::{CppSource, fetch_source};
use crate::run::emit;

const SDL_SOURCE: CppSource = CppSource {
    key: "sdl",
    name: "SDL",
    variable: "Z3D_SDL_DIR",
    marker: "include/SDL3/SDL.h",
    keep: &["include", "src", "LICENSE.txt"],
};

/// SDL's source, downloaded the first time. Returns the variable telling the build where it is.
pub fn ensure_sdl(engine: &Engine, json: bool) -> Result<(&'static str, PathBuf)> {
    let pins = crate::toolchain::Toolchain::load(engine)?;
    let tool = pins.input.sdl.ok_or("The engine's toolchain.toml lists no SDL version.")?;
    Ok((SDL_SOURCE.variable, fetch_source(&SDL_SOURCE, &tool, "input", json)?))
}

/// `z3d setup sdl`: SDL's source now, rather than on the first build.
pub fn setup_sdl(json: bool) -> Result<u8> {
    let engine = Engine::locate()?;
    let (_, dir) = ensure_sdl(&engine, json)?;
    if json {
        emit(json!({ "event": "setup", "what": "sdl", "path": dir }));
    } else {
        println!("SDL's source (for game controllers) is ready in {}.", dir.display());
    }
    Ok(0)
}

const RECAST_SOURCE: CppSource = CppSource {
    key: "recast",
    name: "Recast",
    variable: "Z3D_RECAST_DIR",
    marker: "Recast/Include/Recast.h",
    keep: &["Recast", "Detour", "DetourCrowd", "License.txt"],
};

/// Recast's source (for navigation), downloaded the first time a game uses it.
pub fn ensure_recast(engine: &Engine, json: bool) -> Result<(&'static str, PathBuf)> {
    let pins = crate::toolchain::Toolchain::load(engine)?;
    let tool = pins.navigation.recast.ok_or("The engine's toolchain.toml lists no Recast version.")?;
    Ok((RECAST_SOURCE.variable, fetch_source(&RECAST_SOURCE, &tool, "navigation", json)?))
}

/// `z3d setup recast`: Recast's source now, rather than on the first build.
pub fn setup_recast(json: bool) -> Result<u8> {
    let engine = Engine::locate()?;
    let (_, dir) = ensure_recast(&engine, json)?;
    if json {
        emit(json!({ "event": "setup", "what": "recast", "path": dir }));
    } else {
        println!("Recast's source (for navigation) is ready in {}.", dir.display());
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn recast_version_matches_the_build() {
        let pins = crate::toolchain::Toolchain::parse(include_str!("../../../toolchain.toml")).unwrap();
        let version = pins.navigation.recast.unwrap().version;
        let build = include_str!("../../z3d_recast_sys/build.rs");
        assert!(build.contains(&format!("const RECAST_VERSION: &str = \"{version}\";")), "toolchain.toml's Recast {version} isn't the build's");
    }

    #[test]
    fn sdl_version_matches_the_build() {
        let pins = crate::toolchain::Toolchain::parse(include_str!("../../../toolchain.toml")).unwrap();
        let version = pins.input.sdl.unwrap().version;
        let build = include_str!("../../z3d_sdl_sys/build.rs");
        assert!(build.contains(&format!("const SDL_VERSION: &str = \"{version}\";")), "toolchain.toml's SDL {version} isn't the build's");
    }
}
