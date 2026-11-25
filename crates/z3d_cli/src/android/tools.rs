//! The tools Android builds need, which z3d installs for itself the first time a game is
//! built or run for Android: Java, Google's Android SDK pieces (including the NDK) and
//! Gradle. Only what's needed, never Android Studio. They live in `~/.z3d/android` and
//! are shared by every game.
//!
//! Versions are pinned, so every machine builds games the same way.

use std::fs;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::download;
use crate::engine::{Engine, Result};
use crate::rust::PrivateRust;
use crate::toolchain::{AndroidPins, Toolchain};

pub const RUST_TARGET: &str = "aarch64-linux-android";
/// The processor family of practically every Android phone in use, and of the
/// emulator on Apple Silicon Macs.
pub const ABI: &str = "arm64-v8a";

/// Google's terms for the Android SDK, which people accept before z3d installs it.
pub const SDK_TERMS_URL: &str = "https://developer.android.com/studio/terms";

/// Roughly how much everything adds up to, mostly the NDK.
const TOTAL_MEGABYTES: u32 = 1600;

/// Where the Android tools live on this computer, and which versions the engine wants
/// (from its `toolchain.toml`).
pub struct AndroidTools {
    pub root: PathBuf,
    pub pins: AndroidPins,
    rust: PrivateRust,
}

/// One piece of the Android tools, for reports.
pub struct Piece {
    pub name: String,
    pub installed: bool,
}

impl AndroidTools {
    pub fn locate(engine: &Engine) -> Result<Self> {
        Ok(AndroidTools {
            root: download::z3d_home()?.join("android"),
            pins: Toolchain::load(engine)?.android,
            rust: PrivateRust::new(engine)?,
        })
    }

    /// Google's SDK pieces z3d installs with Google's own Android command-line tool.
    pub fn sdk_packages(&self) -> Vec<String> {
        vec![
            "platform-tools".to_string(),
            format!("platforms/android-{}", self.pins.compile_sdk),
            format!("build-tools/{}", self.pins.build_tools),
            format!("ndk/{}", self.pins.ndk),
        ]
    }

    pub fn jdk_home(&self) -> PathBuf {
        let jdk = self.root.join("jdk").join(format!("jdk-{}", self.pins.java.version));
        if cfg!(target_os = "macos") { jdk.join("Contents/Home") } else { jdk }
    }

    fn java(&self) -> PathBuf {
        self.jdk_home().join("bin").join(exe("java"))
    }

    pub fn sdk(&self) -> PathBuf {
        self.root.join("sdk")
    }

    /// Google's `android` command-line tool, which installs SDK packages.
    fn android_cli(&self) -> PathBuf {
        let name = if cfg!(windows) { "android.bat" } else { "android" };
        self.sdk().join("cmdline-tools/latest/bin").join(name)
    }

    pub fn ndk(&self) -> PathBuf {
        self.sdk().join("ndk").join(&self.pins.ndk)
    }

    pub fn adb(&self) -> PathBuf {
        self.sdk().join("platform-tools").join(exe("adb"))
    }

    pub fn gradle(&self) -> PathBuf {
        let name = if cfg!(windows) { "gradle.bat" } else { "gradle" };
        self.root.join("gradle").join(format!("gradle-{}", self.pins.gradle.version)).join("bin").join(name)
    }

    /// Gradle's own cache of the Android build libraries it downloads.
    pub fn gradle_home(&self) -> PathBuf {
        self.root.join("gradle-home")
    }

    /// The NDK's compilers and tools for this computer.
    pub fn ndk_bin(&self) -> PathBuf {
        let host = match std::env::consts::OS {
            "macos" => "darwin-x86_64",
            "windows" => "windows-x86_64",
            _ => "linux-x86_64",
        };
        self.ndk().join("toolchains/llvm/prebuilt").join(host).join("bin")
    }

    /// Where z3d records that a person accepted Google's terms for the Android SDK.
    fn terms_record(&self) -> PathBuf {
        self.root.join("android-sdk-terms-accepted")
    }

    fn terms_accepted(&self) -> bool {
        self.terms_record().is_file()
    }

    fn sdk_package_installed(&self, package: &str) -> bool {
        self.sdk().join(package).join("package.xml").is_file()
    }

