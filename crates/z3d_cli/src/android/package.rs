//! Turning a game into an Android app: the game is built as a shared library, then a small
//! Gradle project that z3d generates (and keeps out of sight in the build folder) packages
//! it with GameActivity, Google's host for native games.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::tools::{ABI, AndroidTools, RUST_TARGET};
use crate::toolchain::AndroidPins;
use crate::engine::{Engine, Project, Result};
use crate::export::{AppInfo, Orientation, xml_escape};
use crate::run::{self, BuildProfile};

/// The Gradle project's name, which Gradle puts in its output file names.
const GRADLE_PROJECT: &str = "game";

/// Builds the game's library for Android. `None` when the build failed (the errors have
/// been reported).
pub fn build_library(
    project: &Project,
    engine: &Engine,
    tools: &AndroidTools,
    release: bool,
    extra_args: Vec<String>,
    json: bool,
) -> Result<Option<PathBuf>> {
    if !project.dir.join("src/lib.rs").is_file() {
        return Err(
            "Android loads a game as a library, so the game needs to live in src/lib.rs, with its start \
             function marked `#[z3d_engine::main] pub fn main()`. src/main.rs then just calls it. Games \
             created with `z3d new` are set up this way."
                .into(),
        );
    }
    let profile = BuildProfile {
        release,
        target: Some(RUST_TARGET.to_string()),
        extra_args,
        env: tools.cargo_env(),
        shared_library: true,
        final_args: Vec::new(),
        trim_reflection: true,
    };
    let outcome = run::build(project, engine, &profile, json)?;
    run::report_build(&outcome, json);
    if !outcome.success {
        return Ok(None);
    }
    outcome
        .library
        .clone()
        .map(Some)
        .ok_or_else(|| format!("The build finished, but Cargo didn't report a library for {}.", project.name))
}

/// What packaging produced.
pub struct Packaged {
    /// For installing on a phone or the emulator.
    pub apk: PathBuf,
    /// For Google Play, when asked for.
    pub bundle: Option<PathBuf>,
}

/// How to package: a quick, debuggable build for `z3d run`, or a release build.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Debug,
    Release,
}

/// Packages `library` into an APK (and, for releases, an app bundle for Google Play).
pub fn package(
    project: &Project,
    info: &AppInfo,
    tools: &AndroidTools,
    library: &Path,
    variant: Variant,
    json: bool,
) -> Result<Packaged> {
    let package = android_package(&info.bundle_id)?;
    let lib_name = project.name.replace('-', "_");
    let dir = project.dir.join("target/z3d/android");
    let write = |relative: &str, text: String| -> Result<()> {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().expect("has a parent"))
            .and_then(|()| fs::write(&path, text))
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))
    };

    // The game's library, and the C++ library it needs if it uses one.
    let jni_libs = dir.join("jniLibs").join(ABI);
    let _ = fs::remove_dir_all(&jni_libs);
    fs::create_dir_all(&jni_libs).map_err(|e| format!("Couldn't create {}: {e}", jni_libs.display()))?;
    fs::copy(library, jni_libs.join(format!("lib{lib_name}.so")))
        .map_err(|e| format!("Couldn't copy the game's library: {e}"))?;
    if needs_cpp_library(tools, library) {
        let cpp = tools.ndk_bin().join("../sysroot/usr/lib/aarch64-linux-android/libc++_shared.so");
        fs::copy(&cpp, jni_libs.join("libc++_shared.so"))
            .map_err(|e| format!("Couldn't copy {}: {e}", cpp.display()))?;
    }

    let icon = project.dir.join(crate::export::ios::ICON_FILE);
    let res = dir.join("res");
    let _ = fs::remove_dir_all(&res);
    if icon.is_file() {
        let target = res.join("mipmap-xxxhdpi/ic_launcher.png");
        fs::create_dir_all(target.parent().expect("has a parent")).map_err(|e| format!("Couldn't create {}: {e}", res.display()))?;
        fs::copy(&icon, &target).map_err(|e| format!("Couldn't copy {}: {e}", icon.display()))?;
    } else if !json {
        eprintln!("No app icon yet: add a 1024×1024 {} to the project folder for one.", crate::export::ios::ICON_FILE);
    }
    let assets = project.dir.join("assets");
    let _ = fs::create_dir_all(&assets);

    write("settings.gradle", settings_gradle())?;
    write("gradle.properties", "android.useAndroidX=true\norg.gradle.jvmargs=-Xmx2048m -Dfile.encoding=UTF-8\n".into())?;
    write("build.gradle", build_gradle(&package, info, &assets, &tools.pins))?;
    write("proguard-rules.pro", proguard_rules(&package))?;
    write("src/main/AndroidManifest.xml", manifest(info, &lib_name, icon.is_file()))?;
    write(&format!("src/main/java/{}/MainActivity.java", package.replace('.', "/")), main_activity(&package, &lib_name))?;

    let tasks: &[&str] = match variant {
        Variant::Debug => &["assembleDebug"],
        Variant::Release => &["assembleRelease", "bundleRelease"],
    };
    if !json {
        eprintln!("Packaging the app with Gradle (the first time downloads Android's build libraries)...");
    }
    let output = Command::new(tools.gradle())
        .arg("-p")
        .arg(&dir)
        .args(["--console=plain", "--warning-mode=none"])
        .args(tasks)
        .envs(tools.env())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run Gradle: {e}"))?;
    if !output.status.success() {
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = lines[lines.len().saturating_sub(40)..].join("\n");
        return Err(format!("Gradle couldn't package the app:\n{tail}"));
    }

    let outputs = dir.join("build/outputs");
    let (apk, bundle) = match variant {
        Variant::Debug => (outputs.join(format!("apk/debug/{GRADLE_PROJECT}-debug.apk")), None),
        Variant::Release => (
            outputs.join(format!("apk/release/{GRADLE_PROJECT}-release.apk")),
            Some(outputs.join(format!("bundle/release/{GRADLE_PROJECT}-release.aab"))),
        ),
    };
    if !apk.is_file() {
        return Err(format!("Gradle finished, but {} wasn't made.", apk.display()));
    }
    Ok(Packaged { apk, bundle: bundle.filter(|b| b.is_file()) })
}

