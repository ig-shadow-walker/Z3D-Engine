//! Android: `z3d build --target android`, `z3d run --target android` and
//! `z3d setup android`.

pub mod device;
pub mod package;
pub mod tools;

use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::process::{Command, Stdio};

use serde_json::json;

use crate::download::z3d_home;
use crate::engine::{Engine, Result};
use crate::export::{AppInfo, OptimisationFlags, copy_file, release_profile, size_on_disk};
use crate::run::{self, RunOptions, emit};
use device::{Adb, Device};
use package::Variant;
use tools::AndroidTools;

/// Where games are tested: a real phone, or the emulator from Android Studio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestOn {
    Phone,
    Emulator,
}

impl TestOn {
    fn name(self) -> &'static str {
        match self {
            TestOn::Phone => "phone",
            TestOn::Emulator => "emulator",
        }
    }
}

const TEST_ON_HELP: &str = "Choose where to test the game with --device: `phone` (an Android phone connected \
                            with a USB cable) or `emulator` (Android Studio's emulator). It's remembered for \
                            next time. --device also takes a device's serial number from `adb devices`.";

/// `z3d setup android`: installs the Android tools now.
pub fn setup(accept_licenses: bool, json: bool) -> Result<u8> {
    let engine = Engine::locate()?;
    let tools = AndroidTools::locate(&engine)?;
    tools.install(accept_licenses, json)?;
    if json {
        emit(json!({ "event": "setup_finished", "target": "android", "path": tools.root }));
    } else {
        eprintln!("Ready to build games for Android. Tools are in {}", tools.root.display());
    }
    Ok(0)
}

/// `z3d build --target android`: an APK (to install on phones) and an app bundle (for
/// Google Play), in dist/android.
pub fn export(flags: OptimisationFlags, json: bool) -> Result<u8> {
    let (project, engine) = run::prepare(json)?;
    let info = AppInfo::read(&project)?;
    let tools = AndroidTools::locate(&engine)?;
    tools.install(false, json)?;
    let optimisations = flags.resolve(release_profile(&project)?.as_ref());
    if !json {
        eprintln!("Optimisations: {}", optimisations.summary());
        eprintln!("Building {} for Android...", info.display_name);
    }
    let Some(library) = package::build_library(&project, &engine, &tools, true, flags.cargo_args(), json)? else {
        return Ok(1);
    };
    let packaged = package::package(&project, &info, &tools, &library, Variant::Release, json)?;
    let dist = project.dir.join("dist/android");
    fs::create_dir_all(&dist).map_err(|e| format!("Couldn't create {}: {e}", dist.display()))?;
    let file_name = info.display_name.replace(['/', ':'], "-");
    let apk = dist.join(format!("{file_name}.apk"));
    copy_file(&packaged.apk, &apk)?;
    let bundle = match &packaged.bundle {
        Some(bundle) => {
            let target = dist.join(format!("{file_name}.aab"));
            copy_file(bundle, &target)?;
            Some(target)
        }
        None => None,
    };
    let size = size_on_disk(&apk);
    if json {
        emit(json!({
            "event": "export_finished",
            "target": "android",
            "apk": apk,
            "app_bundle": bundle,
            "package": package::android_package(&info.bundle_id)?,
            "size_bytes": size,
            "signed_with": "test key",
            "optimisations": optimisations.to_json(),
        }));
    } else {
        eprintln!("Built {} ({:.1} MB)", apk.display(), size as f64 / 1_048_576.0);
        if let Some(bundle) = &bundle {
            eprintln!("Built {} (for Google Play)", bundle.display());
        }
        eprintln!(
            "Both are signed with a local test key: fine for installing on phones, but Google Play needs \
             your own upload key, which z3d can't set up yet."
        );
    }
    Ok(0)
}

/// `z3d run --target android`: builds the game, installs it on the phone or emulator and
/// runs it, showing its output.
pub fn run(options: &RunOptions) -> Result<u8> {
    if !options.game_args.is_empty() {
        return Err("Passing arguments to the game isn't supported on Android yet.".into());
    }
    let (project, engine) = run::prepare(options.json)?;
    let info = AppInfo::read(&project)?;
    let package_name = package::android_package(&info.bundle_id)?;
    let (test_on, requested) = choose_test_on(options.device.as_deref(), options.json)?;
    let tools = AndroidTools::locate(&engine)?;
    tools.install(false, options.json)?;
    let adb = Adb { path: tools.adb() };
    if test_on == TestOn::Emulator && requested.is_none() {
        start_emulator(&adb, options.json)?;
    }

    let Some(library) = package::build_library(&project, &engine, &tools, options.release, Vec::new(), options.json)? else {
        return Ok(1);
    };
    let variant = if options.release { Variant::Release } else { Variant::Debug };
    let packaged = package::package(&project, &info, &tools, &library, variant, options.json)?;

    let device = device::wait_for_device(&adb, test_on == TestOn::Emulator, requested.as_deref(), options.json)?;
    if !options.json {
        eprintln!("Installing {} on {}...", info.display_name, device.label());
    }
    adb.install(&device, &packaged.apk)?;
    if !options.json {
        eprintln!("Starting {} on {}...", info.display_name, device.label());
    }
    let ended = device::launch(&adb, &device, &package_name, options.json)?;
    if let Some(crash) = &ended.crash {
        if options.json {
            emit(json!({ "event": "game_crashed", "crash_log": crash }));
        } else {
            eprintln!("The game crashed. Android's crash report:\n{crash}");
        }
    }
    if ended.stopped && !options.json {
        eprintln!("Stopped the game.");
        return Ok(1);
    }
    Ok(run::report_exit(ended.code, options.json))
}

