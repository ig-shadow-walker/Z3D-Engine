//! What building Windows games needs, on any computer, Windows included: Rust's own
//! linker (`rust-lld`, which comes with Rust) links games against Microsoft's C runtime and
//! Windows SDK libraries. z3d gets those with `xwin`, an open-source tool (downloaded, or
//! built from crates.io on Macs), after a person accepts Microsoft's license. They live in
//! `~/.z3d/windows`, so a Windows PC needs no Visual Studio.

use std::fs;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::download::{self, z3d_home};
use crate::engine::{Engine, Result};
use crate::run::cargo_command;
use crate::rust::PrivateRust;
use crate::toolchain::{Tool, Toolchain};

/// One Windows processor family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arch {
    /// Folder name under dist/windows, and the `--arch` value.
    pub id: &'static str,
    pub label: &'static str,
    pub triple: &'static str,
    /// The folder name xwin uses for its libraries.
    xwin_arch: &'static str,
}

pub const X64: Arch = Arch { id: "x64", label: "64-bit Windows PCs", triple: "x86_64-pc-windows-msvc", xwin_arch: "x86_64" };
pub const ARM64: Arch = Arch {
    id: "arm64",
    label: "Windows on ARM (Snapdragon laptops)",
    triple: "aarch64-pc-windows-msvc",
    xwin_arch: "aarch64",
};

pub struct WindowsTools {
    pub root: PathBuf,
    /// The xwin version the engine wants (from its `toolchain.toml`).
    pub xwin: Tool,
    rust: PrivateRust,
}

/// One piece of the Windows tools, for reports.
pub struct Piece {
    pub name: String,
    pub installed: bool,
}

impl WindowsTools {
    pub fn locate(engine: &Engine) -> Result<Self> {
        Ok(WindowsTools {
            root: z3d_home()?.join("windows"),
            xwin: Toolchain::load(engine)?.windows.xwin,
            rust: PrivateRust::new(engine)?,
        })
    }

    /// Each xwin version gets its own folder, so changing versions installs the new one.
    fn xwin_program(&self) -> PathBuf {
        self.root.join("xwin").join(&self.xwin.version).join("bin").join(if cfg!(windows) { "xwin.exe" } else { "xwin" })
    }

    fn libraries(&self) -> PathBuf {
        self.root.join("sdk")
    }

    fn libraries_installed(&self, arch: &Arch) -> bool {
        let sdk = self.libraries();
        sdk.join("crt/lib").join(arch.xwin_arch).is_dir() && sdk.join("sdk/lib/um").join(arch.xwin_arch).is_dir()
    }

    pub fn pieces(&self, archs: &[&Arch]) -> Vec<Piece> {
        let mut pieces = vec![Piece { name: format!("xwin {}", self.xwin.version), installed: self.xwin_program().is_file() }];
        for arch in archs {
            pieces.push(Piece {
                name: format!("Microsoft's Windows libraries ({})", arch.id),
                installed: self.libraries_installed(arch),
            });
        }
        for arch in archs {
            pieces.push(Piece { name: format!("Rust target {}", arch.triple), installed: self.rust.target_installed(arch.triple) });
        }
        pieces
    }

    pub fn ready(&self, archs: &[&Arch]) -> bool {
        self.pieces(archs).iter().all(|p| p.installed)
    }

