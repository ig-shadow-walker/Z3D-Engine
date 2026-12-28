//! `z3d doctor`: reports what this machine is ready for, and the exact fix for anything
//! missing.
//!
//! The doctor only looks. It never installs or changes anything, and it avoids commands
//! that can open a prompt or start an install: it checks for Xcode before running Xcode's
//! tools (which otherwise offer to install them), checks Xcode's first-launch status before
//! touching the simulator tools (which otherwise run that setup), and never runs macOS's
//! placeholder `java`, which opens an install dialog.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::Target;
use crate::android::tools::AndroidTools;
use crate::engine::{Engine, LinkState, Project};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Present and working.
    Ok,
    /// Required and missing.
    Missing,
    /// Missing, but only needed for part of the work (a real device, the simulator).
    Optional,
    /// Not checked yet: the tool it depends on hasn't been chosen.
    NotChecked,
    /// Can't be done on this computer's operating system.
    NeedsMac,
}

impl Status {
    fn symbol(self) -> &'static str {
        match self {
            Status::Ok => "✓",
            Status::Missing | Status::NeedsMac => "✗",
            Status::Optional => "–",
            Status::NotChecked => "?",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Missing => "missing",
            Status::Optional => "optional",
            Status::NotChecked => "not_checked",
            Status::NeedsMac => "needs_mac",
        }
    }
}

#[derive(Debug)]
pub struct Check {
    /// What was checked, such as "Rust target aarch64-apple-ios".
    pub name: String,
    pub status: Status,
    /// What was found, or why an optional item matters.
    pub detail: Option<String>,
    /// The exact step that fixes it.
    pub fix: Option<String>,
}

impl Check {
    fn ok(name: impl Into<String>, detail: Option<String>) -> Self {
        Check { name: name.into(), status: Status::Ok, detail, fix: None }
    }
    fn missing(name: impl Into<String>, fix: impl Into<String>) -> Self {
        Check { name: name.into(), status: Status::Missing, detail: None, fix: Some(fix.into()) }
    }
    fn optional(name: impl Into<String>, why: impl Into<String>, fix: impl Into<String>) -> Self {
        Check {
            name: name.into(),
            status: Status::Optional,
            detail: Some(why.into()),
            fix: Some(fix.into()),
        }
    }
    fn not_checked(name: impl Into<String>, why: impl Into<String>) -> Self {
        Check { name: name.into(), status: Status::NotChecked, detail: Some(why.into()), fix: None }
    }
}

#[derive(Debug)]
pub struct Section {
    /// `engine`, `rust`, `game`, `connections`, or an export target such as `ios`.
    pub id: &'static str,
    pub title: String,
    pub checks: Vec<Check>,
}

impl Section {
    /// Ready when nothing required is missing or unknown.
    pub fn ready(&self) -> bool {
        self.checks.iter().all(|c| matches!(c.status, Status::Ok | Status::Optional))
    }

    fn verdict(&self) -> &'static str {
        if self.checks.iter().any(|c| c.status == Status::NeedsMac) {
            "needs a Mac"
        } else if self.ready() {
            "ready"
        } else {
            "not ready"
        }
    }
}

const ALL_TARGETS: [Target; 6] = [Target::Macos, Target::Ios, Target::Android, Target::Windows, Target::Linux, Target::Web];

/// Runs the checks and prints the report. Returns z3d's exit code: 1 if the engine or
/// Rust isn't ready, or if `only` names a target that isn't ready; otherwise 0.
pub fn doctor(only: Option<Target>, json: bool) -> u8 {
    let sections = collect(only);
    if json {
        crate::run::emit(report_json(&sections));
    } else {
        print!("{}", report_text(&sections));
    }
    exit_code(&sections, only)
}

fn collect(only: Option<Target>) -> Vec<Section> {
    let (engine_section, engine) = engine_section();
    let (rust_section, rust) = rust_section(engine.as_ref());
    let mut sections = vec![engine_section, rust_section];
    if let Some(computer) = computer_section(engine.as_ref()) {
        sections.push(computer);
    }
    if let Some(game) = engine.as_ref().and_then(game_section) {
        sections.push(game);
    }
    // The optional services belong to the whole report, not to a check of one export target.
    if only.is_none() {
        sections.push(connections_section());
    }
    for target in ALL_TARGETS {
        if only.is_none_or(|t| t == target) {
            sections.push(target_section(target, &rust, engine.as_ref()));
        }
    }
    sections
}

