//! The shared build cache: compiled libraries are kept once per computer, so the engine
//! and Bevy are compiled for the first game only, and every later game (and every game
//! after `cargo clean`) reuses them. It has two layers:
//!
//! 1. **One build folder for every game** (`~/.z3d/build`, Cargo's `build-dir`), where
//!    Cargo keeps compiled libraries; each game's program still lands in its own
//!    `target/`. Cargo reuses a library another game already compiled, so a second game
//!    builds in seconds. Cargo tells packages apart by name, though, so two different games
//!    with the same name would get each other's code: z3d records which folder owns each
//!    name (`games.toml`), and a game whose name is taken builds in its own folder. The
//!    folder is kept within a size limit, dropping what was used least recently
//!    (see build_folder.rs).
//! 2. **sccache**, for everything the shared folder doesn't hold: a game with a taken name,
//!    builds after `cargo clean` or `z3d toolchain clean`, and libraries unchanged between
//!    engine versions.
//!
//! z3d uses sccache (Mozilla's compile cache), downloaded at the version the engine pins,
//! as Cargo's compiler wrapper. sccache keys each library by the exact inputs of its
//! compile (source, compiler, flags, features, target), so two games never get each
//! other's code, even when they have the same name. Each game keeps its own build folder.
//!
//! What sccache can't cache gets compiled as usual: the game's own code, build scripts and
//! procedural macros. Libraries compiled incrementally can't be cached either, so the
//! game's `.cargo/config.toml` switches incremental compilation off for libraries (see
//! engine.rs); the game's own code stays incremental.
//!
//! A library is only reused when everything it's compiled from is identical, including the
//! procedural macros it uses (most of Bevy uses some). Those are compiled in each game's
//! build folder, and on a Mac Apple's linker writes that folder into them twice: as the
//! library's own name and in its debug symbols. So on a Mac z3d stands in for the linker
//! (`z3d __host-cc`): for libraries it sets a name without the folder and leaves the debug
//! symbols out, and every game's procedural macros come out byte for byte the same.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::json;

use crate::download::{self, z3d_home};
use crate::engine::{Engine, Result};
use crate::run::emit;
use crate::toolchain::{Tool, Toolchain};

/// Set to `off` to build without the shared cache.
pub const SWITCH_VAR: &str = "Z3D_BUILD_CACHE";


/// The port z3d's sccache listens on where there are no Unix sockets (Windows). Not
/// sccache's default (4226), so it never shares a server with a person's own sccache.
const PORT: &str = "4227";

pub struct BuildCache {
    /// `~/.z3d/cache`.
    pub root: PathBuf,
    pub sccache: Tool,
}

impl BuildCache {
    pub fn locate(engine: &Engine) -> Result<Self> {
        Ok(BuildCache { root: z3d_home()?.join("cache"), sccache: Toolchain::load(engine)?.cache.sccache })
    }