/// Where to test: the --device flag, otherwise the remembered choice, otherwise asked
/// (and remembered). The second value is a specific device asked for by serial or name.
fn choose_test_on(flag: Option<&str>, json: bool) -> Result<(TestOn, Option<String>)> {
    match flag {
        Some("phone") => return remember(TestOn::Phone, json).map(|t| (t, None)),
        Some("emulator") => return remember(TestOn::Emulator, json).map(|t| (t, None)),
        Some(specific) => {
            let test_on = if specific.starts_with("emulator-") { TestOn::Emulator } else { TestOn::Phone };
            return Ok((test_on, Some(specific.to_string())));
        }
        None => {}
    }
    if let Some(saved) = saved_choice() {
        return Ok((saved, None));
    }
    if json || !io::stdin().is_terminal() {
        return Err(TEST_ON_HELP.into());
    }
    let mut err = io::stderr();
    let _ = writeln!(
        err,
        "Where do you want to test the game?\n  1) On my Android phone (connected with a USB cable)\n  2) In the Android emulator on this computer"
    );
    for _ in 0..3 {
        let _ = write!(err, "Choose 1 or 2: ");
        let _ = err.flush();
        let mut answer = String::new();
        if io::stdin().lock().read_line(&mut answer).unwrap_or(0) == 0 {
            break;
        }
        let choice = match answer.trim().to_ascii_lowercase().as_str() {
            "1" | "phone" => TestOn::Phone,
            "2" | "emulator" => TestOn::Emulator,
            _ => continue,
        };
        let _ = writeln!(err, "Remembered: z3d tests Android games on your {}. Change it with --device.", choice.name());
        return remember(choice, json).map(|t| (t, None));
    }
    Err(TEST_ON_HELP.into())
}

fn config_path() -> Result<std::path::PathBuf> {
    Ok(z3d_home()?.join("config.toml"))
}

/// The remembered place to test Android games, for reports: "phone" or "emulator".
pub fn saved_test_choice() -> Option<&'static str> {
    saved_choice().map(TestOn::name)
}

fn saved_choice() -> Option<TestOn> {
    let text = fs::read_to_string(config_path().ok()?).ok()?;
    let config: toml::Table = text.parse().ok()?;
    match config.get("android")?.get("test_on")?.as_str()? {
        "phone" => Some(TestOn::Phone),
        "emulator" => Some(TestOn::Emulator),
        _ => None,
    }
}

/// Saves the choice in `~/.z3d/config.toml`, keeping anything else in it.
fn remember(choice: TestOn, _json: bool) -> Result<TestOn> {
    let path = config_path()?;
    let mut config: toml::Table = fs::read_to_string(&path).ok().and_then(|t| t.parse().ok()).unwrap_or_default();
    let android = config.entry("android").or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if let Some(table) = android.as_table_mut() {
        table.insert("test_on".into(), toml::Value::String(choice.name().into()));
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    fs::write(&path, toml::to_string(&config).unwrap_or_default())
        .map_err(|e| format!("Couldn't save the choice in {}: {e}", path.display()))?;
    Ok(choice)
}

const STUDIO_ADVICE: &str = "The Android emulator comes with Android Studio, which isn't installed. Install it from \
     https://developer.android.com/studio, open it, and create a virtual phone in Device Manager (More Actions > \
     Virtual Device Manager > +). Then run the game again. To test on a phone instead, use --device phone.";

/// Starts Android Studio's emulator if none is running, and waits until it's ready.
fn start_emulator(adb: &Adb, json: bool) -> Result<()> {
    if adb.devices()?.iter().any(|d: &Device| d.is_emulator() && d.ready()) {
        return Ok(());
    }
    let sdk = tools::android_studio_sdk().ok_or(STUDIO_ADVICE)?;
    let emulator = tools::emulator_in(&sdk);
    let list = Command::new(&emulator)
        .arg("-list-avds")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run the emulator: {e}"))?;
    let names: Vec<String> = String::from_utf8_lossy(&list.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("INFO"))
        .map(str::to_string)
        .collect();
    let Some(name) = names.first() else {
        return Err("Android Studio is installed but has no virtual phone yet. Open Android Studio, create one in \
                    Device Manager (More Actions > Virtual Device Manager > +), then run the game again."
            .into());
    };
    if !json {
        eprintln!("Starting the Android emulator ({name})...");
    }
    Command::new(&emulator)
        .args(["-avd", name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't start the emulator: {e}"))?;
    let device = device::wait_for_device(adb, true, None, false)?;
    device::wait_for_boot(adb, &device)
}
