//! `z3d build`: exporting a game for a platform. Each platform lives in its own module.

pub mod ios;
pub mod macos;

use std::fs;
use std::path::Path;

use crate::Target;
use crate::engine::{Engine, Project, Result, read_manifest};

/// The app's identity: `display_name`, `bundle_id` and `orientation` from the game's
/// `z3d.toml`, and its version from `Cargo.toml`.
pub struct AppInfo {
    /// The name people see, such as "My Game".
    pub display_name: String,
    /// The reverse-domain identifier platforms use to tell apps apart, such as
    /// `com.yourstudio.my-game`.
    pub bundle_id: String,
    /// True when no bundle_id was set and a placeholder is used.
    pub placeholder_bundle_id: bool,
    pub version: String,
    /// The program's file name: the package name.
    pub executable: String,
    /// Which ways a phone or tablet can be held.
    pub orientation: Orientation,
}

/// Which ways a phone or tablet can be held while playing: `orientation` under `[mobile]`
/// in `z3d.toml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    /// Sideways, either way round.
    Landscape,
    /// Upright.
    Portrait,
    /// Turns with the device.
    Any,
}

impl Orientation {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "landscape" => Ok(Orientation::Landscape),
            "portrait" => Ok(Orientation::Portrait),
            "any" => Ok(Orientation::Any),
            other => Err(format!(
                "orientation `{other}` in z3d.toml isn't valid. Use \"landscape\", \"portrait\" or \"any\"."
            )),
        }
    }
}

impl AppInfo {
    /// The game's name, identifier and orientation from `z3d.toml`, and its version from
    /// Cargo.toml.
    pub fn read(project: &Project) -> Result<Self> {
        let settings = crate::settings::Settings::read(project)?;
        let manifest = read_manifest(&project.dir.join("Cargo.toml"))?;
        let display_name = settings.app.display_name.clone().unwrap_or_else(|| title_case(&project.name));
        let (bundle_id, placeholder_bundle_id) = match settings.app.bundle_id.clone() {
            Some(id) if !id.starts_with("com.example.") => (id, false),
            Some(id) => (id, true),
            None => (format!("com.example.{}", project.name.replace('_', "-")), true),
        };
        check_bundle_id(&bundle_id)?;
        let version = manifest
            .get("package")
            .and_then(|p| p.get("version"))
            .and_then(|v| v.as_str())
            .unwrap_or("0.1.0")
            .to_string();
        let orientation = match settings.mobile.orientation.as_deref() {
            Some(value) => Orientation::parse(value)?,
            None => Orientation::Any,
        };
        Ok(AppInfo {
            display_name,
            bundle_id,
            placeholder_bundle_id,
            version,
            executable: project.name.clone(),
            orientation,
        })
    }
}

/// "my-game" → "My Game".
pub fn title_case(name: &str) -> String {
    name.split(['-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn check_bundle_id(id: &str) -> Result<()> {
    let valid = !id.is_empty()
        && id.contains('.')
        && id.split('.').all(|part| !part.is_empty())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if valid {
        Ok(())
    } else {
        Err(format!(
            "bundle_id `{id}` in z3d.toml isn't valid. Use letters, digits, `-` and dots, \
             like `com.yourstudio.my-game`."
        ))
    }
}

/// Link-time optimisation levels, as `--lto` takes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Lto {
    /// Cargo's default: no whole-game optimisation.
    Off,
    /// Whole-game optimisation, the balanced variant.
    Thin,
    /// The most thorough variant; builds much slower.
    Fat,
}

/// What to do on a fatal error, as `--panic` takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Panic {
    /// Stop at once (smaller game).
    Abort,
    /// Unwind and clean up (Rust's default).
    Unwind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum OnOff {
    On,
    Off,
}

/// Size optimisations chosen for one build with flags. `None` means "use the project's
/// `[profile.release]` setting, or Cargo's default".
#[derive(Clone, Copy, Debug, Default)]
pub struct OptimisationFlags {
    pub strip: Option<OnOff>,
    pub lto: Option<Lto>,
    pub codegen_units: Option<u32>,
    pub panic: Option<Panic>,
}

/// The optimisations a build actually uses, after flags and the project's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Optimisations {
    pub strip: bool,
    pub lto: Lto,
    pub codegen_units: u32,
    pub panic: Panic,
}

