//! `z3d build --target ios`: an iPhone and iPad app, for real devices or the Simulator.
//!
//! One app runs on both iPhone and iPad. Real devices and the Simulator need separate
//! builds (different processors and system libraries), so each has its own folder:
//!
//! ```text
//! dist/ios/<device|simulator>/<Display Name>.app/
//!   Info.plist     the app's name, identifier, version, minimum iOS, orientations
//!   <program>      the game
//!   assets/        the game's assets/ folder (the engine looks here)
//!   Assets.car     the compiled app icon and launch screen colour
//! ```

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

use super::{AppInfo, OptimisationFlags, Orientation, copy_dir, release_profile, require_rust_targets, size_on_disk, xml_escape};
use crate::engine::{Engine, Project, Result};
use crate::run::{self, BuildProfile, emit};

/// The oldest iOS games run on, from the engine's `toolchain.toml`. Passed to the
/// compiler too, so the program and the app agree.
pub fn min_ios(engine: &Engine) -> Result<String> {
    Ok(crate::toolchain::Toolchain::load(engine)?.ios.min_ios)
}

/// The app icon a game can add: a 1024×1024 PNG in the project folder.
pub const ICON_FILE: &str = "icon.png";

/// Real devices or the Simulator, and how to build for each.
pub struct IosBuild {
    /// Folder name under dist/ios.
    pub id: &'static str,
    pub label: &'static str,
    pub triple: &'static str,
    /// Xcode's name for the SDK: `iphoneos` or `iphonesimulator`.
    pub sdk: &'static str,
    /// The platform name Info.plist uses.
    pub platform: &'static str,
}

pub const DEVICE: IosBuild = IosBuild {
    id: "device",
    label: "iPhone and iPad",
    triple: "aarch64-apple-ios",
    sdk: "iphoneos",
    platform: "iPhoneOS",
};

/// The Simulator runs on the Mac's own processor.
pub const SIMULATOR: IosBuild = IosBuild {
    id: "simulator",
    label: "the iOS Simulator",
    triple: if cfg!(target_arch = "x86_64") { "x86_64-apple-ios" } else { "aarch64-apple-ios-sim" },
    sdk: "iphonesimulator",
    platform: "iPhoneSimulator",
};

/// Builds the game for iPhone and iPad, or for the Simulator with `simulator`.
pub fn export(simulator: bool, flags: OptimisationFlags, json: bool) -> Result<u8> {
    require_mac()?;
    let (project, engine) = run::prepare(json)?;
    let target = if simulator { &SIMULATOR } else { &DEVICE };
    let info = check_ready(&project, &engine, target, json)?;
    let optimisations = flags.resolve(release_profile(&project)?.as_ref());
    if !json {
        eprintln!("Optimisations: {}", optimisations.summary());
        eprintln!("Building {} for {}...", info.display_name, target.label);
    }
    let profile = BuildProfile {
        release: true,
        target: Some(target.triple.to_string()),
        extra_args: flags.cargo_args(),
        env: build_env(&min_ios(&engine)?),
        shared_library: false,
        final_args: Vec::new(),
        trim_reflection: true,
    };
    let Some(program) = build_program(&project, &engine, &profile, json)? else {
        return Ok(1);
    };
    let app = bundle(&project, &info, target, &min_ios(&engine)?, &program, &project.dir.join("dist/ios").join(target.id), json)?;
    // Real devices only run apps signed with the developer's Apple certificate. The
    // Simulator accepts the ad-hoc signature that every Apple Silicon program needs.
    let signed = simulator;
    if signed {
        super::macos::sign(&app)?;
    }
    let size = size_on_disk(&app);
    if json {
        emit(json!({
            "event": "export_finished",
            "target": "ios",
            "destination": target.id,
            "app": app,
            "bundle_id": info.bundle_id,
            "size_bytes": size,
            "signed": signed,
            "optimisations": optimisations.to_json(),
        }));
    } else {
        eprintln!("Built {} ({:.1} MB)", app.display(), size as f64 / 1_048_576.0);
        if !signed {
            eprintln!(
                "It isn't signed yet: installing it on an iPhone or iPad needs your Apple Developer \
                 signing certificate, which z3d can't set up yet. To try the game now, run it in the \
                 Simulator with `z3d run --target ios`."
            );
        }
    }
    Ok(0)
}

pub fn require_mac() -> Result<()> {
    if cfg!(target_os = "macos") {
        Ok(())
    } else {
        Err("Building for iPhone and iPad needs a Mac: Apple only allows iOS apps to be built on a Mac.".into())
    }
}

