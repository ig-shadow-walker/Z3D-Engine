//! z3d standing in for the C compiler, linker, archiver and `pkg-config` while Cargo
//! cross-compiles for Linux. The scripts in `~/.z3d/linux/bin` run
//! `z3d __zig <cc|c++|ar> <zig target> ...` and `z3d __pkg-config <libraries> ...`.
//!
//! Zig is a C compiler and linker that can target an older glibc from any computer.
//! Rust passes it a few arguments meant for GCC or for Rust's own linker; those are
//! adjusted here.

use std::process::{Command, ExitCode};

use super::tools::SYSTEM_LIBRARIES;

/// Environment variable with Zig's path.
pub const ZIG_VAR: &str = "Z3D_ZIG";

/// Handles `z3d __zig ...` and `z3d __pkg-config ...`. `None` for every other command.
pub fn handle(args: &[String]) -> Option<ExitCode> {
    match args.get(1).map(String::as_str) {
        Some("__zig") => Some(zig(&args[2..])),
        Some("__pkg-config") => Some(pkg_config(&args[2..])),
        _ => None,
    }
}

fn zig(args: &[String]) -> ExitCode {
    let (Some(tool), Some(target)) = (args.first(), args.get(1)) else {
        eprintln!("z3d __zig: expected a tool and a target");
        return ExitCode::FAILURE;
    };
    let Some(zig) = std::env::var_os(ZIG_VAR) else {
        eprintln!("z3d __zig: {ZIG_VAR} isn't set");
        return ExitCode::FAILURE;
    };
    let mut command = Command::new(zig);
    command.arg(tool);
    if tool != "ar" {
        command.args(["-target", target]);
        command.args(compiler_args(&args[2..]));
    } else {
        command.args(&args[2..]);
    }
    match command.status() {
        Ok(status) => ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8),
        Err(e) => {
            eprintln!("z3d __zig: couldn't run Zig: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Rust's and the `cc` crate's arguments, adjusted for Zig.
pub fn compiler_args(args: &[String]) -> Vec<String> {
    let mut adjusted = Vec::with_capacity(args.len());
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        match arg.as_str() {
            // The target is Zig's, set above.
            "-target" => skip_next = true,
            a if a.starts_with("--target=") => {}
            // Rust asks for its own copy of lld; Zig links with its own.
            a if a.starts_with("-fuse-ld=") || a.starts_with("-B") => {}
            // GCC's unwinding library: Zig provides libunwind instead.
            "-lgcc_s" => adjusted.push("-lunwind".to_string()),
            // A GNU linker setting Zig's linker ignores, with a warning in every build.
            "-Wl,-O1" => {}
            // A workaround for a bug in old Cortex-A53 ARM processors that Zig doesn't
            // accept. Without it, ARM builds can very rarely misbehave on those chips.
            "-Wl,--fix-cortex-a53-843419" => {}
            _ => adjusted.push(arg.clone()),
        }
    }
    adjusted
}

/// Answers `pkg-config [--static] --libs --cflags <name> ...` and
/// `pkg-config [--static] --modversion <name>` for the system libraries z3d provides.
fn pkg_config(args: &[String]) -> ExitCode {
    let Some(libraries) = args.first() else {
        eprintln!("z3d __pkg-config: expected the libraries folder");
        return ExitCode::FAILURE;
    };
    let rest = &args[1..];
    let Some((_, link, version)) = SYSTEM_LIBRARIES
        .iter()
        .find(|(name, _, _)| rest.iter().any(|a| a == name || a.starts_with(&format!("{name} "))))
    else {
        eprintln!("Package not found: z3d only provides {:?} for Linux builds.", SYSTEM_LIBRARIES.map(|l| l.0));
        return ExitCode::FAILURE;
    };
    if rest.iter().any(|a| a == "--modversion") {
        println!("{version}");
    } else {
        println!("-L{libraries} -l{link}");
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjusts_rust_and_cc_arguments_for_zig() {
        let args: Vec<String> = [
            "--target=x86_64-unknown-linux-gnu",
            "-target",
            "x86_64-unknown-linux-gnu",
            "-fuse-ld=lld",
            "-B/rust/lib/gcc-ld",
            "-lgcc_s",
            "-o",
            "game",
            "-Wl,--as-needed",
            "-Wl,-O1",
            "-Wl,--fix-cortex-a53-843419",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(compiler_args(&args), ["-lunwind", "-o", "game", "-Wl,--as-needed"]);
    }
}