pub fn exit_code(sections: &[Section], only: Option<Target>) -> u8 {
    let basics_ready = sections
        .iter()
        .filter(|s| s.id == "engine" || s.id == "rust")
        .all(Section::ready);
    let target_ready = only.is_none_or(|target| {
        sections.iter().any(|s| s.id == target.name() && s.ready())
    });
    if basics_ready && target_ready { 0 } else { 1 }
}

// ---------- Engine, Rust and the current game ----------

fn engine_section() -> (Section, Option<Engine>) {
    // In a game's folder, the engine that game is built with.
    let game = std::env::current_dir().ok().and_then(|cwd| crate::engine::Project::find(&cwd).ok()).filter(|p| !crate::threejs::is_game(&p.dir));
    let found = match &game {
        Some(game) => Engine::find_for_game(&game.dir),
        None => Engine::find(),
    };
    let (checks, engine) = match found {
        Ok(engine) => {
            let fork_name = format!("Bevy fork {}", engine.bevy_version);
            let fork = match engine.fork_problem() {
                Some(problem) => Check::missing(fork_name, problem),
                None => {
                    let branch = engine.fork_branch().map(|b| format!(", branch {b}")).unwrap_or_default();
                    Check::ok(fork_name, Some(format!("{}{branch}", engine.bevy_fork.display())))
                }
            };
            let kind = if crate::bundle::is_bundle(&engine) { "installed engine" } else { "development checkout" };
            (
                vec![
                    Check::ok(format!("z3d_engine {}", engine.version), Some(format!("{}, {kind}", engine.root.display()))),
                    fork,
                ],
                Some(engine),
            )
        }
        Err(message) => (vec![Check::missing("Z3D engine", message)], None),
    };
    (Section { id: "engine", title: "Engine".into(), checks }, engine)
}

/// z3d's own Rust, for the target checks to build on.
struct Rust {
    private: Option<crate::rust::PrivateRust>,
}

impl Rust {
    fn has_target(&self, triple: &str) -> bool {
        self.private.as_ref().is_some_and(|r| r.target_installed(triple))
    }
}

/// z3d's own Rust (in ~/.z3d/rust). It installs itself the first time a game is built, so
/// not having it yet doesn't block anything.
fn rust_section(engine: Option<&Engine>) -> (Section, Rust) {
    let mut checks = Vec::new();
    let private = engine.and_then(|e| crate::rust::PrivateRust::new(e).ok());
    match &private {
        Some(rust) if rust.installed() => checks.push(Check::ok(
            format!("Rust {} (z3d's own)", rust.version),
            Some(rust.home.display().to_string()),
        )),
        Some(rust) => checks.push(Check::optional(
            format!("Rust {} (z3d's own)", rust.version),
            "installed by z3d the first time you build a game",
            "z3d toolchain update",
        )),
        None if engine.is_some() => checks.push(Check::missing(
            "Rust version",
            "the engine's toolchain.toml is missing or invalid",
        )),
        None => {}
    }
    if let Some(cache) = engine.and_then(|e| crate::cache::BuildCache::locate(e).ok()) {
        checks.push(if crate::cache::BuildCache::switched_off() {
            Check::optional(cache.name(), format!("switched off with {}", crate::cache::SWITCH_VAR), format!("unset {}", crate::cache::SWITCH_VAR))
        } else if cache.installed() {
            Check::ok(cache.name(), Some(cache.data().display().to_string()))
        } else {
            Check::optional(cache.name(), "installed by z3d the first time you build a game", "z3d toolchain update")
        });
    }
    (Section { id: "rust", title: "Rust".into(), checks }, Rust { private })
}

