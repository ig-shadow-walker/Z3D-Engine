//! End-to-end tests for `z3d build --target windows`.
//!
//! The export test builds twice (x64 and ARM), so it's ignored by default:
//! `cargo test -p z3d_cli --test export_windows -- --ignored`. It needs the Windows tools
//! (`z3d setup windows`). The programs can't run here, so it checks inside them instead:
//! that each is a Windows program for the right processor, opens no console window, and
//! carries its icon and version information.

use std::fs;
use std::io::Read;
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

fn scratch_dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-windows-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn arch_only_applies_to_windows() {
    let dir = scratch_dir("flags");
    assert!(z3d(&["new", "arch-game"], &dir).status.success());
    let output = z3d(&["build", "--target", "macos", "--chip", "intel", "--arch", "arm64"], &dir.join("arch-game"));
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("--arch only applies to --target windows and --target linux"));
    let _ = fs::remove_dir_all(&dir);
}

/// What the program's headers say: its processor, whether it's a window (GUI)
/// program, and its section names.
struct PeInfo {
    machine: u16,
    subsystem: u16,
    sections: Vec<String>,
}

fn read_pe(bytes: &[u8]) -> PeInfo {
    assert_eq!(&bytes[0..2], b"MZ", "a Windows program starts with MZ");
    let pe = u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()) as usize;
    assert_eq!(&bytes[pe..pe + 4], b"PE\0\0");
    let coff = pe + 4;
    let machine = u16::from_le_bytes([bytes[coff], bytes[coff + 1]]);
    let section_count = u16::from_le_bytes([bytes[coff + 2], bytes[coff + 3]]) as usize;
    let optional_size = u16::from_le_bytes([bytes[coff + 16], bytes[coff + 17]]) as usize;
    let optional = coff + 20;
    // The subsystem field sits at offset 68 of the optional header (PE32+).
    let subsystem = u16::from_le_bytes([bytes[optional + 68], bytes[optional + 69]]);
    let sections_at = optional + optional_size;
    let sections = (0..section_count)
        .map(|i| {
            let name = &bytes[sections_at + i * 40..sections_at + i * 40 + 8];
            String::from_utf8_lossy(name).trim_end_matches('\0').to_string()
        })
        .collect();
    PeInfo { machine, subsystem, sections }
}

fn contains_utf16(haystack: &[u8], text: &str) -> bool {
    let needle: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    haystack.windows(needle.len()).any(|w| w == needle.as_slice())
}

#[test]
#[ignore = "builds for two processors; run with `cargo test -p z3d_cli --test export_windows -- --ignored`"]
fn exports_a_windows_program_folder_and_zip_per_processor() {
    let dir = scratch_dir("probe");
    assert!(z3d(&["new", "windows-probe"], &dir).status.success());
    let game = dir.join("windows-probe");
    fs::create_dir_all(game.join("assets")).unwrap();
    fs::write(game.join("assets/note.txt"), "hello").unwrap();
    // Any PNG works as an icon; z3d resizes it.
    let icon = Command::new("sips")
        .args(["-s", "format", "png", "-z", "64", "64", "/System/Library/CoreServices/CoreTypes.bundle/Contents/Resources/GenericApplicationIcon.icns", "--out"])
        .arg(game.join("icon.png"))
        .output();
    let has_icon = icon.is_ok_and(|o| o.status.success());
    let manifest = fs::read_to_string(game.join("Cargo.toml")).unwrap();
    let manifest = manifest.replace(
        "[dependencies]",
        "[package.metadata.z3d]\ndisplay_name = \"Windows Probe\"\n\n[dependencies]",
    );
    fs::write(game.join("Cargo.toml"), manifest).unwrap();

    let output = z3d(&["build", "--target", "windows", "--arch", "both", "--lto", "off", "--codegen-units", "16", "--json"], &game);
    assert_eq!(output.status.code(), Some(0), "stdout: {}\nstderr: {}", text(&output.stdout), text(&output.stderr));
    let events: Vec<Value> = text(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let exports: Vec<&Value> = events.iter().filter(|e| e["event"] == "export_finished").collect();
    assert_eq!(exports.iter().map(|e| e["arch"].as_str().unwrap()).collect::<Vec<_>>(), ["x64", "arm64"]);

    // x64 is 0x8664 and ARM64 is 0xAA64; subsystem 2 is a window (GUI) program, 3 a console one.
    for (arch, machine) in [("x64", 0x8664u16), ("arm64", 0xAA64)] {
        let folder = game.join("dist/windows").join(arch).join("Windows Probe");
        let exe = fs::read(folder.join("Windows Probe.exe")).unwrap();
        let pe = read_pe(&exe);
        assert_eq!(pe.machine, machine, "{arch}");
        assert_eq!(pe.subsystem, 2, "{arch}: no console window");
        assert!(pe.sections.iter().any(|s| s == ".rsrc"), "{arch}: resources are in the program: {:?}", pe.sections);
        assert!(contains_utf16(&exe, "Windows Probe.exe"), "{arch}: version information");
        assert!(contains_utf16(&exe, "0.1.0"), "{arch}: version number");
        if has_icon {
            assert!(exe.windows(8).any(|w| w == b"\x89PNG\r\n\x1a\n"), "{arch}: icon images");
        }
        assert_eq!(fs::read_to_string(folder.join("assets/note.txt")).unwrap(), "hello");

        let zip_path = game.join("dist/windows").join(arch).join(format!("Windows Probe-windows-{arch}.zip"));
        let mut zip = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
        let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        assert!(names.contains(&"Windows Probe/Windows Probe.exe".to_string()), "{names:?}");
        assert!(names.contains(&"Windows Probe/assets/note.txt".to_string()), "{names:?}");
        let mut note = String::new();
        zip.by_name("Windows Probe/assets/note.txt").unwrap().read_to_string(&mut note).unwrap();
        assert_eq!(note, "hello");
    }

    let _ = fs::remove_dir_all(&dir);
}
