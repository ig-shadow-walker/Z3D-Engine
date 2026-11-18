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
import android.os.Build;
import android.os.Bundle;
import android.view.DisplayCutout;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;

import com.google.androidgamesdk.GameActivity;

public class MainActivity extends GameActivity {{
    static {{
        System.loadLibrary("{lib_name}");
    }}

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        WindowManager.LayoutParams attributes = getWindow().getAttributes();
        attributes.layoutInDisplayCutoutMode = Build.VERSION.SDK_INT >= 30
                ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        getWindow().setAttributes(attributes);
        super.onCreate(savedInstanceState);
        hideSystemBars();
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