/// What every build on this computer needs besides Rust (see host.rs). z3d sets it up the
/// first time anything is built, so not having it yet doesn't block anything.
fn computer_section(engine: Option<&Engine>) -> Option<Section> {
    let pieces = crate::host::pieces(engine?).ok()?;
    if pieces.is_empty() {
        return None;
    }
    let checks = pieces
        .into_iter()
        .map(|piece| {
            if piece.installed {
                Check::ok(piece.name, None)
            } else {
                Check::optional(piece.name, "installed by z3d the first time you build a game", "z3d setup")
            }
        })
        .collect();
    Some(Section { id: "computer", title: format!("This computer ({})", crate::host::name()), checks })
}

/// The game in or above the current folder, if there is one.
fn game_section(engine: &Engine) -> Option<Section> {
    let cwd = env::current_dir().ok()?;
    let project = Project::find(&cwd).ok()?;
    let check = match project.link_state(engine) {
        Ok((LinkState::UpToDate, _, _)) => Check::ok("Linked to the engine", Some(project.dir.display().to_string())),
        Ok((LinkState::Missing | LinkState::Outdated, _, _)) => Check::optional(
            "Linked to the engine",
            "not linked to the engine here yet; `z3d run` links it automatically",
            "z3d link",
        ),
        Ok((LinkState::WrittenBySomeoneElse, _, _)) => Check::missing(
            "Linked to the engine",
            ".cargo/config.toml wasn't written by z3d. Move your settings elsewhere or delete it, then run `z3d link`",
        ),
        Err(message) => Check::missing("Linked to the engine", message),
    };
    Some(Section { id: "game", title: format!("Game: {}", project.name), checks: vec![check] })
}

/// The optional services the engine can use (no network: only whether one is set up).
fn connections_section() -> Section {
    let check = match crate::zetta::login::status_value(None, false) {
        Ok(v) if v["connected"] == true => Check::ok("Zetta 3D", Some(format!("connected as {}", v["email"].as_str().unwrap_or("your account")))),
        _ => Check::optional("Zetta 3D", "optional, recommended: lets agents make 3D models, pictures and textures for games", "z3d connect zetta"),
    };
    let mut checks = vec![check];
    // The own-key alternatives show only once someone has connected one: Zetta 3D is the one suggested.
    for provider in crate::providers::Provider::ALL {
        let v = crate::providers::status_value(provider, false);
        if v["connected"] == true {
            checks.push(Check::ok(provider.name(), Some(format!("connected with your key {}", v["key"].as_str().unwrap_or("")))));
        }
    }
    Section { id: "connections", title: "Connections".into(), checks }
}

// ---------- Export targets ----------

fn target_section(target: Target, rust: &Rust, engine: Option<&Engine>) -> Section {
    let checks = match target {
        Target::Macos => macos_checks(rust),
        Target::Ios => ios_checks(rust, engine),
        Target::Android => android_checks(engine),
        Target::Windows => windows_checks(engine),
        Target::Linux => linux_checks(engine),
        Target::Web => web_checks(rust),
    };
    let title = match target {
        Target::Macos => "macOS",
        Target::Ios => "iOS",
        Target::Android => "Android",
        Target::Windows => "Windows",
        Target::Linux => "Linux",
        Target::Web => "Web",
    };
    Section { id: target.name(), title: title.into(), checks }
}

/// A Rust target in z3d's own Rust. z3d adds missing targets when a build needs them.
fn rust_target(rust: &Rust, triple: &str, what: &str) -> Check {
    let name = format!("Rust target {triple}");
    if rust.has_target(triple) {
        Check::ok(name, Some(what.to_string()))
    } else {
        Check::optional(name, format!("for {what}; added by z3d the first time a build needs it"), "z3d toolchain update")
    }
}

/// The active Apple developer folder, if Xcode or its command-line tools are installed.
fn apple_developer_dir() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let dir = PathBuf::from(output(Command::new("xcode-select").arg("-p"))?);
    dir.is_dir().then_some(dir)
}

fn is_full_xcode(dir: &Path) -> bool {
    dir.to_string_lossy().contains(".app/Contents/Developer")
}

