//! Compiles NVIDIA PhysX (its CPU part) and z3d's C interface to it (wrapper/z3d_physx.cpp)
//! into one library.
//!
//! PhysX's source comes from `Z3D_PHYSX_DIR` when set (z3d sets it), otherwise from where z3d
//! keeps it: `~/.z3d/physics/physx/<version>`. z3d downloads it the first time a game picks
//! PhysX; `z3d setup physx` downloads it ahead of time.
//!
//! NVIDIA builds PhysX for Windows and Linux only. Its code still knows macOS, and with three
//! small fixes (applied here to copies, never to the downloaded source) it builds and runs
//! there too. On Arm, PhysX uses its plain (non-SIMD) math, as NVIDIA's own Linux Arm build
//! does.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// The PhysX version z3d's interface is written for.
const PHYSX_VERSION: &str = "5.9.1";

/// PhysX's CPU modules (its GPU modules need CUDA).
const MODULES: [&str; 15] = [
    "foundation",
    "common",
    "geomutils",
    "lowlevel",
    "lowlevelaabb",
    "lowleveldynamics",
    "physx",
    "physxcharacterkinematic",
    "physxcooking",
    "physxextensions",
    "physxmetadata",
    "scenequery",
    "simulationcontroller",
    "task",
    "immediatemode",
];

/// Folders of PhysX's source that aren't built here.
const LEFT_OUT: [&str; 6] = ["compiler", "cudamanager", "physxgpu", "physxvehicle", "pvdruntime", "pvddom"];

/// Fixes for macOS and Android: each file, with (text in it, replacement). Each text must be
/// found, so a new PhysX version can't quietly change what they fix. Every fix is right on
/// every platform.
const FIXES: [(&str, &[(&str, &str)]); 5] = [
    // The FPU control uses Intel's SSE registers on Macs; Arm Macs use the standard C calls,
    // as Linux does.
    (
        "foundation/unix/FdUnixFPU.cpp",
        &[("#if PX_OSX\n", "#if PX_OSX && PX_INTEL_FAMILY\n"), ("#elif PX_OSX\n", "#elif PX_OSX && PX_INTEL_FAMILY\n")],
    ),
    // On macOS, `size_t` and `uint64_t` are different types, so this call was ambiguous.
    (
        "foundation/FdTempAllocator.cpp",
        &[("PxHighestSetBit(PxU32(size) + sizeof(Chunk) - 1)", "PxHighestSetBit(PxU32(PxU32(size) + sizeof(Chunk) - 1))")],
    ),
    // Serialized data from Arm Macs is laid out as Linux Arm's.
    ("physxextensions/src/serialization/SnSerialUtils.cpp", &[("#elif PX_LINUX && PX_A64\n", "#elif (PX_LINUX || PX_OSX) && PX_A64\n")]),
    // Android's C library has no priority-ceiling mutexes (its mutexes don't need them).
    (
        "foundation/unix/FdUnixMutex.cpp",
        &[(
            "#include <sched.h>\n",
            "#include <sched.h>\n#if defined(__ANDROID__)\n#define PTHREAD_PRIO_PROTECT 2\n#define pthread_mutexattr_setprioceiling(attr, ceiling) 0\n#endif\n",
        )],
    ),
    // Android's C library has no `bits/local_lim.h` (its `limits.h` has what's needed), and
    // can't cancel threads (PhysX only does to stop one forcibly, which its own never need).
    (
        "foundation/unix/FdUnixThread.cpp",
        &[
            (
                "#if !PX_APPLE_FAMILY && !defined(__CYGWIN__) && !PX_EMSCRIPTEN\n#include <bits/local_lim.h>",
                "#if !PX_APPLE_FAMILY && !defined(__CYGWIN__) && !PX_EMSCRIPTEN && !defined(__ANDROID__)\n#include <bits/local_lim.h>",
            ),
            ("#include <pthread.h>\n", "#include <pthread.h>\n#if defined(__ANDROID__)\n#define pthread_cancel(thread) 0\n#endif\n"),
        ],
    ),
];