    /// Installs what's missing. Microsoft's license is shown by xwin and has to be accepted
    /// by a person in a terminal, unless `accept_license` says they already agreed.
    pub fn install(&self, engine: &Engine, archs: &[&Arch], accept_license: bool, json: bool) -> Result<()> {
        if self.ready(archs) {
            return Ok(());
        }
        let _lock = download::lock(&self.root, json)?;
        let interactive = !json && io::stdin().is_terminal();
        let needs_libraries = archs.iter().any(|a| !self.libraries_installed(a));
        if needs_libraries && !interactive && !accept_license {
            return Err(
                "Building Windows games on this computer needs Microsoft's Windows libraries, which z3d \
                 downloads itself, but Microsoft's license has to be accepted by a person first. Run \
                 `z3d setup windows` in a terminal once."
                    .into(),
            );
        }
        if !self.xwin_program().is_file() {
            self.install_xwin(engine, json)?;
        }
        if needs_libraries {
            // Both processor families at once, so adding the other later needs no download.
            say(json, "Microsoft's Windows libraries (C runtime and Windows SDK, about 500 MB)...");
            let cache = self.root.join("xwin-cache");
            let mut command = Command::new(self.xwin_program());
            if accept_license {
                command.arg("--accept-license");
            }
            command.args(["--arch", "x86_64,aarch64", "--cache-dir"]).arg(&cache).args(["splat", "--output"]).arg(self.libraries());
            if cfg!(windows) {
                // Windows' file names ignore case, so the links for other spellings aren't
                // needed (and making links there needs extra rights).
                command.arg("--disable-symlinks");
            }
            let status = command
                .stdin(if accept_license { Stdio::null() } else { Stdio::inherit() })
                .stdout(if json { Stdio::null() } else { Stdio::inherit() })
                .stderr(if json { Stdio::null() } else { Stdio::inherit() })
                .status()
                .map_err(|e| format!("Couldn't run xwin: {e}"))?;
            let _ = fs::remove_dir_all(&cache);
            if !status.success() {
                return Err("Microsoft's Windows libraries weren't installed (the license wasn't accepted, or the download failed).".into());
            }
        }
        self.rust.ensure_targets(&archs.iter().map(|a| a.triple).collect::<Vec<_>>(), json)?;
        if !self.ready(archs) {
            let missing: Vec<String> = self.pieces(archs).into_iter().filter(|p| !p.installed).map(|p| p.name).collect();
            return Err(format!("Some Windows tools still aren't installed: {}.", missing.join(", ")));
        }
        Ok(())
    }

    /// xwin itself: downloaded where it's published, otherwise (Macs) built from crates.io.
    fn install_xwin(&self, engine: &Engine, json: bool) -> Result<()> {
        let version = &self.xwin.version;
        if cfg!(windows) && self.xwin.download().is_none() {
            // Building it needs a linker, which is what xwin is for here.
            return Err("z3d can't install xwin on this kind of Windows PC yet.".into());
        }
        let folder = self.root.join("xwin").join(version);
        let program = self.xwin_program();
        if let Some(download) = self.xwin.download() {
            say(json, &format!("xwin {version} (downloads Microsoft's Windows libraries)"));
            let downloads = self.root.join("downloads");
            let archive = download::fetch(&download, &downloads, "xwin", json)?;
            let unpacked = folder.join("unpacked");
            download::unpack(&archive, &unpacked)?;
            let name = program.file_name().unwrap_or_default();
            let found = fs::read_dir(&unpacked)
                .map_err(|e| format!("Couldn't read {}: {e}", unpacked.display()))?
                .flatten()
                .map(|entry| entry.path().join(name))
                .find(|path| path.is_file())
                .ok_or_else(|| format!("xwin's download has no {}.", name.to_string_lossy()))?;
            let bin = folder.join("bin");
            fs::create_dir_all(&bin).map_err(|e| format!("Couldn't create {}: {e}", bin.display()))?;
            fs::rename(&found, &program).map_err(|e| format!("Couldn't move xwin into place: {e}"))?;
            let _ = fs::remove_dir_all(&unpacked);
            let _ = fs::remove_dir_all(&downloads);
            return Ok(());
        }
        say(json, &format!("Building xwin {version} (downloads Microsoft's Windows libraries; once)..."));
        fs::create_dir_all(&self.root).map_err(|e| format!("Couldn't create {}: {e}", self.root.display()))?;
        // Run from z3d's own folder, so the game's Cargo settings don't apply.
        let output = cargo_command(engine, json)?
            .args(["install", "xwin", "--version", version, "--locked", "--root"])
            .arg(&folder)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Couldn't run Cargo: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "Couldn't build xwin: {}",
                String::from_utf8_lossy(&output.stderr).lines().rev().take(10).collect::<Vec<_>>().join("\n")
            ))
        }
    }

    /// Where Microsoft's libraries for `arch` are.
    fn library_dirs(&self, arch: &Arch) -> [PathBuf; 3] {
        let sdk = self.libraries();
        [
            sdk.join("crt/lib").join(arch.xwin_arch),
            sdk.join("sdk/lib/um").join(arch.xwin_arch),
            sdk.join("sdk/lib/ucrt").join(arch.xwin_arch),
        ]
    }

    /// Environment every build on a Windows PC needs, whatever it's for: Rust's own linker
    /// for this PC's programs (build scripts too), finding Microsoft's libraries through
    /// `LIB`, as Microsoft's own linker would.
    pub fn this_computer_env(&self, arch: &Arch) -> Result<Vec<(String, String)>> {
        let lib = std::env::join_paths(self.library_dirs(arch)).map_err(|e| format!("Bad library folder: {e}"))?;
        let target = arch.triple.to_uppercase().replace('-', "_");
        Ok(vec![
            (format!("CARGO_TARGET_{target}_LINKER"), self.rust_lld()?.to_string_lossy().into_owned()),
            ("LIB".to_string(), lib.to_string_lossy().into_owned()),
        ])
    }

    /// Environment for Cargo when building a Windows game for `arch`: Rust's own linker,
    /// and where Microsoft's libraries are. The same for every game, so builds share their
    /// compiled engine. Microsoft's C runtime is linked into the program (`crt-static`), so
    /// it runs on PCs without Microsoft's Visual C++ runtime installed.
    pub fn cargo_env(&self, arch: &Arch) -> Result<Vec<(String, String)>> {
        let mut flags = vec![
            "-Clinker-flavor=lld-link".to_string(),
            "-Ctarget-feature=+crt-static".to_string(),
            // Microsoft's static runtime ships without its debug files; the linker warns
            // about that (LNK4099), which is noise for every Windows build.
            "-Clink-arg=/IGNORE:4099".to_string(),
        ];
        flags.extend(self.library_dirs(arch).iter().map(|dir| format!("-Lnative={}", dir.display())));
        let target = arch.triple.to_uppercase().replace('-', "_");
        Ok(vec![
            (format!("CARGO_TARGET_{target}_LINKER"), self.rust_lld()?.to_string_lossy().into_owned()),
            // Separated by 0x1f, so paths with spaces stay whole.
            ("CARGO_ENCODED_RUSTFLAGS".to_string(), flags.join("\u{1f}")),
        ])
    }
}