/// Checks the engine and Rust can build for `target`, and reads the app's identity.
pub fn check_ready(project: &Project, engine: &Engine, target: &IosBuild, json: bool) -> Result<AppInfo> {
    if let Some(problem) = engine.ios_problem() {
        return Err(problem);
    }
    require_rust_targets(engine, &[target.triple], json)?;
    let info = AppInfo::read(project)?;
    if info.placeholder_bundle_id && !json {
        eprintln!(
            "Using the placeholder bundle identifier {}. Set your own under [app] \
             in z3d.toml: bundle_id = \"com.yourstudio.{}\"",
            info.bundle_id, project.name
        );
    }
    Ok(info)
}

/// Environment for Cargo: the oldest iOS to support.
pub fn build_env(min_ios: &str) -> Vec<(String, String)> {
    vec![("IPHONEOS_DEPLOYMENT_TARGET".to_string(), min_ios.to_string())]
}

/// Builds the game's program and reports the result. `None` when the build failed.
pub fn build_program(project: &Project, engine: &Engine, profile: &BuildProfile, json: bool) -> Result<Option<PathBuf>> {
    let outcome = run::build(project, engine, profile, json)?;
    run::report_build(&outcome, json);
    if !outcome.success {
        return Ok(None);
    }
    outcome
        .executable
        .map(Some)
        .ok_or_else(|| format!("The build finished, but Cargo didn't report a program for {}.", project.name))
}

/// Assembles `<out_dir>/<Display Name>.app`, replacing an earlier build of it.
pub fn bundle(
    project: &Project,
    info: &AppInfo,
    target: &IosBuild,
    min_ios: &str,
    program: &Path,
    out_dir: &Path,
    json: bool,
) -> Result<PathBuf> {
    let sdk = SdkVersion::read(target)?;
    let file_name = info.display_name.replace(['/', ':'], "-");
    let app = out_dir.join(format!("{file_name}.app"));
    if app.exists() {
        fs::remove_dir_all(&app).map_err(|e| format!("Couldn't replace {}: {e}", app.display()))?;
    }
    fs::create_dir_all(&app).map_err(|e| format!("Couldn't create {}: {e}", app.display()))?;
    fs::copy(program, app.join(&info.executable))
        .map_err(|e| format!("Couldn't copy the game into {}: {e}", app.display()))?;
    let plist = app.join("Info.plist");
    fs::write(&plist, info_plist(info, target, &sdk, min_ios)).map_err(|e| format!("Couldn't write Info.plist: {e}"))?;
    let assets = project.dir.join("assets");
    if assets.is_dir() {
        copy_dir(&assets, &app.join("assets"))?;
    }
    let icon = project.dir.join(ICON_FILE);
    if !icon.is_file() && !json {
        eprintln!("No app icon yet: add a 1024×1024 {ICON_FILE} to the project folder for one.");
    }
    compile_asset_catalog(&app, &plist, target, min_ios, icon.is_file().then_some(icon.as_path()))?;
    Ok(app)
}

/// The installed iOS SDK's version, which Info.plist records.
struct SdkVersion(String);

impl SdkVersion {
    fn read(target: &IosBuild) -> Result<Self> {
        let output = Command::new("xcrun")
            .args(["--sdk", target.sdk, "--show-sdk-version"])
            .output()
            .map_err(|e| format!("Couldn't run xcrun: {e}"))?;
        let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !output.status.success() || version.is_empty() {
            return Err(format!(
                "Xcode's {} SDK isn't available. Run `z3d doctor --target ios` to see what's missing.",
                target.sdk
            ));
        }
        Ok(SdkVersion(version))
    }
}

/// Name of the launch screen colour in the asset catalog.
const LAUNCH_COLOR: &str = "LaunchBackground";

