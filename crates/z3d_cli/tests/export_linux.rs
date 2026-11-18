//! End-to-end tests for `z3d build --target linux`.
//!
//! The export test builds twice (x64 and ARM), so it's ignored by default:
//! `cargo test -p z3d_cli --test export_linux -- --ignored`. It needs the Linux tools
//! (`z3d setup linux`). The programs can't run here, so it checks inside them instead:
//! the processor, the system libraries they need, and the newest glibc they ask for.

use std::fs;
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
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("z3d-linux-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// What a Linux program's headers say: its processor, the libraries it needs, and the
/// glibc versions it asks for.
struct ElfInfo {
    machine: u16,
    needed: Vec<String>,
    glibc: Vec<Vec<u32>>,
}

fn read_elf(bytes: &[u8]) -> ElfInfo {
    assert_eq!(&bytes[0..4], b"\x7fELF");
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    let machine = u16_at(0x12);
    let (section_headers, entry_size, count, names_index) = (u64_at(0x28), u16_at(0x3A) as usize, u16_at(0x3C) as usize, u16_at(0x3E) as usize);
    let section = |i: usize| {
        let at = section_headers + i * entry_size;
        (u32_at(at), u64_at(at + 0x18), u64_at(at + 0x20)) // name, offset, size
    };
    let c_string = |at: usize| {
        let end = bytes[at..].iter().position(|&b| b == 0).unwrap() + at;
        String::from_utf8_lossy(&bytes[at..end]).into_owned()
    };
    let (_, names_offset, _) = section(names_index);
    let find = |wanted: &str| (0..count).map(section).find(|(name, _, _)| c_string(names_offset + *name as usize) == wanted).unwrap();
    let (_, dynstr, dynstr_size) = find(".dynstr");
    let (_, dynamic, dynamic_size) = find(".dynamic");
    let needed = (0..dynamic_size / 16)
        .filter(|i| u64_at(dynamic + i * 16) == 1)
        .map(|i| c_string(dynstr + u64_at(dynamic + i * 16 + 8)))
        .collect();
    let strings = String::from_utf8_lossy(&bytes[dynstr..dynstr + dynstr_size]).into_owned();
    let glibc = strings
        .split('\0')
        .filter_map(|s| s.strip_prefix("GLIBC_"))
        .filter_map(|v| v.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u32>>>())
        .collect();
    ElfInfo { machine, needed, glibc }
}

#[test]
#[ignore = "builds for two processors; run with `cargo test -p z3d_cli --test export_linux -- --ignored`"]
fn exports_a_linux_program_folder_and_archive_per_processor() {
    let dir = scratch_dir("probe");
    assert!(z3d(&["new", "linux-probe"], &dir).status.success());
    let game = dir.join("linux-probe");
    fs::create_dir_all(game.join("assets")).unwrap();
    fs::write(game.join("assets/note.txt"), "hello").unwrap();
    let manifest = fs::read_to_string(game.join("Cargo.toml")).unwrap();
    let manifest = manifest.replace("[dependencies]", "[package.metadata.z3d]\ndisplay_name = \"Linux Probe\"\n\n[dependencies]");
    fs::write(game.join("Cargo.toml"), manifest).unwrap();

    let output = z3d(&["build", "--target", "linux", "--arch", "both", "--lto", "off", "--codegen-units", "16", "--json"], &game);
    assert_eq!(output.status.code(), Some(0), "stdout: {}\nstderr: {}", text(&output.stdout), text(&output.stderr));
    let events: Vec<Value> = text(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let build = events.iter().find(|e| e["event"] == "build_finished").unwrap();
    assert_eq!(build["warnings"], serde_json::json!([]), "a clean build has no warnings");
    let exports: Vec<&Value> = events.iter().filter(|e| e["event"] == "export_finished").collect();
    assert_eq!(exports.iter().map(|e| e["arch"].as_str().unwrap()).collect::<Vec<_>>(), ["x64", "arm64"]);

    // Only libraries every desktop Linux has; Wayland, X11 and Vulkan are loaded at runtime.
    let allowed = [
        "libc.so.6", "libm.so.6", "libdl.so.2", "libpthread.so.0", "librt.so.1", "libasound.so.2", "libudev.so.1",
        "ld-linux-x86-64.so.2", "ld-linux-aarch64.so.1",
    ];
    // x86-64 is 62 and ARM64 183 in ELF headers.
    for (arch, machine) in [("x64", 62u16), ("arm64", 183)] {
        let folder = game.join("dist/linux").join(arch).join("Linux Probe");
        let program = folder.join("linux-probe");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(fs::metadata(&program).unwrap().permissions().mode() & 0o111 != 0, "{arch}: runnable");
        }
        let elf = read_elf(&fs::read(&program).unwrap());
        assert_eq!(elf.machine, machine, "{arch}");
        for library in &elf.needed {
            assert!(allowed.contains(&library.as_str()), "{arch} needs {library}: {:?}", elf.needed);
        }
        let newest = elf.glibc.iter().max().unwrap();
        assert!(newest.as_slice() <= [2, 31].as_slice(), "{arch} asks for glibc {newest:?}, newer than 2.31");
        assert_eq!(fs::read_to_string(folder.join("assets/note.txt")).unwrap(), "hello");

        let archive = game.join("dist/linux").join(arch).join(format!("Linux Probe-linux-{arch}.tar.gz"));
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(&archive).unwrap()));
        let mut entries: Vec<(String, u32)> = tar
            .entries()
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.path().unwrap().to_string_lossy().into_owned(), e.header().mode().unwrap())
            })
            .collect();
        entries.sort();
        let program_entry = entries.iter().find(|(p, _)| p == "Linux Probe/linux-probe").expect("program in the archive");
        assert!(program_entry.1 & 0o111 != 0, "{arch}: runnable after unpacking");
        assert!(entries.iter().any(|(p, _)| p == "Linux Probe/assets/note.txt"), "{entries:?}");
    }

    let _ = fs::remove_dir_all(&dir);
}