fn macos_checks(rust: &Rust) -> Vec<Check> {
    if !cfg!(target_os = "macos") {
        return vec![Check {
            name: "A Mac".into(),
            status: Status::NeedsMac,
            detail: Some("Apple only allows macOS apps to be built on a Mac".into()),
            fix: None,
        }];
    }
    let mut checks = Vec::new();
    match apple_developer_dir() {
        Some(dir) if is_full_xcode(&dir) => {
            let version = output(Command::new("xcodebuild").arg("-version"))
                .and_then(|v| v.lines().next().map(str::to_string))
                .unwrap_or_else(|| "Xcode".into());
            checks.push(Check::ok(version, Some(dir.display().to_string())));
        }
        Some(dir) => checks.push(Check::ok("Xcode command-line tools", Some(dir.display().to_string()))),
        None => checks.push(Check::missing(
            "Xcode or its command-line tools",
            "Install Xcode from the App Store, or just the command-line tools with `xcode-select --install`",
        )),
    }
    if apple_developer_dir().is_some() {
        match output(Command::new("xcrun").args(["--sdk", "macosx", "--show-sdk-version"])) {
            Some(version) => checks.push(Check::ok(format!("macOS SDK {version}"), None)),
            None => checks.push(Check::missing("macOS SDK", "Reinstall Xcode or its command-line tools")),
        }
    }
    checks.push(rust_target(rust, "aarch64-apple-darwin", "Apple Silicon Macs"));
    checks.push(rust_target(rust, "x86_64-apple-darwin", "Intel Macs"));
    checks
}

fn ios_checks(rust: &Rust, engine: Option<&Engine>) -> Vec<Check> {
    if !cfg!(target_os = "macos") {
        return vec![Check {
            name: "A Mac with Xcode".into(),
            status: Status::NeedsMac,
            detail: Some("Apple only allows iOS apps to be built on a Mac".into()),
            fix: None,
        }];
    }
    let mut checks = Vec::new();
    let developer_dir = apple_developer_dir();
    let xcode = developer_dir.as_deref().filter(|dir| is_full_xcode(dir));
    match (&developer_dir, xcode) {
        (_, Some(dir)) => {
            let version = output(Command::new("xcodebuild").arg("-version"))
                .and_then(|v| v.lines().next().map(str::to_string))
                .unwrap_or_else(|| "Xcode".into());
            checks.push(Check::ok(version, Some(dir.display().to_string())));
        }
        (Some(_), None) => checks.push(Check::missing(
            "Xcode",
            "Only the command-line tools are installed, and iOS needs full Xcode. Install Xcode \
             from the App Store, then run `sudo xcode-select -s /Applications/Xcode.app`",
        )),
        (None, None) => checks.push(Check::missing("Xcode", "Install Xcode from the App Store")),
    }

    let first_launch_done = xcode.is_some()
        && succeeds(Command::new("xcodebuild").arg("-checkFirstLaunchStatus"));
    if xcode.is_some() {
        if first_launch_done {
            checks.push(Check::ok("Xcode first-launch setup", None));
        } else {
            checks.push(Check::missing(
                "Xcode first-launch setup",
                "Open Xcode once, or run `xcodebuild -runFirstLaunch` (it may ask for your password)",
            ));
        }
        match output(Command::new("xcrun").args(["--sdk", "iphoneos", "--show-sdk-version"])) {
            Some(version) => checks.push(Check::ok(format!("iOS SDK {version}"), None)),
            None => checks.push(Check::missing("iOS SDK", "Reinstall Xcode")),
        }
    }

    checks.push(rust_target(rust, crate::export::ios::DEVICE.triple, "iPhones and iPads"));
    checks.push(rust_target(rust, crate::export::ios::SIMULATOR.triple, "the iOS Simulator on this Mac"));
    if let Some(engine) = engine {
        match (engine.ios_problem(), &engine.winit_fork) {
            (Some(problem), _) => checks.push(Check::missing("Patched winit", problem)),
            (None, Some(fork)) => checks.push(Check::ok(
                format!("Patched winit {}", fork.version),
                Some(fork.path.display().to_string()),
            )),
            (None, None) => {}
        }
    }

    // The simulator tools would run Xcode's first-launch setup themselves, so only ask
    // them once that's done.
    if first_launch_done {
        match ios_simulator_runtime() {
            Some(version) => checks.push(Check::ok(format!("iOS Simulator runtime {version}"), None)),
            None => checks.push(Check::optional(
                "iOS Simulator runtime",
                "needed to test in the iOS Simulator",
                "xcodebuild -downloadPlatform iOS",
            )),
        }
    }
    match signing_identities() {
        Some(0) | None => checks.push(Check::optional(
            "Code-signing certificate",
            "needed to run on a real iPhone",
            "Sign in with your Apple ID in Xcode > Settings > Accounts",
        )),
        Some(count) => checks.push(Check::ok(
            "Code-signing certificate",
            Some(format!("{count} signing identit{} found", if count == 1 { "y" } else { "ies" })),
        )),
    }
    checks
}