fn info_plist(info: &AppInfo, target: &IosBuild, sdk: &SdkVersion, min_ios: &str) -> String {
    use PlistValue::{Array, Bool, Dict, Int, Str};
    let s = |text: &str| Str(text.to_string());
    let orientations = |names: &[&str]| Array(names.iter().map(|n| s(&format!("UIInterfaceOrientation{n}"))).collect());
    let (phone, tablet): (&[&str], &[&str]) = match info.orientation {
        Orientation::Landscape => (&["LandscapeLeft", "LandscapeRight"], &["LandscapeLeft", "LandscapeRight"]),
        Orientation::Portrait => (&["Portrait"], &["Portrait", "PortraitUpsideDown"]),
        // Phones with a notch or Dynamic Island don't support upside-down portrait.
        Orientation::Any => (
            &["Portrait", "LandscapeLeft", "LandscapeRight"],
            &["Portrait", "PortraitUpsideDown", "LandscapeLeft", "LandscapeRight"],
        ),
    };
    let entries = vec![
        // iPhones with 120 Hz screens hold apps to 60 frames a second without this.
        ("CADisableMinimumFrameDurationOnPhone", Bool(true)),
        ("CFBundleDevelopmentRegion", s("en")),
        ("CFBundleDisplayName", s(&info.display_name)),
        ("CFBundleExecutable", s(&info.executable)),
        ("CFBundleIdentifier", s(&info.bundle_id)),
        ("CFBundleInfoDictionaryVersion", s("6.0")),
        ("CFBundleName", s(&info.display_name)),
        ("CFBundlePackageType", s("APPL")),
        ("CFBundleShortVersionString", s(&info.version)),
        ("CFBundleSupportedPlatforms", Array(vec![s(target.platform)])),
        ("CFBundleVersion", s(&info.version)),
        ("DTPlatformName", s(target.sdk)),
        ("DTPlatformVersion", s(&sdk.0)),
        ("DTSDKName", s(&format!("{}{}", target.sdk, sdk.0))),
        ("LSRequiresIPhoneOS", Bool(true)),
        ("MinimumOSVersion", s(min_ios)),
        // iOS 27 only starts apps that use the scene life cycle. One window, no scene
        // delegate: winit attaches its window to the scene.
        (
            "UIApplicationSceneManifest",
            Dict(vec![
                ("UIApplicationSupportsMultipleScenes", Bool(false)),
                (
                    "UISceneConfigurations",
                    Dict(vec![(
                        "UIWindowSceneSessionRoleApplication",
                        Array(vec![Dict(vec![("UISceneConfigurationName", s("Default Configuration"))])]),
                    )]),
                ),
            ]),
        ),
        // 1 is iPhone, 2 is iPad.
        ("UIDeviceFamily", Array(vec![Int(1), Int(2)])),
        // Without a launch screen, iOS runs the app in a smaller, letterboxed mode.
        ("UILaunchScreen", Dict(vec![("UIColorName", s(LAUNCH_COLOR))])),
        ("UIRequiredDeviceCapabilities", Array(vec![s("metal")])),
        ("UIStatusBarHidden", Bool(true)),
        ("UISupportedInterfaceOrientations", orientations(phone)),
        ("UISupportedInterfaceOrientations~ipad", orientations(tablet)),
    ];
    let mut plist = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n",
    );
    Dict(entries).write(&mut plist, 0);
    plist.push_str("</plist>\n");
    plist
}

/// A value in an Info.plist.
enum PlistValue {
    Str(String),
    Bool(bool),
    Int(i64),
    Array(Vec<PlistValue>),
    Dict(Vec<(&'static str, PlistValue)>),
}

impl PlistValue {
    fn write(&self, out: &mut String, depth: usize) {
        let indent = "\t".repeat(depth);
        match self {
            PlistValue::Str(text) => out.push_str(&format!("{indent}<string>{}</string>\n", xml_escape(text))),
            PlistValue::Bool(value) => out.push_str(&format!("{indent}<{value}/>\n")),
            PlistValue::Int(value) => out.push_str(&format!("{indent}<integer>{value}</integer>\n")),
            PlistValue::Array(items) => {
                out.push_str(&format!("{indent}<array>\n"));
                for item in items {
                    item.write(out, depth + 1);
                }
                out.push_str(&format!("{indent}</array>\n"));
            }
            PlistValue::Dict(entries) => {
                out.push_str(&format!("{indent}<dict>\n"));
                for (key, value) in entries {
                    out.push_str(&format!("{indent}\t<key>{key}</key>\n"));
                    value.write(out, depth + 1);
                }
                out.push_str(&format!("{indent}</dict>\n"));
            }
        }
    }
}

/// Compiles the launch screen colour (black, so the game doesn't start with a white
/// flash) and the app icon, if the game has one, into the app with Xcode's `actool`,
/// and adds the icon's entries to Info.plist.
fn compile_asset_catalog(app: &Path, plist: &Path, target: &IosBuild, min_ios: &str, icon: Option<&Path>) -> Result<()> {
    let work = app.with_extension("assets-build");
    let _ = fs::remove_dir_all(&work);
    let catalog = work.join("Assets.xcassets");
    let write = |path: PathBuf, text: String| -> Result<()> {
        fs::create_dir_all(path.parent().expect("has a parent"))
            .and_then(|()| fs::write(&path, text))
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))
    };
    let catalog_info = r#"{ "info": { "author": "z3d", "version": 1 } }"#;
    write(catalog.join("Contents.json"), catalog_info.to_string())?;
    write(
        catalog.join(format!("{LAUNCH_COLOR}.colorset/Contents.json")),
        r#"{ "colors": [ { "idiom": "universal", "color": { "color-space": "srgb",
             "components": { "red": "0.000", "green": "0.000", "blue": "0.000", "alpha": "1.000" } } } ],
             "info": { "author": "z3d", "version": 1 } }"#
            .to_string(),
    )?;
    let mut command = Command::new("xcrun");
    command
        .arg("actool")
        .arg(&catalog)
        .arg("--compile")
        .arg(app)
        .args(["--platform", target.sdk, "--minimum-deployment-target", min_ios])
        .args(["--target-device", "iphone", "--target-device", "ipad"])
        .args(["--errors", "--warnings", "--output-format", "human-readable-text"]);
    let partial_plist = work.join("partial.plist");
    if let Some(icon) = icon {
        let icon_set = catalog.join("AppIcon.appiconset");
        write(
            icon_set.join("Contents.json"),
            r#"{ "images": [ { "filename": "icon.png", "idiom": "universal", "platform": "ios", "size": "1024x1024" } ],
                 "info": { "author": "z3d", "version": 1 } }"#
                .to_string(),
        )?;
        fs::copy(icon, icon_set.join("icon.png")).map_err(|e| format!("Couldn't copy {}: {e}", icon.display()))?;
        command.args(["--app-icon", "AppIcon", "--output-partial-info-plist"]).arg(&partial_plist);
    }
    let output = command.output().map_err(|e| format!("Couldn't run actool: {e}"))?;
    let problems: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains("error:") || line.contains("warning:"))
        .map(|line| line.trim().to_string())
        .collect();
    if !output.status.success() || problems.iter().any(|p| p.contains("error:")) {
        let _ = fs::remove_dir_all(&work);
        return Err(format!(
            "Couldn't compile the app icon and launch screen with actool{}{}",
            if icon.is_some() { format!(" (the icon must be a 1024×1024 PNG: {ICON_FILE})") } else { String::new() },
            if problems.is_empty() { String::new() } else { format!(":\n{}", problems.join("\n")) }
        ));
    }
    if icon.is_some() {
        let merged = merge_plist(&partial_plist, plist);
        if let Err(e) = merged {
            let _ = fs::remove_dir_all(&work);
            return Err(format!("Couldn't add the app icon to Info.plist: {e}"));
        }
    }
    let _ = fs::remove_dir_all(&work);
    Ok(())
}

