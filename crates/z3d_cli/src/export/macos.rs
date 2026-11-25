//! `z3d build --target macos`: one Mac app per chip.
//!
//! Each app holds a single chip's program, so it's about half the size of a combined
//! ("universal") app. The layout is the standard Mac app bundle:
//!
//! ```text
//! dist/macos/<chip>/<Display Name>.app/
//!   Contents/Info.plist        the app's name, identifier, version, minimum macOS
//!   Contents/MacOS/<program>   the game
//!   Contents/Resources/assets/ the game's assets/ folder (the engine looks here)
//!   Contents/Resources/AppIcon.icns  the app icon, from the game's icon.png (if it has one)
//! ```

use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::ValueEnum;
use serde_json::json;

use super::{AppInfo, OptimisationFlags, copy_dir, release_profile, require_rust_targets, size_on_disk, xml_escape};
use crate::engine::{Project, Result};
use crate::run::{self, BuildProfile, emit};

/// Which Macs to build for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Chip {
    /// Macs with Apple chips (M1 and newer).
    AppleSilicon,
    /// Macs with Intel chips.
    Intel,
    /// Both, as two separate apps.
    Both,
}

/// One Mac chip family and how to build for it.
pub struct Arch {
    /// Folder name under dist/macos, and the `--chip` value.
    pub id: &'static str,
    pub label: &'static str,
    pub triple: &'static str,
    /// Oldest macOS the app runs on.
    pub min_macos: &'static str,
}

pub const APPLE_SILICON: Arch = Arch {
    id: "apple-silicon",
    label: "Apple Silicon",
    triple: "aarch64-apple-darwin",
    min_macos: "11.0",
};

pub const INTEL: Arch = Arch { id: "intel", label: "Intel", triple: "x86_64-apple-darwin", min_macos: "10.15" };

impl Chip {
    pub fn archs(self) -> Vec<&'static Arch> {
        match self {
            Chip::AppleSilicon => vec![&APPLE_SILICON],
            Chip::Intel => vec![&INTEL],
            Chip::Both => vec![&APPLE_SILICON, &INTEL],
        }
    }
}

const CHIP_HELP: &str = "Choose which Macs to build for with --chip: `apple-silicon` (M1 and newer), \
                         `intel`, or `both` (two separate apps).";

pub fn export(chip: Option<Chip>, flags: OptimisationFlags, json: bool) -> Result<u8> {
    if !cfg!(target_os = "macos") {
        return Err("Building for macOS needs a Mac: Apple only allows Mac apps to be built on a Mac.".into());
    }
    let chip = match chip {
        Some(chip) => chip,
        None => ask_chip(json)?,
    };
    let (project, engine) = run::prepare(json)?;
    let info = AppInfo::read(&project)?;
    let archs = chip.archs();
    require_rust_targets(&engine, &archs.iter().map(|a| a.triple).collect::<Vec<_>>(), json)?;
    if info.placeholder_bundle_id && !json {
        eprintln!(
            "Using the placeholder bundle identifier {}. Set your own under [app] \
             in z3d.toml: bundle_id = \"com.yourstudio.{}\"",
            info.bundle_id, project.name
        );
    }
    let optimisations = flags.resolve(release_profile(&project)?.as_ref());
    if !json {
        eprintln!("Optimisations: {}", optimisations.summary());
    }

    for arch in archs {
        if !json {
            eprintln!("Building {} for {} Macs...", info.display_name, arch.label);
        }
        let profile = BuildProfile {
            release: true,
            target: Some(arch.triple.to_string()),
            extra_args: flags.cargo_args(),
            env: Vec::new(),
            shared_library: false,
            final_args: Vec::new(),
            trim_reflection: true,
        };
        let outcome = run::build(&project, &engine, &profile, json)?;
        run::report_build(&outcome, json);
        if !outcome.success {
            return Ok(1);
        }
        let program = outcome
            .executable
            .ok_or_else(|| format!("The build finished, but Cargo didn't report a program for {}.", project.name))?;
        let app = bundle(&project, &info, arch, &program)?;
        sign(&app)?;
        let size = size_on_disk(&app);
        if json {
            emit(json!({
                "event": "export_finished",
                "target": "macos",
                "chip": arch.id,
                "app": app,
                "bundle_id": info.bundle_id,
                "size_bytes": size,
                "optimisations": optimisations.to_json(),
            }));
        } else {
            eprintln!("Built {} ({:.1} MB)", app.display(), size as f64 / 1_048_576.0);
        }
    }
    Ok(0)
}

/// Asks which Macs to build for. Only in a terminal: agents and scripts pass --chip, and
/// get told to when they don't, instead of a prompt nobody will answer.
fn ask_chip(json: bool) -> Result<Chip> {
    if json || !io::stdin().is_terminal() {
        return Err(CHIP_HELP.into());
    }
    let mut err = io::stderr();
    let _ = writeln!(
        err,
        "Which Macs should this build run on?\n  1) Apple Silicon (M1 and newer)\n  2) Intel\n  3) Both (two separate apps)"
    );
    let stdin = io::stdin();
    for _ in 0..3 {
        let _ = write!(err, "Choose 1, 2 or 3: ");
        let _ = err.flush();
        let mut answer = String::new();
        if stdin.lock().read_line(&mut answer).unwrap_or(0) == 0 {
            break;
        }
        match parse_chip_answer(&answer) {
            Some(chip) => return Ok(chip),
            None => continue,
        }
    }
    Err(CHIP_HELP.into())
}