/// The newest installed and usable iOS Simulator runtime's version.
fn ios_simulator_runtime() -> Option<String> {
    let list = output(Command::new("xcrun").args(["simctl", "list", "runtimes", "-j"]))?;
    let list: Value = serde_json::from_str(&list).ok()?;
    list["runtimes"]
        .as_array()?
        .iter()
        .filter(|r| r["isAvailable"] == true)
        .filter(|r| r["platform"] == "iOS" || r["identifier"].as_str().is_some_and(|id| id.contains(".iOS-")))
        .filter_map(|r| r["version"].as_str().map(str::to_string))
        .max_by(|a, b| version_key(a).cmp(&version_key(b)))
}

fn version_key(version: &str) -> Vec<u32> {
    version.split('.').filter_map(|part| part.parse().ok()).collect()
}

/// How many valid code-signing identities the keychain holds.
fn signing_identities() -> Option<usize> {
    let text = output(Command::new("security").args(["find-identity", "-v", "-p", "codesigning"]))?;
    let summary = text.lines().last()?.trim();
    summary.split_whitespace().next()?.parse().ok()
}

/// The Android tools z3d installs for itself, and where games are tested. It doesn't look
/// for connected phones: that would start adb's background server, and doctor only looks.
fn android_checks(engine: Option<&Engine>) -> Vec<Check> {
    let Some(tools) = engine.and_then(|e| AndroidTools::locate(e).ok()) else {
        return vec![Check::not_checked("Android tools", "needs the engine to be found first")];
    };
    let fix = "Installed by z3d the first time you build or run a game for Android, or now with \
               `z3d setup android` (it shows Google's SDK license to accept)";
    let mut checks: Vec<Check> = tools
        .pieces()
        .into_iter()
        .map(|piece| if piece.installed { Check::ok(piece.name, None) } else { Check::missing(piece.name, fix) })
        .collect();
    match crate::android::saved_test_choice() {
        Some(choice) => checks.push(Check::ok(format!("Testing on: {choice}"), Some("change it with --device".into()))),
        None => checks.push(Check::optional(
            "Where to test",
            "asked the first time you run a game for Android",
            "z3d run --target android --device phone (or emulator)",
        )),
    }
    if crate::android::tools::android_studio_sdk().is_some() {
        checks.push(Check::ok("Android emulator (Android Studio)", None));
    } else {
        checks.push(Check::optional(
            "Android emulator",
            "only needed to test without a phone",
            "Install Android Studio and create a virtual phone in its Device Manager",
        ));
    }
    checks
}

/// The Windows build tools z3d installs for itself, on any computer: xwin, Microsoft's
/// libraries and the Rust targets.
fn windows_checks(engine: Option<&Engine>) -> Vec<Check> {
    use crate::windows::tools::{ARM64, WindowsTools, X64};
    let Some(tools) = engine.and_then(|e| WindowsTools::locate(e).ok()) else {
        return vec![Check::not_checked("Windows tools", "needs the engine to be found first")];
    };
    let fix = "Installed by z3d the first time a build needs them, or now with `z3d setup windows` \
               (it shows Microsoft's license to accept)";
    let mut checks: Vec<Check> = tools
        .pieces(&[&X64])
        .into_iter()
        .map(|piece| if piece.installed { Check::ok(piece.name, None) } else { Check::missing(piece.name, fix) })
        .collect();
    for piece in tools.pieces(&[&ARM64]).into_iter().filter(|p| p.name.contains("aarch64") || p.name.contains("arm64")) {
        checks.push(if piece.installed {
            Check::ok(piece.name, Some("for Windows on ARM".into()))
        } else {
            Check::optional(piece.name, "only for --arch arm64", "z3d setup windows")
        });
    }
    checks
}