    /// Whether the person switched the cache off.
    pub fn switched_off() -> bool {
        std::env::var(SWITCH_VAR).is_ok_and(|value| matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "false" | "no"))
    }

    /// The sccache program. Each version unpacks into its own folder.
    pub fn program(&self) -> Option<PathBuf> {
        let folder = self.sccache.archive_stem()?;
        Some(self.root.join("sccache").join(folder).join(if cfg!(windows) { "sccache.exe" } else { "sccache" }))
    }

    pub fn installed(&self) -> bool {
        self.program().is_some_and(|program| program.is_file())
    }

    /// The compiled libraries.
    pub fn data(&self) -> PathBuf {
        self.root.join("compiled")
    }

    pub fn name(&self) -> String {
        format!("Shared build cache (sccache {})", self.sccache.version)
    }

    /// Starts z3d's sccache server before a build, if it isn't running. Otherwise the many
    /// compilers Cargo starts at once race to start it, and the ones that lose fail ("Server
    /// startup failed: File exists"). A server left behind by a stopped one (its socket file
    /// still there, nothing answering) is cleared first.
    fn start_server(&self, env: &[(String, String)]) {
        let Some(program) = self.program().filter(|p| p.is_file()) else { return };
        let answers = |args: &[&str]| {
            Command::new(&program)
                .args(args)
                .envs(env.iter().cloned())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        if answers(&["--show-stats"]) {
            return;
        }
        if let Some((_, socket)) = env.iter().find(|(k, _)| k == "SCCACHE_SERVER_UDS") {
            let _ = fs::remove_file(socket);
        }
        let _ = answers(&["--start-server"]);
        // Until it answers: Cargo's first compiles otherwise each try to start their own
        // server, and all but one fail (slow starts happen after the cache was emptied).
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(15) && !answers(&["--show-stats"]) {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }

    /// Stops z3d's sccache server, if it's running (before its files are removed).
    pub fn stop_server(&self) {
        let (Some(program), Some(env)) = (self.program().filter(|p| p.is_file()), self.cargo_env()) else { return };
        let _ = Command::new(program)
            .arg("--stop-server")
            .envs(env)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    pub fn install(&self, json: bool) -> Result<()> {
        if self.installed() {
            return Ok(());
        }
        let asset = self.sccache.download().ok_or("there's no sccache download for this kind of computer")?;
        let _lock = download::lock(&self.root, json)?;
        if self.installed() {
            return Ok(());
        }
        if !json {
            eprintln!("{} (once, about 10 MB)", self.name());
        }
        let downloads = self.root.join("downloads");
        let archive = download::fetch(&asset, &downloads, "sccache", json)?;
        download::unpack(&archive, &self.root.join("sccache"))?;
        let _ = std::fs::remove_dir_all(&downloads);
        if self.installed() { Ok(()) } else { Err("sccache's download didn't contain the program".into()) }
    }

    /// Settings that make Cargo compile through the cache.
    fn cargo_env(&self) -> Option<Vec<(String, String)>> {
        let program = self.program()?;
        let mut env = vec![
            ("RUSTC_WRAPPER".to_string(), program.to_string_lossy().into_owned()),
            ("SCCACHE_DIR".to_string(), self.data().to_string_lossy().into_owned()),
            // sccache drops the libraries used least recently beyond its share of the limit.
            ("SCCACHE_CACHE_SIZE".to_string(), format!("{}M", crate::build_folder::Limits::load().sccache_bytes() >> 20)),
            // If the cache's background server can't be reached, compile without it
            // instead of failing the build.
            ("SCCACHE_IGNORE_SERVER_IO_ERROR".to_string(), "1".to_string()),
        ];
        // A socket file of z3d's own, so it never talks to a person's own sccache. Unix
        // sockets have a short path limit, so a long home folder uses a port instead.
        let socket = self.root.join("server.sock");
        if cfg!(unix) && socket.as_os_str().len() < 100 {
            env.push(("SCCACHE_SERVER_UDS".to_string(), socket.to_string_lossy().into_owned()));
        } else {
            env.push(("SCCACHE_SERVER_PORT".to_string(), PORT.to_string()));
        }
        if cfg!(target_os = "macos") {
            env.extend(self.mac_linker_env().ok()?);
        }
        Some(env)
    }

    /// Makes Cargo link this Mac's own programs and libraries through `z3d __host-cc`
    /// (see `host_cc`), which includes procedural macros, also when building for another
    /// platform. The script's path stays the same for every game.
    fn mac_linker_env(&self) -> Result<Vec<(String, String)>> {
        let z3d = std::env::current_exe().map_err(|e| format!("Couldn't find z3d itself: {e}"))?;
        let dir = self.root.join("bin");
        fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        let script = dir.join("host-cc");
        let text = format!("#!/bin/sh\nexec '{}' __host-cc \"$@\"\n", z3d.to_string_lossy().replace('\'', "'\\''"));
        if fs::read_to_string(&script).ok().as_deref() != Some(text.as_str()) {
            fs::write(&script, &text).map_err(|e| format!("Couldn't write {}: {e}", script.display()))?;
            make_executable(&script)?;
        }
        let triple = format!("{}-apple-darwin", std::env::consts::ARCH);
        Ok(vec![(format!("CARGO_TARGET_{}_LINKER", triple.to_uppercase().replace('-', "_")), script.to_string_lossy().into_owned())])
    }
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

/// Handles `z3d __host-cc ...`; `None` for every other command.
pub fn handle(args: &[String]) -> Option<ExitCode> {
    (args.get(1).map(String::as_str) == Some("__host-cc")).then(|| host_cc(&args[2..]))
}

/// Links with Apple's `cc`, as Rust would. For a dynamic library (a procedural macro),
/// names it `@rpath/<file>` instead of by its full path, and leaves out the debug symbols,
/// which list the paths of the libraries it was linked from.
fn host_cc(args: &[String]) -> ExitCode {
    let mut command = Command::new("cc");
    command.args(args);
    if let Some(output) = dynamic_library_output(args) {
        let name = Path::new(&output).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(output);
        command.arg(format!("-Wl,-install_name,@rpath/{name}")).arg("-Wl,-S");
    }
    match command.status() {
        Ok(status) => ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8),
        Err(e) => {
            eprintln!("z3d __host-cc: couldn't run cc: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The output file, when the linker is asked for a dynamic library. Looks inside the
/// argument file Rust uses when the arguments get too long (`@file`, one per line).
fn dynamic_library_output(args: &[String]) -> Option<String> {
    let mut all: Vec<String> = Vec::new();
    for arg in args {
        match arg.strip_prefix('@') {
            Some(file) => all.extend(fs::read_to_string(file).ok()?.lines().map(unescape)),
            None => all.push(arg.clone()),
        }
    }
    if !all.iter().any(|a| a == "-dynamiclib") {
        return None;
    }
    all.iter().position(|a| a == "-o").and_then(|i| all.get(i + 1)).cloned()
}

/// An argument from an argument file, where Rust escapes spaces, quotes and backslashes.
fn unescape(line: &str) -> String {
    let mut text = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                text.push(next);
            }
        } else {
            text.push(c);
        }
    }
    text
}

/// Settings for Cargo that make a build use the shared cache, installing sccache the first
/// time. The cache only makes builds faster, so when it can't be set up (no network on
/// the first build, say) the build goes on without it.
pub fn cargo_env(engine: &Engine, json: bool) -> Vec<(String, String)> {
    if BuildCache::switched_off() {
        return Vec::new();
    }
    let result = BuildCache::locate(engine).and_then(|cache| {
        cache.install(json)?;
        let env = cache.cargo_env().ok_or_else(|| "there's no sccache download for this kind of computer".to_string())?;
        cache.start_server(&env);
        Ok(env)
    });
    match result {
        Ok(env) => env,
        Err(problem) => {
            let message = format!("Building without the shared build cache: {problem}");
            if json {
                emit(json!({ "event": "warning", "what": "build_cache", "message": message }));
            } else {
                eprintln!("{message}");
            }
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn finds_dynamic_libraries_only() {
        let library = strings(&["-arch", "arm64", "a.o", "-dynamiclib", "-o", "/game/target/debug/libm-1.dylib"]);
        assert_eq!(dynamic_library_output(&library).as_deref(), Some("/game/target/debug/libm-1.dylib"));
        let program = strings(&["-arch", "arm64", "a.o", "-o", "/game/target/debug/game"]);
        assert_eq!(dynamic_library_output(&program), None);
    }

    #[test]
    fn reads_argument_files() {
        let file = std::env::temp_dir().join(format!("z3d-linker-args-{}", std::process::id()));
        fs::write(&file, "-dynamiclib\n-o\n/my\\ games/libm-1.dylib\n").unwrap();
        let args = vec![format!("@{}", file.display())];
        assert_eq!(dynamic_library_output(&args).as_deref(), Some("/my games/libm-1.dylib"));
        let _ = fs::remove_file(file);
    }
}
