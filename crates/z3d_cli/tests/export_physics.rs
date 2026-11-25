//! End-to-end test: a game with each physics engine built from C++ (Jolt, then PhysX) exports
//! for every platform. Their C++ is the part most likely to break on a platform, so this
//! checks what matters for it on each: Linux programs need no C++ library the PC may lack,
//! Windows programs carry Microsoft's C++ runtime in them, and Android apps hold every library
//! their game needs.
//!
//! It builds 14 exports, so it's ignored by default:
//! `cargo test -p z3d_cli --test export_physics -- --ignored`. It needs every platform's tools
//! (`z3d setup android`, `z3d setup windows`, `z3d setup linux`, and Xcode).

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn z3d(args: &[&str], cwd: &Path) -> Output {
    let workspace_target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    Command::new(env!("CARGO_BIN_EXE_z3d"))
        .args(args)
        .current_dir(cwd)
        .env("CARGO_TARGET_DIR", workspace_target)
        .env_remove("Z3D_ENGINE_DIR")
        .env_remove("Z3D_BEVY_DIR")
        .stdin(Stdio::null())
        .output()
        .expect("z3d should start")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn contains(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Exports the game for `target`, returning its `export_finished` events.
fn export(game: &Path, engine: &str, target: &[&str]) -> Vec<Value> {
    let mut args = vec!["build", "--target"];
    args.extend(target);
    args.extend(["--lto", "off", "--codegen-units", "16", "--json"]);
    let output = z3d(&args, game);
    assert_eq!(output.status.code(), Some(0), "{engine} {target:?}\nstdout: {}\nstderr: {}", text(&output.stdout), text(&output.stderr));
    text(&output.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["event"] == "export_finished")
        .collect()
}

#[test]
#[ignore = "builds 14 exports; run with `cargo test -p z3d_cli --test export_physics -- --ignored`"]
fn jolt_and_physx_games_export_for_every_platform() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-physics-export-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    assert!(z3d(&["new", "physics-probe", "--physics", "jolt"], &dir).status.success());
    let game = dir.join("physics-probe");

    for engine in ["jolt", "physx"] {
        let settings = fs::read_to_string(game.join("z3d.toml")).unwrap();
        let switched: String = settings
            .lines()
            .map(|line| if line.starts_with("engine = ") { format!("engine = \"{engine}\"") } else { line.to_string() })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(game.join("z3d.toml"), switched + "\n").unwrap();

        // Linux: no C++ library (it's linked in), nothing newer than glibc 2.31.
        for event in export(&game, engine, &["linux", "--arch", "both"]) {
            let program = fs::read(event["program"].as_str().unwrap()).unwrap();
            for library in ["libstdc++.so", "libc++.so", "libc++abi.so", "libgcc_s.so"] {
                assert!(!contains(&program, library), "{engine} Linux {} needs {library}", event["arch"]);
            }
            for minor in 32..=45 {
                assert!(!contains(&program, &format!("GLIBC_2.{minor}\0")), "{engine} Linux {} asks for glibc 2.{minor}", event["arch"]);
            }
        }

        // Windows: Microsoft's C++ runtime is in the program, not a DLL PCs may lack.
        for event in export(&game, engine, &["windows", "--arch", "x64"]) {
            let exe = fs::read(event["exe"].as_str().unwrap()).unwrap();
            for dll in ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll", "libc++.dll"] {
                assert!(!contains(&exe, dll), "{engine} Windows needs {dll}");
            }
        }

        // Android: the app holds every library the game's needs.
        let events = export(&game, engine, &["android"]);
        let apk = PathBuf::from(events[0]["apk"].as_str().unwrap());
        let mut zip = zip::ZipArchive::new(fs::File::open(&apk).unwrap()).unwrap();
        let names: Vec<String> = zip.file_names().map(|name| name.unwrap().into_owned()).collect();
        let game_library = names.iter().find(|n| n.starts_with("lib/arm64-v8a/") && n.ends_with(".so") && !n.contains("c++")).unwrap().clone();
        let mut library = Vec::new();
        zip.by_name(&game_library).unwrap().read_to_end(&mut library).unwrap();
        if contains(&library, "libc++_shared.so") {
            assert!(names.iter().any(|n| n == "lib/arm64-v8a/libc++_shared.so"), "{engine} Android needs libc++_shared.so, which the app lacks: {names:?}");
        }

        // Apple: iPhones, the iOS Simulator and Intel Macs (Apple Silicon is this computer).
        assert_eq!(export(&game, engine, &["ios"]).len(), 1, "{engine} iOS");
        assert_eq!(export(&game, engine, &["ios", "--simulator"]).len(), 1, "{engine} iOS Simulator");
        assert_eq!(export(&game, engine, &["macos", "--chip", "intel"]).len(), 1, "{engine} Intel Mac");
    }

    let _ = fs::remove_dir_all(&dir);
}