/// The Linux build tools z3d installs for itself: Zig, Linux's audio and device
/// libraries, and the Rust targets.
fn linux_checks(engine: Option<&Engine>) -> Vec<Check> {
    use crate::linux::tools::{ARM64, LinuxTools, X64};
    let Some(tools) = engine.and_then(|e| LinuxTools::locate(e).ok()) else {
        return vec![Check::not_checked("Linux tools", "needs the engine to be found first")];
    };
    let fix = "Installed by z3d the first time a build needs them, or now with `z3d setup linux`";
    let mut checks: Vec<Check> = tools
        .pieces(&[&X64])
        .into_iter()
        .map(|piece| if piece.installed { Check::ok(piece.name, None) } else { Check::missing(piece.name, fix) })
        .collect();
    for piece in tools.pieces(&[&ARM64]).into_iter().filter(|p| p.name.contains("arm64") || p.name.contains("aarch64")) {
        checks.push(if piece.installed {
            Check::ok(piece.name, Some("for ARM Linux".into()))
        } else {
            Check::optional(piece.name, "only for --arch arm64", "z3d setup linux")
        });
    }
    checks
}

/// The web: three.js games need Node.js and z3d's browser tools; Z3D games exported to the
/// web need the WebAssembly target and wasm-bindgen (added the first time a build needs them).
fn web_checks(rust: &Rust) -> Vec<Check> {
    let mut checks = Vec::new();
    match crate::threejs::node_version() {
        Some(version) => checks.push(Check::ok("Node.js", Some(format!("{version}, for three.js games")))),
        None => checks.push(Check::missing("Node.js 20.19 or later", "for three.js games: install it from https://nodejs.org (or a package manager)")),
    }
    if crate::threejs::tools_installed() {
        checks.push(Check::ok("Playwright and its Chromium", Some("z3d's tools for three.js games".into())));
    } else {
        checks.push(Check::optional("Playwright and its Chromium", "z3d's tools for three.js games; installed the first time a command needs them", "z3d setup web"));
    }
    checks.push(rust_target(rust, "wasm32-unknown-unknown", "Z3D games exported to the web"));
    if crate::web::bindgen_installed() {
        checks.push(Check::ok("wasm-bindgen", Some("for Z3D games exported to the web".into())));
    } else {
        checks.push(Check::optional("wasm-bindgen", "for Z3D games exported to the web; built the first time a web build needs it", "z3d build --target web"));
    }
    checks
}

// ---------- Running commands without side effects ----------