fn parse_chip_answer(answer: &str) -> Option<Chip> {
    match answer.trim().to_ascii_lowercase().as_str() {
        "1" | "apple-silicon" | "apple silicon" => Some(Chip::AppleSilicon),
        "2" | "intel" => Some(Chip::Intel),
        "3" | "both" => Some(Chip::Both),
        _ => None,
    }
}

/// Assembles `dist/macos/<chip>/<Display Name>.app`, replacing an earlier build of it.
pub fn bundle(project: &Project, info: &AppInfo, arch: &Arch, program: &Path) -> Result<PathBuf> {
    let file_name = info.display_name.replace(['/', ':'], "-");
    let app = project.dir.join("dist/macos").join(arch.id).join(format!("{file_name}.app"));
    if app.exists() {
        fs::remove_dir_all(&app).map_err(|e| format!("Couldn't replace {}: {e}", app.display()))?;
    }
    let contents = app.join("Contents");
    let macos_dir = contents.join("MacOS");
    let resources = contents.join("Resources");
    for dir in [&macos_dir, &resources] {
        fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }

    let installed_program = macos_dir.join(&info.executable);
    fs::copy(program, &installed_program)
        .map_err(|e| format!("Couldn't copy the game into {}: {e}", app.display()))?;
    let icon = project.dir.join(super::ios::ICON_FILE);
    let has_icon = icon.is_file();
    if has_icon {
        fs::write(resources.join("AppIcon.icns"), icns(&icon)?).map_err(|e| format!("Couldn't write the app icon: {e}"))?;
    }
    fs::write(contents.join("Info.plist"), info_plist(info, arch, has_icon))
        .map_err(|e| format!("Couldn't write Info.plist: {e}"))?;

    let assets = project.dir.join("assets");
    if assets.is_dir() {
        copy_dir(&assets, &resources.join("assets"))?;
    }
    Ok(app)
}

/// A Mac icon file (.icns) from a PNG: the image at 128, 256, 512 and 1024 pixels, each
/// stored as PNG (which macOS reads for those sizes).
pub fn icns(png: &Path) -> Result<Vec<u8>> {
    let image = image::open(png).map_err(|e| format!("Couldn't read {} (the app icon, a 1024×1024 PNG): {e}", png.display()))?;
    let mut entries = Vec::new();
    for (kind, size) in [(b"ic07", 128u32), (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024)] {
        let resized = image.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
        let mut data = Vec::new();
        resized.write_to(&mut io::Cursor::new(&mut data), image::ImageFormat::Png).map_err(|e| format!("Couldn't make the app icon: {e}"))?;
        entries.extend_from_slice(kind);
        entries.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
        entries.extend_from_slice(&data);
    }
    let mut file = b"icns".to_vec();
    file.extend_from_slice(&(entries.len() as u32 + 8).to_be_bytes());
    file.extend_from_slice(&entries);
    Ok(file)
}

pub fn info_plist(info: &AppInfo, arch: &Arch, icon: bool) -> String {
    let mut entries = vec![
        ("CFBundleDevelopmentRegion", "en".to_string()),
        ("CFBundleDisplayName", info.display_name.clone()),
        ("CFBundleExecutable", info.executable.clone()),
        ("CFBundleIdentifier", info.bundle_id.clone()),
        ("CFBundleInfoDictionaryVersion", "6.0".to_string()),
        ("CFBundleName", info.display_name.clone()),
        ("CFBundlePackageType", "APPL".to_string()),
        ("CFBundleShortVersionString", info.version.clone()),
        ("CFBundleVersion", info.version.clone()),
        ("LSApplicationCategoryType", "public.app-category.games".to_string()),
        ("LSMinimumSystemVersion", arch.min_macos.to_string()),
    ];
    if icon {
        entries.push(("CFBundleIconFile", "AppIcon".to_string()));
    }
    let mut plist = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    for (key, value) in entries {
        plist.push_str(&format!("\t<key>{key}</key>\n\t<string>{}</string>\n", xml_escape(&value)));
    }
    plist.push_str("\t<key>NSHighResolutionCapable</key>\n\t<true/>\n</dict>\n</plist>\n");
    plist
}

/// Signs the app with an ad-hoc signature, which Apple Silicon requires for any app to
/// run. Distributing to other people's Macs without a warning also needs a Developer ID
/// signature and notarization, which come later.
pub fn sign(app: &Path) -> Result<()> {
    let output = Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(app)
        .output()
        .map_err(|e| format!("Couldn't run codesign: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "codesign couldn't sign {}: {}",
            app.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_chip_answers() {
        assert_eq!(parse_chip_answer("1\n"), Some(Chip::AppleSilicon));
        assert_eq!(parse_chip_answer(" intel "), Some(Chip::Intel));
        assert_eq!(parse_chip_answer("3"), Some(Chip::Both));
        assert_eq!(parse_chip_answer("4"), None);
        assert_eq!(Chip::Both.archs().len(), 2);
    }

    #[test]
    fn info_plist_escapes_and_carries_the_minimum_macos() {
        let info = AppInfo {
            display_name: "Rock & Roll <3".into(),
            bundle_id: "com.example.rock".into(),
            placeholder_bundle_id: true,
            version: "1.2.0".into(),
            executable: "rock".into(),
            orientation: crate::export::Orientation::Any,
        };
        let plist = info_plist(&info, &INTEL, true);
        assert!(plist.contains("<key>CFBundleIconFile</key>\n\t<string>AppIcon</string>"));
        assert!(plist.contains("<string>Rock &amp; Roll &lt;3</string>"), "{plist}");
        assert!(plist.contains("<key>CFBundleExecutable</key>\n\t<string>rock</string>"), "{plist}");
        assert!(plist.contains("<key>LSMinimumSystemVersion</key>\n\t<string>10.15</string>"), "{plist}");
    }
}