/// Android app ids are like bundle ids but can't contain `-`, and each part must start
/// with a letter: `com.yourstudio.my-game` becomes `com.yourstudio.my_game`.
pub fn android_package(bundle_id: &str) -> Result<String> {
    let package = bundle_id.replace('-', "_");
    let parts: Vec<&str> = package.split('.').collect();
    let valid = parts.len() >= 2
        && parts.iter().all(|part| {
            part.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !JAVA_KEYWORDS.contains(part)
        });
    if valid {
        Ok(package)
    } else {
        Err(format!(
            "bundle_id `{bundle_id}` can't be used on Android: each part between the dots must start with a \
             letter and can't be a Java keyword (such as `new` or `class`)."
        ))
    }
}

const JAVA_KEYWORDS: &[&str] = &[
    "abstract", "assert", "boolean", "break", "byte", "case", "catch", "char", "class", "const", "continue",
    "default", "do", "double", "else", "enum", "extends", "final", "finally", "float", "for", "goto", "if",
    "implements", "import", "instanceof", "int", "interface", "long", "native", "new", "package", "private",
    "protected", "public", "return", "short", "static", "strictfp", "super", "switch", "synchronized", "this",
    "throw", "throws", "transient", "try", "void", "volatile", "while", "true", "false", "null",
];

/// Whether the library was linked against Android's shared C++ library, which then has to
/// ship in the app.
fn needs_cpp_library(tools: &AndroidTools, library: &Path) -> bool {
    let readelf = tools.ndk_bin().join(if cfg!(windows) { "llvm-readelf.exe" } else { "llvm-readelf" });
    Command::new(readelf)
        .arg("-d")
        .arg(library)
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("libc++_shared.so"))
}

/// "1.2.3" → 10203. Android needs a number that grows with each release.
pub fn version_code(version: &str) -> u32 {
    let mut parts = version.split(['.', '-', '+']).map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor, patch) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    (major * 10_000 + minor.min(99) * 100 + patch.min(99)).max(1)
}

fn settings_gradle() -> String {
    format!(
        "// Written by z3d for each build; edits are lost.\n\
         pluginManagement {{\n    repositories {{\n        google()\n        mavenCentral()\n        gradlePluginPortal()\n    }}\n}}\n\
         dependencyResolutionManagement {{\n    repositories {{\n        google()\n        mavenCentral()\n    }}\n}}\n\
         rootProject.name = '{GRADLE_PROJECT}'\n"
    )
}

/// A path for a Gradle file: forward slashes, quotes escaped.
fn gradle_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").replace('\'', "\\'")
}