/// Adds every top-level entry of the `from` plist to the `into` plist, with `plutil`.
fn merge_plist(from: &Path, into: &Path) -> Result<()> {
    let output = Command::new("plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(from)
        .output()
        .map_err(|e| format!("Couldn't run plutil: {e}"))?;
    let entries: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&output.stdout)
        .map_err(|_| String::from_utf8_lossy(&output.stderr).trim().to_string())?;
    for (key, value) in entries {
        let output = Command::new("plutil")
            .args(["-replace", &key, "-json", &value.to_string()])
            .arg(into)
            .output()
            .map_err(|e| format!("Couldn't run plutil: {e}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(orientation: Orientation) -> AppInfo {
        AppInfo {
            display_name: "Rock & Roll".into(),
            bundle_id: "com.example.rock".into(),
            placeholder_bundle_id: true,
            version: "1.2.0".into(),
            executable: "rock".into(),
            orientation,
        }
    }

    #[test]
    fn info_plist_has_what_ios_needs() {
        let plist = info_plist(&info(Orientation::Any), &SIMULATOR, &SdkVersion("27.2".into()), "15.0");
        assert!(plist.contains("<string>Rock &amp; Roll</string>"), "{plist}");
        assert!(plist.contains("<key>MinimumOSVersion</key>\n\t<string>15.0</string>"), "{plist}");
        assert!(plist.contains("<key>DTSDKName</key>\n\t<string>iphonesimulator27.2</string>"), "{plist}");
        assert!(plist.contains("<key>UIApplicationSceneManifest</key>"), "{plist}");
        assert!(plist.contains("<key>UISceneConfigurationName</key>"), "{plist}");
        assert!(plist.contains("<key>CADisableMinimumFrameDurationOnPhone</key>\n\t<true/>"), "120 Hz on iPhones: {plist}");
        assert!(plist.contains("<string>iPhoneSimulator</string>"), "{plist}");
        assert!(plist.contains("<integer>2</integer>"), "{plist}");
        assert!(plist.ends_with("\n</dict>\n</plist>\n"), "{plist}");
    }

    #[test]
    fn orientations_follow_the_setting() {
        let sdk = SdkVersion("27.2".into());
        let landscape = info_plist(&info(Orientation::Landscape), &DEVICE, &sdk, "15.0");
        assert!(!landscape.contains("UIInterfaceOrientationPortrait"), "{landscape}");
        let any = info_plist(&info(Orientation::Any), &DEVICE, &sdk, "15.0");
        let phone = any.split("UISupportedInterfaceOrientations~ipad").next().unwrap();
        assert!(!phone.contains("PortraitUpsideDown"), "{any}");
        assert!(any.contains("UIInterfaceOrientationPortraitUpsideDown"), "{any}");
    }
}
