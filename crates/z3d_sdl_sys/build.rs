//! Compiles the parts of SDL 3 that handle game controllers (no windows, audio or rendering)
//! into one static library, with z3d's own build configuration (config/), without CMake.
//!
//! SDL's source comes from `Z3D_SDL_DIR` when set (z3d sets it), otherwise from where z3d
//! keeps it: `~/.z3d/input/sdl/<version>`. z3d downloads it before a game's first build.

use std::env;
use std::path::{Path, PathBuf};

/// The SDL version z3d's declarations (src/lib.rs) are written for.
const SDL_VERSION: &str = "3.4.20";

fn main() {
    println!("cargo:rerun-if-changed=config");
    println!("cargo:rerun-if-env-changed=Z3D_SDL_DIR");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if os == "android" {
        // Android's controllers come through the game's activity (z3d_engine's Android
        // backend), not SDL.
        return;
    }
    let sdl = source_dir();
    let src = sdl.join("src");
    println!("cargo:rerun-if-changed={}", src.display());

    let mut files: Vec<PathBuf> = [
        "SDL.c",
        "SDL_assert.c",
        "SDL_error.c",
        "SDL_guid.c",
        "SDL_hashtable.c",
        "SDL_hints.c",
        "SDL_list.c",
        "SDL_log.c",
        "SDL_properties.c",
        "SDL_utils.c",
        "haptic/SDL_haptic.c",
        "io/SDL_iostream.c",
        "joystick/SDL_gamepad.c",
        "joystick/SDL_joystick.c",
        "joystick/SDL_steam_virtual_gamepad.c",
        "joystick/controller_type.c",
        "joystick/virtual/SDL_virtualjoystick.c",
        "sensor/SDL_sensor.c",
        "thread/SDL_thread.c",
        "timer/SDL_timer.c",
        "misc/SDL_libusb.c",
    ]
    .iter()
    .map(|f| src.join(f))
    .collect();
    for dir in ["atomic", "events", "libm", "stdlib"] {
        c_files(&src.join(dir), &mut files);
    }
    let apple = os == "macos" || os == "ios";
    if os != "ios" {
        // Controllers SDL drives itself over USB and Bluetooth (PlayStation, Switch, Steam
        // Controller, ...), for their full features.
        files.push(src.join("hidapi/SDL_hidapi.c"));
        files.push(src.join("haptic/hidapi/SDL_hidapihaptic.c"));
        files.push(src.join("haptic/hidapi/SDL_hidapihaptic_lg4ff.c"));
        c_files(&src.join("joystick/hidapi"), &mut files);
    }
    if os != "windows" {
        files.extend(["core/unix/SDL_appid.c", "core/unix/SDL_poll.c"].map(|f| src.join(f)));
        c_files(&src.join("thread/pthread"), &mut files);
        files.push(src.join("timer/unix/SDL_systimer.c"));
        files.push(src.join("sensor/dummy/SDL_dummysensor.c"));
    }
    match os.as_str() {
        "macos" => {
            files.push(src.join("haptic/darwin/SDL_syshaptic.c"));
            files.push(src.join("joystick/darwin/SDL_iokitjoystick.c"));
            files.push(src.join("joystick/apple/SDL_mfijoystick.m"));
            files.push(src.join("loadso/dummy/SDL_sysloadso.c"));
        }
        "ios" => {
            files.push(PathBuf::from("config/z3d_sdl_ios.m"));
            files.push(src.join("haptic/dummy/SDL_syshaptic.c"));
            files.push(src.join("joystick/apple/SDL_mfijoystick.m"));
            files.push(src.join("loadso/dummy/SDL_sysloadso.c"));
        }
        "linux" => {
            files.extend(
                [
                    "core/linux/SDL_evdev.c",
                    "core/linux/SDL_evdev_kbd.c",
                    "core/linux/SDL_evdev_capabilities.c",
                    "core/linux/SDL_threadprio.c",
                    "core/linux/SDL_udev.c",
                    "core/linux/SDL_dbus.c",
                ]
                    .map(|f| src.join(f)),
            );
            files.push(src.join("haptic/linux/SDL_syshaptic.c"));
            files.push(src.join("joystick/linux/SDL_sysjoystick.c"));
            files.push(src.join("loadso/dlopen/SDL_sysloadso.c"));
        }
        "windows" => {
            files.extend(
                [
                    "core/windows/SDL_hid.c",
                    "core/windows/SDL_immdevice.c",
                    "core/windows/SDL_windows.c",
                    "core/windows/SDL_xinput.c",
                    "filesystem/SDL_filesystem.c",
                    "filesystem/windows/SDL_sysfilesystem.c",
                    "filesystem/windows/SDL_sysfsops.c",
                    "haptic/windows/SDL_dinputhaptic.c",
                    "haptic/windows/SDL_windowshaptic.c",
                    "joystick/windows/SDL_dinputjoystick.c",
                    "joystick/windows/SDL_rawinputjoystick.c",
                    "joystick/windows/SDL_windows_gaming_input.c",
                    "joystick/windows/SDL_windowsjoystick.c",
                    "joystick/windows/SDL_xinputjoystick.c",
                    "loadso/windows/SDL_sysloadso.c",
                    "sensor/windows/SDL_windowssensor.c",
                    "thread/generic/SDL_syscond.c",
                    "thread/generic/SDL_sysrwlock.c",
                    "thread/windows/SDL_syscond_cv.c",
                    "thread/windows/SDL_sysmutex.c",
                    "thread/windows/SDL_sysrwlock_srw.c",
                    "thread/windows/SDL_syssem.c",
                    "thread/windows/SDL_systhread.c",
                    "thread/windows/SDL_systls.c",
                    "time/SDL_time.c",
                    "timer/windows/SDL_systimer.c",
                ]
                .map(|f| src.join(f)),
            );
        }
        other => panic!("z3d builds SDL for Windows, macOS, Linux and iOS, not {other}"),
    }
    files.push(PathBuf::from("config/z3d_sdl_stubs.c"));
    files.sort();
    files.dedup();

    let mut build = cc::Build::new();
    build
        .files(&files)
        .include(Path::new("config"))
        .include(sdl.join("include"))
        .include(sdl.join("include/build_config"))
        .include(&src)
        .define("SDL_PLATFORM_PRIVATE", None)
        .define("NDEBUG", None)
        .warnings(false)
        .opt_level(2);
    if apple {
        // Objective-C with automatic reference counting, as SDL's Apple code expects.
        build.flag("-fobjc-arc");
        // For the oldest systems games run on (as Rust builds them), not this Mac's: SDL then
        // checks for newer features as it runs.
        let simulator = env::var("CARGO_CFG_TARGET_ABI").is_ok_and(|abi| abi == "sim");
        let (variable, flag, default) = match (os.as_str(), simulator) {
            ("macos", _) => ("MACOSX_DEPLOYMENT_TARGET", "-mmacosx-version-min", "11.0"),
            (_, true) => ("IPHONEOS_DEPLOYMENT_TARGET", "-mios-simulator-version-min", "15.0"),
            _ => ("IPHONEOS_DEPLOYMENT_TARGET", "-miphoneos-version-min", "15.0"),
        };
        println!("cargo:rerun-if-env-changed={variable}");
        let version = env::var(variable).unwrap_or_else(|_| default.to_string());
        build.flag(format!("{flag}={version}"));
    }
    if os == "linux" {
        build.include(src.join("core/linux"));
        build.define("_GNU_SOURCE", None);
    }
    if os == "windows" {
        build.define("_WIN32_WINNT", Some("0x0A00")).define("UNICODE", None).define("_UNICODE", None);
    }
    build.compile("z3d_sdl");

    // What SDL's controller code calls into.
    match os.as_str() {
        "macos" => {
            for framework in ["CoreFoundation", "Foundation", "IOKit", "ForceFeedback", "GameController", "CoreHaptics", "AppKit"] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
        }
        "ios" => {
            for framework in ["CoreFoundation", "Foundation", "UIKit", "GameController", "CoreHaptics"] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
        }
        "windows" => {
            for library in ["setupapi", "cfgmgr32", "user32", "advapi32", "ole32", "oleaut32", "shell32", "version", "winmm", "imm32"] {
                println!("cargo:rustc-link-lib={library}");
            }
        }
        _ => {}
    }
}

/// Where SDL's source is: a folder holding `include/SDL3/SDL.h`.
fn source_dir() -> PathBuf {
    let dir = match env::var_os("Z3D_SDL_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => home().join(".z3d").join("input").join("sdl").join(SDL_VERSION),
    };
    if !dir.join("include/SDL3/SDL.h").is_file() {
        panic!(
            "\n\nSDL {SDL_VERSION}'s source (for game controllers) isn't at {}.\nz3d downloads it before a game's first \
             build; `z3d setup sdl` downloads it now. To use another copy, set Z3D_SDL_DIR to the folder holding \
             include/SDL3/SDL.h.\n\n",
            dir.display()
        );
    }
    dir
}

fn home() -> PathBuf {
    env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

/// The .c files directly in `dir`.
fn c_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "c") {
            files.push(path);
        }
    }
}