/// What shrinking keeps besides what Java code uses: the activity's methods the engine calls
/// from native code (z3dGamepadState and the like), and GameActivity, which the native side
/// drives.
fn proguard_rules(package: &str) -> String {
    format!(
        "# Written by z3d for each build; edits are lost.\n\
         -keep class {package}.MainActivity {{ *; }}\n\
         -keep class com.google.androidgamesdk.** {{ *; }}\n"
    )
}

fn build_gradle(package: &str, info: &AppInfo, assets: &Path, pins: &AndroidPins) -> String {
    format!(
        r#"// Written by z3d for each build; edits are lost.
plugins {{
    id 'com.android.application' version '{agp}'
}}

android {{
    namespace = '{package}'
    compileSdk = {compile_sdk}
    ndkVersion = '{ndk}'

    defaultConfig {{
        applicationId = '{package}'
        minSdk = {min_sdk}
        targetSdk = {compile_sdk}
        versionCode = {version_code}
        versionName = '{version}'
    }}

    buildTypes {{
        release {{
            // Signed with the local test key until signing for Google Play is set up.
            signingConfig = signingConfigs.debug
            // Shrinks the app's Java side (GameActivity and the AndroidX libraries it uses) to
            // what's used: a few MB less. The game's own code is native, so it's unaffected.
            minifyEnabled = true
            shrinkResources = true
            proguardFiles getDefaultProguardFile('proguard-android-optimize.txt'), 'proguard-rules.pro'
        }}
    }}

    sourceSets {{
        main {{
            assets.srcDirs = ['{assets}']
            jniLibs.srcDirs = ['jniLibs']
            res.srcDirs = ['res']
        }}
    }}

    compileOptions {{
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }}
}}

dependencies {{
    implementation 'androidx.games:games-activity:{games_activity}'
    implementation 'androidx.appcompat:appcompat:{appcompat}'
}}
"#,
        agp = pins.android_gradle_plugin,
        compile_sdk = pins.compile_sdk,
        ndk = pins.ndk,
        min_sdk = pins.min_sdk,
        games_activity = pins.games_activity,
        appcompat = pins.appcompat,
        version_code = version_code(&info.version),
        version = info.version.replace('\'', ""),
        assets = gradle_path(assets),
    )
}

fn manifest(info: &AppInfo, lib_name: &str, has_icon: bool) -> String {
    let orientation = match info.orientation {
        Orientation::Landscape => "sensorLandscape",
        Orientation::Portrait => "sensorPortrait",
        Orientation::Any => "fullUser",
    };
    let icon = if has_icon { "\n        android:icon=\"@mipmap/ic_launcher\"" } else { "" };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Written by z3d for each build; edits are lost. -->
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <application
        android:label="{label}"{icon}
        android:appCategory="game"
        android:theme="@style/Theme.AppCompat.NoActionBar">
        <activity
            android:name=".MainActivity"
            android:exported="true"
            android:screenOrientation="{orientation}"
            android:configChanges="orientation|screenSize|screenLayout|smallestScreenSize|density|keyboard|keyboardHidden|navigation|uiMode|layoutDirection|locale">
            <meta-data android:name="android.app.lib_name" android:value="{lib_name}" />
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#,
        label = xml_escape(&info.display_name),
    )
}