/// Runs a command with no input and returns its trimmed stdout if it succeeded.
fn output(command: &mut Command) -> Option<String> {
    let out = command.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn succeeds(command: &mut Command) -> bool {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

// ---------- Reports ----------

pub fn report_text(sections: &[Section]) -> String {
    let mut text = String::new();
    let width = sections.iter().map(|s| s.title.chars().count()).max().unwrap_or(0).max(12) + 2;
    for section in sections {
        text.push_str(&format!("{:<width$}{}\n", section.title, section.verdict()));
        for check in &section.checks {
            text.push_str(&format!("  {} {}", check.status.symbol(), check.name));
            if let Some(detail) = &check.detail {
                text.push_str(&format!("  ({detail})"));
            }
            text.push('\n');
            if let Some(fix) = &check.fix {
                text.push_str(&format!("      fix: {fix}\n"));
            }
        }
        text.push('\n');
    }
    let (ready, not_ready) = target_summary(sections);
    if !ready.is_empty() || !not_ready.is_empty() {
        let list = |ids: &[&str]| if ids.is_empty() { "none".to_string() } else { ids.join(", ") };
        text.push_str(&format!("Ready to export for: {}.\n", list(&ready)));
        if !not_ready.is_empty() {
            text.push_str(&format!("Not ready yet: {}.\n", list(&not_ready)));
        }
    }
    text
}

fn target_summary(sections: &[Section]) -> (Vec<&'static str>, Vec<&'static str>) {
    let basics_ready = sections
        .iter()
        .filter(|s| s.id == "engine" || s.id == "rust")
        .all(Section::ready);
    let targets = sections.iter().filter(|s| ALL_TARGETS.iter().any(|t| t.name() == s.id));
    let (ready, not_ready): (Vec<_>, Vec<_>) = targets.partition(|s| basics_ready && s.ready());
    (ready.iter().map(|s| s.id).collect(), not_ready.iter().map(|s| s.id).collect())
}

pub fn report_json(sections: &[Section]) -> Value {
    let (ready, not_ready) = target_summary(sections);
    json!({
        "event": "doctor",
        "sections": sections.iter().map(|section| json!({
            "id": section.id,
            "title": section.title,
            "ready": section.ready(),
            "checks": section.checks.iter().map(|check| json!({
                "name": check.name,
                "status": check.status.id(),
                "detail": check.detail,
                "fix": check.fix,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "ready_targets": ready,
        "not_ready_targets": not_ready,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(id: &'static str, statuses: &[Status]) -> Section {
        Section {
            id,
            title: id.into(),
            checks: statuses
                .iter()
                .map(|&status| Check { name: "x".into(), status, detail: None, fix: None })
                .collect(),
        }
    }

    #[test]
    fn optional_items_dont_block_readiness_but_unknown_ones_do() {
        assert!(section("ios", &[Status::Ok, Status::Optional]).ready());
        assert!(!section("ios", &[Status::Ok, Status::Missing]).ready());
        assert!(!section("windows", &[Status::Ok, Status::NotChecked]).ready());
        assert!(!section("ios", &[Status::NeedsMac]).ready());
        assert_eq!(section("ios", &[Status::NeedsMac]).verdict(), "needs a Mac");
    }

    #[test]
    fn exit_code_follows_the_basics_and_the_requested_target() {
        let ok = || vec![section("engine", &[Status::Ok]), section("rust", &[Status::Ok])];

        let mut sections = ok();
        sections.push(section("macos", &[Status::Ok]));
        sections.push(section("ios", &[Status::Missing]));
        assert_eq!(exit_code(&sections, None), 0);
        assert_eq!(exit_code(&sections, Some(Target::Macos)), 0);
        assert_eq!(exit_code(&sections, Some(Target::Ios)), 1);

        let broken = vec![section("engine", &[Status::Ok]), section("rust", &[Status::Missing])];
        assert_eq!(exit_code(&broken, None), 1);
    }

    #[test]
    fn targets_count_as_ready_only_when_the_basics_are() {
        let sections = vec![
            section("engine", &[Status::Ok]),
            section("rust", &[Status::Missing]),
            section("macos", &[Status::Ok]),
        ];
        let (ready, not_ready) = target_summary(&sections);
        assert!(ready.is_empty());
        assert_eq!(not_ready, ["macos"]);
    }

    #[test]
    fn text_report_shows_fixes_under_their_check() {
        let sections = vec![Section {
            id: "ios",
            title: "iOS".into(),
            checks: vec![
                Check::ok("Xcode 27.2", None),
                Check::missing("Rust target aarch64-apple-ios", "rustup target add aarch64-apple-ios"),
            ],
        }];
        let text = report_text(&sections);
        assert!(text.contains("iOS           not ready\n"), "{text}");
        assert!(text.contains("  ✓ Xcode 27.2\n"), "{text}");
        assert!(text.contains("  ✗ Rust target aarch64-apple-ios\n      fix: rustup target add aarch64-apple-ios\n"), "{text}");
        assert!(text.contains("Ready to export for: none.\nNot ready yet: ios.\n"), "{text}");
    }

    #[test]
    fn reads_version_numbers_in_order() {
        assert!(version_key("27.10") > version_key("27.2"));
        assert!(version_key("28.0.12433566") > version_key("27.2.12479018"));
    }
}