impl WindowsTools {
    /// Environment for C and C++ code (in libraries like ring, and the physics engines Jolt
    /// and PhysX) built for Windows on a Mac or Linux PC: clang, Microsoft's headers, and
    /// Zig's `lib` to make the library archives. Empty on a Windows PC.
    pub fn c_env(&self, engine: &Engine, arch: &Arch, json: bool) -> Result<Vec<(String, String)>> {
        if cfg!(windows) {
            return Ok(Vec::new());
        }
        let linux_tools = crate::linux::tools::LinuxTools::locate(engine)?;
        linux_tools.install(&[], json)?;
        let zig = linux_tools.zig().ok_or("Zig isn't available on this computer.")?;
        let lib_script = z3d_home()?.join("windows/bin/lib");
        fs::create_dir_all(lib_script.parent().unwrap_or(std::path::Path::new(".")))
            .map_err(|e| format!("Couldn't create {}: {e}", lib_script.display()))?;
        let script = format!("#!/bin/sh\nexec '{}' lib \"$@\"\n", zig.display());
        if fs::read_to_string(&lib_script).ok().as_deref() != Some(script.as_str()) {
            fs::write(&lib_script, &script).map_err(|e| format!("Couldn't write {}: {e}", lib_script.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&lib_script, fs::Permissions::from_mode(0o755))
                    .map_err(|e| format!("Couldn't make {} runnable: {e}", lib_script.display()))?;
            }
        }
        let sdk = self.libraries();
        let includes = ["crt/include", "sdk/include/ucrt", "sdk/include/um", "sdk/include/shared"]
            .iter()
            // After clang's own headers, so its intrinsics (SSE and the like) are used, not
            // Microsoft's declarations of them.
            .map(|dir| format!("-idirafter{}", sdk.join(dir).display()))
            .collect::<Vec<_>>()
            .join(" ");
        let lower = arch.triple.replace('-', "_");
        let lib = lib_script.to_string_lossy().into_owned();
        Ok(vec![
            (format!("CC_{lower}"), "clang".to_string()),
            (format!("CXX_{lower}"), "clang++".to_string()),
            (format!("CFLAGS_{lower}"), includes.clone()),
            // The C++ runtime linked into the program (as the C runtime is, `crt-static`).
            (format!("CXXFLAGS_{lower}"), format!("{includes} -D_MT")),
            (format!("AR_{lower}"), lib),
        ])
    }
}

fn say(json: bool, message: &str) {
    if !json {
        eprintln!("{message}");
    }
}

impl WindowsTools {
    /// `rust-lld`, the linker that comes with z3d's own Rust.
    fn rust_lld(&self) -> Result<PathBuf> {
        let (Some(sysroot), Some(host)) = (self.rust.sysroot(), self.rust.host()) else {
            return Err("z3d's own Rust isn't installed yet.".into());
        };
        let lld = sysroot.join("lib/rustlib").join(host).join("bin").join(if cfg!(windows) { "rust-lld.exe" } else { "rust-lld" });
        if lld.is_file() { Ok(lld) } else { Err(format!("Rust's linker isn't at {}.", lld.display())) }
    }
}