impl OptimisationFlags {
    /// Combines the flags with the project's `[profile.release]`: a flag wins over the
    /// project, and the project wins over Cargo's defaults.
    pub fn resolve(&self, release_profile: Option<&toml::Value>) -> Optimisations {
        let setting = |key: &str| release_profile.and_then(|p| p.get(key));
        let project_strip = setting("strip").map(|v| match v {
            toml::Value::Boolean(b) => *b,
            // Only removing symbols counts as on; "debuginfo" is Cargo's own default.
            toml::Value::String(s) => s == "symbols",
            _ => false,
        });
        let project_lto = setting("lto").map(|v| match v {
            toml::Value::Boolean(true) => Lto::Fat,
            toml::Value::String(s) if s == "fat" => Lto::Fat,
            toml::Value::String(s) if s == "thin" => Lto::Thin,
            _ => Lto::Off,
        });
        let project_units = setting("codegen-units").and_then(|v| v.as_integer()).map(|n| n as u32);
        let project_panic = setting("panic").and_then(|v| v.as_str()).map(|s| {
            if s == "abort" { Panic::Abort } else { Panic::Unwind }
        });
        Optimisations {
            strip: self.strip.map(|s| s == OnOff::On).or(project_strip).unwrap_or(false),
            lto: self.lto.or(project_lto).unwrap_or(Lto::Off),
            codegen_units: self.codegen_units.or(project_units).unwrap_or(16),
            panic: self.panic.or(project_panic).unwrap_or(Panic::Unwind),
        }
    }

    /// `--config` arguments that apply the flags to Cargo's release profile.
    pub fn cargo_args(&self) -> Vec<String> {
        let mut settings = Vec::new();
        if let Some(strip) = self.strip {
            // Off means Cargo's default, which still drops debug info but keeps symbols;
            // `strip = false` would keep everything and make the game bigger than default.
            let value = if strip == OnOff::On { "\"symbols\"" } else { "\"debuginfo\"" };
            settings.push(format!("profile.release.strip={value}"));
        }
        if let Some(lto) = self.lto {
            settings.push(match lto {
                Lto::Off => "profile.release.lto=false".to_string(),
                Lto::Thin => "profile.release.lto=\"thin\"".to_string(),
                Lto::Fat => "profile.release.lto=\"fat\"".to_string(),
            });
        }
        if let Some(units) = self.codegen_units {
            settings.push(format!("profile.release.codegen-units={units}"));
        }
        if let Some(panic) = self.panic {
            let value = if panic == Panic::Abort { "abort" } else { "unwind" };
            settings.push(format!("profile.release.panic=\"{value}\""));
        }
        settings.into_iter().flat_map(|s| ["--config".to_string(), s]).collect()
    }
}

impl Optimisations {
    /// "strip on, LTO off, codegen-units 1, panic abort"
    pub fn summary(&self) -> String {
        format!(
            "strip {}, LTO {}, codegen-units {}, panic {}",
            if self.strip { "on" } else { "off" },
            match self.lto {
                Lto::Off => "off",
                Lto::Thin => "thin",
                Lto::Fat => "fat",
            },
            self.codegen_units,
            if self.panic == Panic::Abort { "abort" } else { "unwind" },
        )
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "strip": self.strip,
            "lto": match self.lto { Lto::Off => "off", Lto::Thin => "thin", Lto::Fat => "fat" },
            "codegen_units": self.codegen_units,
            "panic": if self.panic == Panic::Abort { "abort" } else { "unwind" },
        })
    }
}

/// The game's `[profile.release]` table, if it has one.
pub fn release_profile(project: &Project) -> Result<Option<toml::Value>> {
    let manifest = read_manifest(&project.dir.join("Cargo.toml"))?;
    Ok(manifest.get("profile").and_then(|p| p.get("release")).cloned())
}

/// Copies a folder's contents, skipping macOS's `.DS_Store` files.
pub fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to).map_err(|e| format!("Couldn't create {}: {e}", to.display()))?;
    let entries = fs::read_dir(from).map_err(|e| format!("Couldn't read {}: {e}", from.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == ".DS_Store" {
            continue;
        }
        let (source, target) = (entry.path(), to.join(&name));
        if source.is_dir() {
            copy_dir(&source, &target)?;
        } else {
            fs::copy(&source, &target).map_err(|e| format!("Couldn't copy {}: {e}", source.display()))?;
        }
    }
    Ok(())
}

/// Escapes text for an XML file such as an Info.plist.
pub fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Copies one file, replacing an earlier copy.
pub fn copy_file(from: &Path, to: &Path) -> Result<()> {
    fs::copy(from, to).map(|_| ()).map_err(|e| format!("Couldn't copy {} to {}: {e}", from.display(), to.display()))
}