fn main() {
    println!("cargo:rerun-if-changed=wrapper/z3d_physx.cpp");
    println!("cargo:rerun-if-env-changed=Z3D_PHYSX_DIR");
    let root = source_dir();
    let physx = root.join("physx");
    println!("cargo:rerun-if-changed={}", physx.join("source").display());
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let windows = target_os == "windows";
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    // Physics on NVIDIA graphics cards: on Windows PCs with x86-64 processors, PhysX is built
    // able to load NVIDIA's GPU library (PhysXGpu_64.dll) when the game starts. The library
    // itself isn't built here (it needs NVIDIA's CUDA toolkit); without it, or without an
    // NVIDIA card, the game runs PhysX on the CPU. Every other platform builds exactly the
    // CPU-only PhysX it always has.
    let gpu = windows && target_arch == "x86_64";
    println!("cargo:rustc-check-cfg=cfg(z3d_physx_gpu)");
    if gpu {
        println!("cargo:rustc-cfg=z3d_physx_gpu");
    }

    // Every folder of PhysX's source is an include folder (its files include each other by
    // name), except other platforms' and the GPU's. With GPU support, the one GPU folder kept
    // is the small loader for NVIDIA's GPU library (source/physx/src/gpu).
    let skip = |dir: &Path| {
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let gpu_folder = name.starts_with("gpu") && !(gpu && name == "gpu");
        LEFT_OUT.contains(&name) || gpu_folder || name == if windows { "unix" } else { "windows" }
    };
    let mut includes = vec![physx.join("include")];
    folders(&physx.join("source"), &skip, &mut includes);
    if gpu {
        // Headers the loader and the scene code share with the GPU library.
        includes.push(physx.join("source/physxgpu/include"));
        includes.push(physx.join("source/cudamanager/include"));
    }

    let mut files = Vec::new();
    for module in MODULES {
        cpp_files(&physx.join("source").join(module), &skip, &mut files);
    }
    files.sort();
    // The fixed files are compiled from copies.
    let fixed = out.join("fixed");
    fs::create_dir_all(&fixed).expect("OUT_DIR is writable");
    for (file, changes) in FIXES {
        let original = physx.join("source").join(file);
        let mut text = fs::read_to_string(&original).unwrap_or_else(|e| panic!("Couldn't read PhysX's {file}: {e}"));
        for (from, to) in changes {
            assert!(text.contains(from), "PhysX's {file} has changed: z3d's fix for it no longer applies (PhysX {PHYSX_VERSION} expected)");
            text = text.replace(from, to);
        }
        // Fixes for files this platform doesn't build (Unix files on Windows) aren't needed.
        let Some(at) = files.iter().position(|f| *f == original) else { continue };
        let copy = fixed.join(Path::new(file).file_name().expect("a file"));
        fs::write(&copy, text).expect("OUT_DIR is writable");
        files[at] = copy;
        // Its includes are found next to the original.
        includes.push(original.parent().expect("a folder").to_path_buf());
    }

    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .includes(&includes)
        .files(&files)
        .file("wrapper/z3d_physx.cpp")
        .warnings(false)
        // Physics is far too slow unoptimised, so PhysX is always optimised, as Rust
        // libraries are in z3d's development builds.
        .opt_level(3)
        // PhysX's release settings: no visual debugger connections.
        .define("NDEBUG", None)
        .define("PX_SUPPORT_PVD", "0")
        .define("PX_SUPPORT_OMNI_PVD", "0")
        .define("PX_PHYSX_STATIC_LIB", None);
    if gpu {
        // The same settings NVIDIA's GPU library is built with, and the name it's loaded by.
        build.define("PX_PUBLIC_RELEASE", "1").define("PX_PHYSX_GPU_SHARED_LIB_NAME", "PhysXGpu_64.dll").define("Z3D_PHYSX_GPU", "1");
    } else {
        // On the CPU only.
        build.define("DISABLE_CUDA_PHYSX", None);
    }
    if target_arch != "x86_64" && target_arch != "x86" {
        build.define("PX_SIMD_DISABLED", None);
    }
    if windows {
        build.define("WIN32", None).define("_WINDOWS", None);
    }
    // Flags by compiler: Microsoft's, or clang (which also builds Windows games on a Mac).
    if build.get_compiler().is_like_msvc() {
        build.flag_if_supported("/GR-").flag_if_supported("/EHs-c-").flag_if_supported("/D_HAS_EXCEPTIONS=0");
    } else {
        build.flag("-fno-exceptions");
        // For Windows, PhysX names its allocations with `typeid` unless built by GCC, so it
        // needs run-time type information there.
        if !windows {
            build.flag("-fno-rtti");
        }
        if target_arch == "x86_64" {
            build.flag("-msse4.1").flag("-msse4.2");
        }
    }
    build.compile("z3d_physx");
    if target_os == "linux" || target_os == "android" {
        println!("cargo:rustc-link-lib=dl");
    }
}

/// Where PhysX's source is: a folder holding `physx/include/PxPhysicsAPI.h`.
fn source_dir() -> PathBuf {
    let dir = match env::var_os("Z3D_PHYSX_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => home().join(".z3d").join("physics").join("physx").join(PHYSX_VERSION),
    };
    if !dir.join("physx").join("include").join("PxPhysicsAPI.h").is_file() {
        panic!(
            "\n\nNVIDIA PhysX {PHYSX_VERSION}'s source isn't at {}.\nz3d downloads it when a game picks PhysX \
             (z3d.toml: [physics] engine = \"physx\"); `z3d setup physx` downloads it now. To use another copy, set \
             Z3D_PHYSX_DIR to the folder holding physx/include/PxPhysicsAPI.h.\n\n",
            dir.display()
        );
    }
    dir
}

fn home() -> PathBuf {
    env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

/// Every folder under `dir` (and `dir` itself), leaving out what `skip` says.
fn folders(dir: &Path, skip: &dyn Fn(&Path) -> bool, into: &mut Vec<PathBuf>) {
    if skip(dir) {
        return;
    }
    into.push(dir.to_path_buf());
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    entries.sort();
    for entry in entries {
        folders(&entry, skip, into);
    }
}

/// Every .cpp file under `dir`, leaving out folders `skip` says.
fn cpp_files(dir: &Path, skip: &dyn Fn(&Path) -> bool, into: &mut Vec<PathBuf>) {
    if skip(dir) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            cpp_files(&path, skip, into);
        } else if path.extension().is_some_and(|e| e == "cpp") {
            into.push(path);
        }
    }
}