/// The app's activity: GameActivity, full screen with the system bars hidden, drawing
/// behind the camera cut-out, and telling the engine how much of each edge the cut-out
/// covers.
fn main_activity(package: &str, lib_name: &str) -> String {
    format!(
        r#"// Written by z3d for each build; edits are lost.
package {package};

import android.graphics.Insets;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Bundle;
import android.os.CombinedVibration;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.view.DisplayCutout;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;

import com.google.androidgamesdk.GameActivity;

public class MainActivity extends GameActivity implements InputManager.InputDeviceListener {{
    static {{
        System.loadLibrary("{lib_name}");
    }}

    // Game controllers: each one's state, read by the engine every frame (z3dGamepadState).
    // Per controller: buttons (bits in z3d's standard order), left X, left Y, right X, right Y
    // (up positive), left and right triggers, D-pad hat X and Y.
    private final java.util.LinkedHashMap<Integer, float[]> z3dPads = new java.util.LinkedHashMap<>();

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        WindowManager.LayoutParams attributes = getWindow().getAttributes();
        attributes.layoutInDisplayCutoutMode = Build.VERSION.SDK_INT >= 30
                ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        getWindow().setAttributes(attributes);
        super.onCreate(savedInstanceState);
        hideSystemBars();
        InputManager inputs = (InputManager) getSystemService(INPUT_SERVICE);
        inputs.registerInputDeviceListener(this, null);
        for (int id : InputDevice.getDeviceIds()) {{
            onInputDeviceAdded(id);
        }}
    }}

    private static boolean isGamepad(InputDevice device) {{
        if (device == null || device.isVirtual()) {{
            return false;
        }}
        int sources = device.getSources();
        return (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                || (sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
    }}

    @Override
    public void onInputDeviceAdded(int id) {{
        if (isGamepad(InputDevice.getDevice(id))) {{
            synchronized (z3dPads) {{
                z3dPads.putIfAbsent(id, new float[9]);
            }}
        }}
    }}

    @Override
    public void onInputDeviceRemoved(int id) {{
        synchronized (z3dPads) {{
            z3dPads.remove(id);
        }}
    }}

    @Override
    public void onInputDeviceChanged(int id) {{
        if (isGamepad(InputDevice.getDevice(id))) {{
            onInputDeviceAdded(id);
        }} else {{
            onInputDeviceRemoved(id);
        }}
    }}

    /** A controller key's bit in z3d's standard button order, or -1. Android names buttons by position (A is the bottom one). */
    private static int buttonBit(int key) {{
        switch (key) {{
            case KeyEvent.KEYCODE_BUTTON_A: return 0;
            case KeyEvent.KEYCODE_BUTTON_B: return 1;
            case KeyEvent.KEYCODE_BUTTON_X: return 2;
            case KeyEvent.KEYCODE_BUTTON_Y: return 3;
            case KeyEvent.KEYCODE_BUTTON_SELECT: case KeyEvent.KEYCODE_BACK: return 4;
            case KeyEvent.KEYCODE_BUTTON_MODE: return 5;
            case KeyEvent.KEYCODE_BUTTON_START: case KeyEvent.KEYCODE_MENU: return 6;
            case KeyEvent.KEYCODE_BUTTON_THUMBL: return 7;
            case KeyEvent.KEYCODE_BUTTON_THUMBR: return 8;
            case KeyEvent.KEYCODE_BUTTON_L1: return 9;
            case KeyEvent.KEYCODE_BUTTON_R1: return 10;
            case KeyEvent.KEYCODE_DPAD_UP: return 11;
            case KeyEvent.KEYCODE_DPAD_DOWN: return 12;
            case KeyEvent.KEYCODE_DPAD_LEFT: return 13;
            case KeyEvent.KEYCODE_DPAD_RIGHT: return 14;
            case KeyEvent.KEYCODE_MEDIA_RECORD: return 15;
            // Digital triggers (controllers without analog ones): bits past the standard buttons.
            case KeyEvent.KEYCODE_BUTTON_L2: return 21;
            case KeyEvent.KEYCODE_BUTTON_R2: return 22;
            default: return -1;
        }}
    }}

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {{
        int bit = buttonBit(event.getKeyCode());
        if (bit >= 0) {{
            synchronized (z3dPads) {{
                float[] pad = z3dPads.get(event.getDeviceId());
                if (pad != null) {{
                    int buttons = (int) pad[0];
                    if (event.getAction() == KeyEvent.ACTION_DOWN) {{
                        buttons |= 1 << bit;
                    }} else if (event.getAction() == KeyEvent.ACTION_UP) {{
                        buttons &= ~(1 << bit);
                    }}
                    pad[0] = buttons;
                    return true;
                }}
            }}
        }}
        return super.dispatchKeyEvent(event);
    }}

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {{
        if ((event.getSource() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK && event.getAction() == MotionEvent.ACTION_MOVE) {{
            synchronized (z3dPads) {{
                float[] pad = z3dPads.get(event.getDeviceId());
                if (pad != null) {{
                    pad[1] = event.getAxisValue(MotionEvent.AXIS_X);
                    pad[2] = -event.getAxisValue(MotionEvent.AXIS_Y);
                    pad[3] = event.getAxisValue(MotionEvent.AXIS_Z);
                    pad[4] = -event.getAxisValue(MotionEvent.AXIS_RZ);
                    pad[5] = Math.max(event.getAxisValue(MotionEvent.AXIS_LTRIGGER), event.getAxisValue(MotionEvent.AXIS_BRAKE));
                    pad[6] = Math.max(event.getAxisValue(MotionEvent.AXIS_RTRIGGER), event.getAxisValue(MotionEvent.AXIS_GAS));
                    pad[7] = event.getAxisValue(MotionEvent.AXIS_HAT_X);
                    pad[8] = event.getAxisValue(MotionEvent.AXIS_HAT_Y);
                    return true;
                }}
            }}
        }}
        return super.dispatchGenericMotionEvent(event);
    }}

    /** Called by the engine each frame: every controller's id followed by its 9 values. */
    public float[] z3dGamepadState() {{
        synchronized (z3dPads) {{
            float[] out = new float[z3dPads.size() * 10];
            int i = 0;
            for (java.util.Map.Entry<Integer, float[]> pad : z3dPads.entrySet()) {{
                out[i] = pad.getKey();
                System.arraycopy(pad.getValue(), 0, out, i + 1, 9);
                i += 10;
            }}
            return out;
        }}
    }}

    /** Called by the engine for a new controller: "vendor:product:name". */
    public String z3dGamepadInfo(int id) {{
        InputDevice device = InputDevice.getDevice(id);
        if (device == null) {{
            return "0:0:Controller";
        }}
        return device.getVendorId() + ":" + device.getProductId() + ":" + device.getName();
    }}

    /** Called by the engine: rumble a controller (strength 0 to 1) for some milliseconds, or stop it. */
    @SuppressWarnings("deprecation")
    public void z3dRumble(int id, float strength, int milliseconds) {{
        InputDevice device = InputDevice.getDevice(id);
        if (device == null) {{
            return;
        }}
        int amplitude = Math.max(1, Math.min(255, (int) (strength * 255)));
        boolean stop = strength <= 0 || milliseconds <= 0;
        if (Build.VERSION.SDK_INT >= 31) {{
            VibratorManager vibrators = device.getVibratorManager();
            if (stop) {{
                vibrators.cancel();
            }} else if (vibrators.getVibratorIds().length > 0) {{
                vibrators.vibrate(CombinedVibration.createParallel(VibrationEffect.createOneShot(milliseconds, amplitude)));
            }}
        }} else {{
            Vibrator vibrator = device.getVibrator();
            if (stop) {{
                vibrator.cancel();
            }} else if (vibrator.hasVibrator()) {{
                vibrator.vibrate(VibrationEffect.createOneShot(milliseconds, amplitude));
            }}
        }}
    }}

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {{
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {{
            hideSystemBars();
        }}
    }}

    @SuppressWarnings("deprecation")
    private void hideSystemBars() {{
        if (Build.VERSION.SDK_INT >= 30) {{
            getWindow().setDecorFitsSystemWindows(false);
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller != null) {{
                controller.hide(WindowInsets.Type.systemBars());
                controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            }}
        }} else {{
            getWindow().getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                            | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                            | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_FULLSCREEN);
        }}
    }}

    /** Called by the engine: pixels the camera cut-out covers at an edge (0 left, 1 top, 2 right, 3 bottom). */
    public int z3dSafeInset(int edge) {{
        WindowInsets insets = getWindow().getDecorView().getRootWindowInsets();
        if (insets == null) {{
            return 0;
        }}
        int left, top, right, bottom;
        if (Build.VERSION.SDK_INT >= 30) {{
            Insets cutout = insets.getInsetsIgnoringVisibility(WindowInsets.Type.displayCutout());
            left = cutout.left; top = cutout.top; right = cutout.right; bottom = cutout.bottom;
        }} else {{
            DisplayCutout cutout = insets.getDisplayCutout();
            if (cutout == null) {{
                return 0;
            }}
            left = cutout.getSafeInsetLeft(); top = cutout.getSafeInsetTop();
            right = cutout.getSafeInsetRight(); bottom = cutout.getSafeInsetBottom();
        }}
        switch (edge) {{
            case 0: return left;
            case 1: return top;
            case 2: return right;
            default: return bottom;
        }}
    }}
}}
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_android_package_names() {
        assert_eq!(android_package("com.zetta3d.my-game").unwrap(), "com.zetta3d.my_game");
        assert!(android_package("com.example.2fast").is_err());
        assert!(android_package("com.example.new").is_err());
        assert!(android_package("game").is_err());
    }

    #[test]
    fn version_codes_grow_with_versions() {
        assert_eq!(version_code("0.1.0"), 100);
        assert_eq!(version_code("1.2.3"), 10203);
        assert!(version_code("1.10.0") > version_code("1.9.9"));
        assert_eq!(version_code("0.0.0"), 1);
    }
}