    /// What's installed and what's missing.
    pub fn pieces(&self) -> Vec<Piece> {
        let mut pieces = vec![
            Piece { name: format!("Java {}", self.pins.java.version), installed: self.java().is_file() },
            Piece { name: "Android SDK terms accepted".into(), installed: self.terms_accepted() },
            Piece { name: "Android command-line tools".into(), installed: self.android_cli().is_file() },
        ];
        for package in self.sdk_packages() {
            let installed = self.sdk_package_installed(&package);
            pieces.push(Piece { name: format!("Android {}", package.replace('/', " ")), installed });
        }
        pieces.push(Piece { name: format!("Gradle {}", self.pins.gradle.version), installed: self.gradle().is_file() });
        pieces.push(Piece { name: format!("Rust target {RUST_TARGET}"), installed: self.rust.target_installed(RUST_TARGET) });
        pieces
    }

    pub fn ready(&self) -> bool {
        self.pieces().iter().all(|p| p.installed)
    }

    /// Installs whatever is missing. The first time, Google's terms for the Android SDK
    /// have to be accepted by a person, so that needs a terminal; `accept_terms` says the
    /// person already agreed (`z3d setup android --accept-licenses`).
    pub fn install(&self, accept_terms: bool, json: bool) -> Result<()> {
        if self.ready() {
            return Ok(());
        }
        // Only Rust's Android target missing: no Android downloads to announce.
        if self.pieces().iter().all(|p| p.installed || p.name.starts_with("Rust target")) {
            return self.rust.ensure_targets(&[RUST_TARGET], json);
        }
        let unsupported = "z3d can't install Android's tools on this kind of computer yet.";
        let jdk = self.pins.java.download().ok_or(unsupported)?;
        let cmdline_tools = self.pins.cmdline_tools.download().ok_or(unsupported)?;
        let gradle = self.pins.gradle.download().ok_or(unsupported)?;
        let total = TOTAL_MEGABYTES;
        if !self.terms_accepted() {
            self.ask_for_terms(accept_terms, json, total)?;
        }
        say(
            json,
            &format!(
                "Installing the tools Android builds need (once, about {:.1} GB) into {}",
                f64::from(total) / 1000.0,
                self.root.display()
            ),
        );
        let _lock = download::lock(&self.root, json)?;
        let downloads = self.root.join("downloads");

        if !self.java().is_file() {
            say(json, &format!("Java {} (Eclipse Temurin)", self.pins.java.version));
            let archive = download::fetch(&jdk, &downloads, "Java", json)?;
            download::unpack(&archive, &self.root.join("jdk"))?;
        }
        if !self.android_cli().is_file() {
            say(json, "Android command-line tools");
            let archive = download::fetch(&cmdline_tools, &downloads, "Android command-line tools", json)?;
            let unpacked = self.sdk().join("cmdline-tools/unpacked");
            download::unpack(&archive, &unpacked)?;
            let latest = self.sdk().join("cmdline-tools/latest");
            let _ = fs::remove_dir_all(&latest);
            fs::rename(unpacked.join("cmdline-tools"), &latest)
                .map_err(|e| format!("Couldn't move the command-line tools into place: {e}"))?;
            let _ = fs::remove_dir_all(&unpacked);
        }
        if !self.gradle().is_file() {
            say(json, &format!("Gradle {}", self.pins.gradle.version));
            let archive = download::fetch(&gradle, &downloads, "Gradle", json)?;
            download::unpack(&archive, &self.root.join("gradle"))?;
        }
        let missing: Vec<String> = self.sdk_packages().into_iter().filter(|p| !self.sdk_package_installed(p)).collect();
        if !missing.is_empty() {
            say(json, &format!("Android SDK: {} (the NDK is the big one)", missing.join(", ")));
            let output = self
                .android_command(&["sdk", "install"])
                .args(&missing)
                .stdin(Stdio::null())
                .stdout(if json { Stdio::null() } else { Stdio::inherit() })
                .stderr(Stdio::piped())
                .output()
                .map_err(|e| format!("Couldn't run Google's android tool: {e}"))?;
            if !output.status.success() {
                return Err(format!(
                    "Google's android tool couldn't install the SDK pieces: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
        }
        self.rust.ensure_targets(&[RUST_TARGET], json)?;
        let _ = fs::remove_dir_all(&downloads);
        if !self.ready() {
            let missing: Vec<String> = self.pieces().into_iter().filter(|p| !p.installed).map(|p| p.name).collect();
            return Err(format!("Some Android tools still aren't installed: {}.", missing.join(", ")));
        }
        say(json, "The Android tools are installed.");
        Ok(())
    }

    /// Asks a person to accept Google's terms for the Android SDK, before anything is
    /// downloaded, and records the answer.
    fn ask_for_terms(&self, accept_terms: bool, json: bool, megabytes: u32) -> Result<()> {
        if !accept_terms {
            if json || !io::stdin().is_terminal() {
                return Err(format!(
                    "Building for Android needs Android's tools, which z3d installs itself, but Google's terms \
                     for the Android SDK ({SDK_TERMS_URL}) have to be accepted by a person first. Run \
                     `z3d setup android` in a terminal once."
                ));
            }
            eprintln!(
                "Building for Android needs Google's Android SDK, Java and Gradle (about {:.1} GB, once).\n\
                 Google's terms for the Android SDK: {SDK_TERMS_URL}",
                f64::from(megabytes) / 1000.0
            );
            eprint!("Do you accept Google's terms for the Android SDK? (y/n): ");
            let _ = io::Write::flush(&mut io::stderr());
            let mut answer = String::new();
            let _ = io::BufRead::read_line(&mut io::stdin().lock(), &mut answer);
            if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                return Err("Google's terms weren't accepted, so the Android tools weren't installed.".into());
            }
        }
        fs::create_dir_all(&self.root).map_err(|e| format!("Couldn't create {}: {e}", self.root.display()))?;
        fs::write(self.terms_record(), format!("Accepted {SDK_TERMS_URL}\n"))
            .map_err(|e| format!("Couldn't record the accepted terms: {e}"))
    }

    /// Google's `android` tool, with usage data off.
    fn android_command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(self.android_cli());
        command
            .arg("--no-metrics")
            .arg(format!("--sdk={}", self.sdk().display()))
            .args(args)
            .env("JAVA_HOME", self.jdk_home());
        command
    }

    /// Environment for anything that uses the Android tools: Gradle, sdkmanager, adb.
    pub fn env(&self) -> Vec<(String, String)> {
        vec![
            ("JAVA_HOME".into(), self.jdk_home().to_string_lossy().into_owned()),
            ("ANDROID_HOME".into(), self.sdk().to_string_lossy().into_owned()),
            ("ANDROID_SDK_ROOT".into(), self.sdk().to_string_lossy().into_owned()),
            ("ANDROID_NDK_ROOT".into(), self.ndk().to_string_lossy().into_owned()),
            ("ANDROID_NDK_HOME".into(), self.ndk().to_string_lossy().into_owned()),
            ("GRADLE_USER_HOME".into(), self.gradle_home().to_string_lossy().into_owned()),
        ]
    }

    /// Environment for Cargo: the NDK's compilers and linker for the Android target.
    pub fn cargo_env(&self) -> Vec<(String, String)> {
        let bin = self.ndk_bin();
        let tool = |name: &str| {
            let name = if cfg!(windows) && (name.ends_with("clang") || name.ends_with("clang++")) {
                format!("{name}.cmd")
            } else {
                exe(name)
            };
            bin.join(name).to_string_lossy().into_owned()
        };
        let min_sdk = self.pins.min_sdk;
        let clang = tool(&format!("aarch64-linux-android{min_sdk}-clang"));
        let clang_cpp = tool(&format!("aarch64-linux-android{min_sdk}-clang++"));
        let mut env = self.env();
        env.extend([
            ("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER".to_string(), clang.clone()),
            ("CC_aarch64_linux_android".to_string(), clang),
            ("CXX_aarch64_linux_android".to_string(), clang_cpp),
            ("AR_aarch64_linux_android".to_string(), tool("llvm-ar")),
            // Packed relocations: the game library's relocations (one per pointer in its
            // tables, 24 bytes each, about 8 MB in a small game) packed to a few KB. Android
            // reads this form from Android 9 (API 28), with the tags its 9 and 10 expect; z3d's
            // minimum is above that.
            (
                "CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS".to_string(),
                "-C link-arg=-Wl,--pack-dyn-relocs=android+relr -C link-arg=-Wl,--use-android-relr-tags".to_string(),
            ),
        ]);
        env
    }
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

fn say(json: bool, message: &str) {
    if !json {
        eprintln!("{message}");
    }
}

/// Android Studio's SDK, where it keeps the emulator, if it's installed.
pub fn android_studio_sdk() -> Option<PathBuf> {
    let from_env = ["ANDROID_HOME", "ANDROID_SDK_ROOT"].iter().find_map(std::env::var_os).map(PathBuf::from);
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let default = home.map(|home| match std::env::consts::OS {
        "macos" => home.join("Library/Android/sdk"),
        "windows" => home.join("AppData/Local/Android/Sdk"),
        _ => home.join("Android/Sdk"),
    });
    [from_env, default].into_iter().flatten().find(|sdk| emulator_in(sdk).is_file())
}

pub fn emulator_in(sdk: &Path) -> PathBuf {
    sdk.join("emulator").join(exe("emulator"))
}
