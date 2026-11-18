//! `z3d`: the command developers and agents use to create, run, check and export Z3D games.

mod android;
mod build_folder;
mod bundle;
mod cache;
mod doctor;
mod download;
mod engine;
mod export;
mod host;
mod new;
mod release;
mod release_build;
mod run;
mod rust;
mod simulator;
mod toolchain;
mod toolchain_cmd;
mod linux;
mod windows;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

use engine::{Engine, Project};

#[derive(Parser)]
#[command(name = "z3d", version, about = "Create, run and export Z3D games.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a new game project in a new folder, linked to the engine.
    New {
        /// Folder to create. The game is named after it, for example `my-game`.
        path: PathBuf,
    },
    /// Build the game in the current folder with the engine's Rust version, then start it.
    ///
    /// Compiler errors are listed with their file, line and fix suggestions. z3d exits
    /// with the game's own exit code, or 1 if the build failed.
    Run {
        /// Build with full optimisation, as for a release.
        #[arg(long)]
        release: bool,
        /// Where to run: this computer (the default), `ios` for the iOS Simulator, or
        /// `android` for an Android phone or the emulator.
        #[arg(long, value_enum)]
        target: Option<Target>,
        /// For --target ios: the Simulator device, by name (such as "iPad Air 11-inch (M4)")
        /// or UDID; defaults to a running one, otherwise the newest iPhone. For --target
        /// android: `phone` or `emulator` (remembered for next time), or a device's serial.
        #[arg(long, value_name = "NAME")]
        device: Option<String>,
        /// Print z3d's events (build result, game started, game exited) as JSON lines on
        /// stdout, for agents and tools. The game's own output goes to stderr.
        #[arg(long)]
        json: bool,
        /// Arguments passed to the game, after `--`.
        #[arg(last = true)]
        game_args: Vec<String>,
    },
    /// Export the game in the current folder for a platform.
    ///
    /// Builds an optimised release into the game's dist/ folder. For macOS, --chip chooses
    /// Apple Silicon, Intel or both (one app each); in a terminal z3d asks if it's left out.
    /// For iOS, one app runs on iPhone and iPad; --simulator builds it for the iOS Simulator.
    ///
    /// The size optimisations come from the game's [profile.release] in Cargo.toml. Each
    /// flag below overrides one of them for this build only.
    Build {
        /// Platform to export for.
        #[arg(long, value_enum)]
        target: Target,
        /// For macOS: which Macs to build for.
        #[arg(long, value_enum)]
        chip: Option<export::macos::Chip>,
        /// For iOS: build for the iOS Simulator instead of real iPhones and iPads.
        #[arg(long)]
        simulator: bool,
        /// For Windows and Linux: which processors to build for. Defaults to x64.
        #[arg(long, value_enum)]
        arch: Option<export::ArchChoice>,
        /// Remove debug symbols (much smaller; crash reports show addresses, not names).
        #[arg(long, value_enum)]
        strip: Option<export::OnOff>,
        /// Optimise the whole game as one piece (smaller, faster game; slower build).
        #[arg(long, value_enum)]
        lto: Option<export::Lto>,
        /// Units each library is split into while building: 1 gives the smallest, fastest
        /// game and the slowest build; 16 is Cargo's default.
        #[arg(long, value_name = "N")]
        codegen_units: Option<u32>,
        /// What a fatal error does: abort (smaller game) or unwind (Rust's default).
        #[arg(long, value_enum)]
        panic: Option<export::Panic>,
        /// Print z3d's events (build result, export finished) as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Report what this machine is ready for, with the exact fix for anything missing.
    ///
    /// Checks the engine, Rust, the game in the current folder (if any) and each export
    /// target. It only looks: nothing is installed or changed. Exits with 1 if the engine
    /// or Rust isn't ready, or if --target names a target that isn't ready.
    Doctor {
        /// Check only this export target.
        #[arg(long, value_enum)]
        target: Option<Target>,
        /// Print the report as one JSON object on stdout, for agents and tools.
        #[arg(long)]
        json: bool,
    },
    /// Install build tools ahead of the first build: this computer's, or a platform's.
    ///
    /// Without a platform, sets up z3d's own Rust and what every build on this computer
    /// needs (Apple's command-line tools on a Mac; Microsoft's libraries on Windows; Zig
    /// and Linux's libraries on Linux). With one, that platform's tools. Builds install
    /// what they need the first time anyway; this does it now. Android shows Google's
    /// terms for the SDK, and Windows Microsoft's license for its libraries, to accept.
    Setup {
        /// Platform to set up; leave out for this computer.
        #[arg(value_enum)]
        platform: Option<SetupPlatform>,
        /// Accept the platform's license without being asked, for setting up machines with
        /// scripts. Only use it if you've read and agree to the license.
        #[arg(long)]
        accept_licenses: bool,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// The tools z3d keeps in ~/.z3d: its own Rust, and each platform's build tools.
    ///
    /// Versions come from the engine's toolchain.toml, so games build the same way
    /// everywhere. z3d installs what's missing by itself when a build needs it.
    Toolchain {
        #[command(subcommand)]
        action: ToolchainAction,
    },
    /// The engine games are built with: install an engine bundle, or pack one.
    Engine {
        #[command(subcommand)]
        action: EngineAction,
    },
    /// Upgrade z3d to its newest release (or --to a version), with its engine and tools.
    Upgrade {
        /// The version to move to, such as 0.2.0. Defaults to the newest release.
        #[arg(long)]
        to: Option<String>,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Make a release of z3d and its engine in one folder, for uploading to GitHub (Mac only,
    /// from the engine's checkout).
    #[command(hide = true)]
    Release {
        /// Folder to write the release to (default: target/releases/v<version>).
        #[arg(long)]
        output: Option<PathBuf>,
        /// Build z3d only for these computers (such as macos-aarch64), to try things out.
        #[arg(long)]
        only: Vec<String>,
        /// Allow changes that aren't committed (the release won't match its Git commits).
        #[arg(long)]
        allow_uncommitted: bool,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Connect the game in the current folder to the engine on this machine.
    ///
    /// Rewrites the game's .cargo/config.toml so z3d_engine and every Bevy crate
    /// resolve to the engine and its Bevy fork here.
    Link,
}

#[derive(Subcommand)]
enum ToolchainAction {
    /// What's installed, its versions and how much disk it uses.
    List {
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Install the versions the engine wants: Rust, and the tools of every platform already
    /// set up on this computer.
    Update {
        /// Accept the platforms' licenses without being asked (see `z3d setup`).
        #[arg(long)]
        accept_licenses: bool,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Remove tool versions the engine no longer uses, leftover downloads, and what was
    /// compiled for games that no longer exist.
    Clean {
        /// Also empty the build cache (the shared build folder and sccache). Every game's
        /// next build then compiles the engine again.
        #[arg(long)]
        builds: bool,
        /// Only list what would be removed.
        #[arg(long)]
        dry_run: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum EngineAction {
    /// Install an engine bundle (a .tar.gz file or its URL) into ~/.z3d/engines/<version>.
    ///
    /// A download is checked against --sha256, or against the .sha256 file published
    /// next to it.
    Install {
        /// The bundle: a file, or an https:// URL.
        source: String,
        /// The bundle's SHA-256 checksum.
        #[arg(long)]
        sha256: Option<String>,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Pack the engine and its Bevy fork from their Git checkouts into a bundle, for a
    /// release. Writes z3d-engine-<version>.tar.gz and its .sha256 file.
    Pack {
        /// Folder to write the bundle to (default: the engine's target/engine-bundles).
        #[arg(long)]
        output: Option<std::path::PathBuf>,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum SetupPlatform {
    Android,
    Windows,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Target {
    Macos,
    Ios,
    Android,
    Windows,
    Linux,
}

impl Target {
    /// Whether this is the platform z3d itself is running on.
    fn is_this_computer(self) -> bool {
        match self {
            Target::Macos => cfg!(target_os = "macos"),
            Target::Windows => cfg!(windows),
            Target::Linux => cfg!(target_os = "linux"),
            Target::Ios | Target::Android => false,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Target::Macos => "macos",
            Target::Ios => "ios",
            Target::Android => "android",
            Target::Windows => "windows",
            Target::Linux => "linux",
        }
    }
}

fn main() -> ExitCode {
    // While Cargo cross-compiles for Linux, z3d also stands in for the C compiler,
    // linker and pkg-config (see linux::wrap). Those calls never reach the commands below.
    let args: Vec<String> = env::args().collect();
    if let Some(code) = linux::wrap::handle(&args) {
        return code;
    }
    // On a Mac, z3d also stands in for the linker of the Mac's own libraries (see cache.rs).
    if let Some(code) = cache::handle(&args) {
        return code;
    }
    release::remove_old_program();
    let mut json = false;
    let result = match Cli::parse().command {
        Command::Link => link().map(|()| 0),
        Command::New { path } => new_game(&path).map(|()| 0),
        Command::Run { release, target, device, json: as_json, game_args } => {
            json = as_json;
            let (ios, android) = match target {
                None => (false, false),
                Some(Target::Ios) => (true, false),
                Some(Target::Android) => (false, true),
                Some(other) if other.is_this_computer() => (false, false),
                Some(other) => {
                    return finish(Err(format!("`z3d run --target {}` is not implemented yet", other.name())), json);
                }
            };
            run::run(&run::RunOptions { release, json: as_json, ios, android, device, game_args })
        }
        Command::Build { target, chip, simulator, arch, strip, lto, codegen_units, panic, json: as_json } => {
            json = as_json;
            let flags = export::OptimisationFlags { strip, lto, codegen_units, panic };
            export::export(target, export::Choices { chip, simulator, arch }, flags, as_json)
        }
        Command::Doctor { target, json } => Ok(doctor::doctor(target, json)),
        Command::Toolchain { action } => match action {
            ToolchainAction::List { json: as_json } => {
                json = as_json;
                toolchain_cmd::list(as_json)
            }
            ToolchainAction::Update { accept_licenses, json: as_json } => {
                json = as_json;
                toolchain_cmd::update(accept_licenses, as_json)
            }
            ToolchainAction::Clean { builds, dry_run, json: as_json } => {
                json = as_json;
                toolchain_cmd::clean(builds, dry_run, as_json)
            }
        },
        Command::Release { output, only, allow_uncommitted, json: as_json } => {
            json = as_json;
            release_build::build(&release_build::Options { output, only, allow_uncommitted, json: as_json })
        }
        Command::Upgrade { to, json: as_json } => {
            json = as_json;
            release::upgrade(to, as_json)
        }
        Command::Engine { action } => match action {
            EngineAction::Install { source, sha256, json: as_json } => {
                json = as_json;
                bundle::install(&source, sha256, as_json)
            }
            EngineAction::Pack { output, json: as_json } => {
                json = as_json;
                bundle::pack(output, as_json)
            }
        },
        Command::Setup { platform, accept_licenses, json: as_json } => {
            json = as_json;
            match platform {
                None => host::setup(accept_licenses, as_json),
                Some(SetupPlatform::Android) => android::setup(accept_licenses, as_json),
                Some(SetupPlatform::Windows) => windows::setup(accept_licenses, as_json),
                Some(SetupPlatform::Linux) => linux::setup(as_json),
            }
        }
    };
    finish(result, json)
}

fn finish(result: engine::Result<u8>, json: bool) -> ExitCode {
    match result {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            if json {
                run::emit(serde_json::json!({ "event": "error", "message": message }));
            } else {
                eprintln!("error: {message}");
            }
            ExitCode::FAILURE
        }
    }
}

fn link() -> engine::Result<()> {
    let cwd = env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let engine = Engine::locate()?;
    let linked = project.link(&engine)?;
    println!(
        "{} {} to z3d_engine {} and Bevy {} ({} crates patched).",
        if linked.changed { "Linked" } else { "Already linked:" },
        project.name,
        engine.version,
        engine.bevy_version,
        linked.patched
    );
    println!("  Engine:    {}", engine.root.display());
    println!("  Bevy fork: {}", engine.bevy_fork.display());
    Ok(())
}

fn new_game(path: &std::path::Path) -> engine::Result<()> {
    let created = new::create(path)?;
    println!(
        "Created {} at {}",
        created.project.name,
        created.project.dir.display()
    );
    println!(
        "Linked to z3d_engine {} and Bevy {} ({} crates patched).",
        created.engine.version, created.engine.bevy_version, created.patched_crates
    );
    println!();
    println!("Next:");
    println!("  cd {}", path.display());
    println!("  z3d run");
    Ok(())
}