/// Total size of a file or folder, in bytes.
pub fn size_on_disk(path: &std::path::Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::read_dir(path)
            .map(|entries| entries.flatten().map(|e| size_on_disk(&e.path())).sum())
            .unwrap_or(0),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

/// Exports the game in or above the current folder. Returns z3d's exit code.
/// Which processors to build for on Windows and Linux, as `--arch` takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ArchChoice {
    /// 64-bit Intel and AMD processors: practically every PC, and the Steam Deck. Windows
    /// on ARM runs these too, through its built-in emulation.
    X64,
    /// 64-bit ARM processors (Windows on ARM laptops, ARM Linux), running natively.
    Arm64,
    /// Both, as two separate builds.
    Both,
}

/// Platform-specific choices for `z3d build`.
pub struct Choices {
    pub chip: Option<macos::Chip>,
    pub simulator: bool,
    pub arch: Option<ArchChoice>,
}

pub fn export(target: Target, choices: Choices, flags: OptimisationFlags, json: bool) -> Result<u8> {
    let Choices { chip, simulator, arch } = choices;
    if arch.is_some() && !matches!(target, Target::Windows | Target::Linux) {
        return Err("--arch only applies to --target windows and --target linux.".into());
    }
    if chip.is_some() && target != Target::Macos {
        return Err("--chip only applies to --target macos.".into());
    }
    if simulator && target != Target::Ios {
        return Err("--simulator only applies to --target ios.".into());
    }
    if flags.codegen_units == Some(0) {
        return Err("--codegen-units must be 1 or more.".into());
    }
    match target {
        Target::Macos => macos::export(chip, flags, json),
        Target::Ios => ios::export(simulator, flags, json),
        Target::Android => crate::android::export(flags, json),
        Target::Windows => crate::windows::export(arch, flags, json),
        Target::Linux => crate::linux::export(arch, flags, json),
        Target::Web => crate::web::export(flags, json),
    }
}

/// Installs the Rust targets `triples` into z3d's own Rust, if they're missing.
pub fn require_rust_targets(engine: &Engine, triples: &[&str], json: bool) -> Result<()> {
    crate::run::ensure_rust_targets(engine, triples, json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_cases_package_names() {
        assert_eq!(title_case("my-game"), "My Game");
        assert_eq!(title_case("space_shooter"), "Space Shooter");
        assert_eq!(title_case("Game2"), "Game2");
        assert_eq!(title_case("a--b"), "A B");
    }

    #[test]
    fn flags_win_over_the_project_and_the_project_over_cargo() {
        let project: toml::Value = toml::from_str(
            "strip = true\nlto = \"thin\"\ncodegen-units = 1\npanic = \"abort\"",
        )
        .unwrap();
        let none = OptimisationFlags::default();
        assert_eq!(none.resolve(Some(&project)).summary(), "strip on, LTO thin, codegen-units 1, panic abort");
        assert_eq!(none.resolve(None).summary(), "strip off, LTO off, codegen-units 16, panic unwind");

        let flags = OptimisationFlags { strip: Some(OnOff::Off), lto: Some(Lto::Fat), ..Default::default() };
        assert_eq!(flags.resolve(Some(&project)).summary(), "strip off, LTO fat, codegen-units 1, panic abort");
        assert_eq!(
            flags.cargo_args(),
            ["--config", "profile.release.strip=\"debuginfo\"", "--config", "profile.release.lto=\"fat\""]
        );
        assert!(none.cargo_args().is_empty());
    }

    #[test]
    fn reads_cargos_other_spellings() {
        let project: toml::Value = toml::from_str("strip = \"symbols\"\nlto = true\npanic = \"unwind\"").unwrap();
        let resolved = OptimisationFlags::default().resolve(Some(&project));
        assert!(resolved.strip);
        let cargo_default: toml::Value = toml::from_str("strip = \"debuginfo\"").unwrap();
        assert!(!OptimisationFlags::default().resolve(Some(&cargo_default)).strip);
        assert_eq!(resolved.lto, Lto::Fat);
        assert_eq!(resolved.panic, Panic::Unwind);
    }

    #[test]
    fn checks_bundle_ids() {
        assert!(check_bundle_id("com.yourstudio.my-game").is_ok());
        assert!(check_bundle_id("com.example.game2").is_ok());
        for bad in ["", "nodots", "com..game", "com.my game", "com.game_1", ".com.game"] {
            assert!(check_bundle_id(bad).is_err(), "{bad:?} should be rejected");
        }
    }
}
