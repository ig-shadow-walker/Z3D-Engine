//! Running games in the iOS Simulator, through Xcode's `simctl`.

use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::engine::Result;
use crate::run::emit;

/// The line a game started by `z3d run` prints when it ends, followed by its exit code.
/// Matches `z3d_engine::EXIT_CODE_MARKER`.
const EXIT_CODE_MARKER: &str = "z3d:exit-code:";
/// Environment variable telling the engine that `z3d run` started the game. Matches
/// `z3d_engine::RUN_BY_Z3D_VAR`.
const RUN_BY_Z3D_VAR: &str = "Z3D_RUN";

/// One iOS Simulator device, such as "iPhone 17" on iOS 27.2.
#[derive(Clone, Debug)]
pub struct Simulator {
    pub udid: String,
    pub name: String,
    /// Such as "iOS 27.2".
    pub runtime: String,
    runtime_version: Vec<u32>,
    pub booted: bool,
}

/// The iOS Simulator devices that can run, newest iOS first.
pub fn available() -> Result<Vec<Simulator>> {
    let output = Command::new("xcrun")
        .args(["simctl", "list", "devices", "available", "--json"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run simctl: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "simctl couldn't list the Simulator devices: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let list: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("simctl's device list wasn't readable: {e}"))?;
    Ok(parse_devices(&list))
}

fn parse_devices(list: &Value) -> Vec<Simulator> {
    let mut devices = Vec::new();
    let Some(runtimes) = list["devices"].as_object() else { return devices };
    for (runtime_id, entries) in runtimes {
        // "com.apple.CoreSimulator.SimRuntime.iOS-27-2" → "iOS 27.2"
        let Some(version) = runtime_id.rsplit('.').next().and_then(|r| r.strip_prefix("iOS-")) else {
            continue;
        };
        let runtime_version: Vec<u32> = version.split('-').filter_map(|n| n.parse().ok()).collect();
        let runtime = format!("iOS {}", version.replace('-', "."));
        for entry in entries.as_array().into_iter().flatten() {
            let (Some(udid), Some(name)) = (entry["udid"].as_str(), entry["name"].as_str()) else { continue };
            devices.push(Simulator {
                udid: udid.to_string(),
                name: name.to_string(),
                runtime: runtime.clone(),
                runtime_version: runtime_version.clone(),
                booted: entry["state"] == "Booted",
            });
        }
    }
    devices.sort_by(|a, b| b.runtime_version.cmp(&a.runtime_version));
    devices
}

/// Picks a device: the one asked for (by name or UDID), otherwise one that's already
/// running, otherwise the first iPhone on the newest iOS.
pub fn choose(devices: &[Simulator], requested: Option<&str>) -> Result<Simulator> {
    if devices.is_empty() {
        return Err(
            "No iOS Simulator is installed. Add one in Xcode > Settings > Components, or run \
             `z3d doctor --target ios` to see what's missing."
                .into(),
        );
    }
    let found = match requested {
        Some(wanted) => devices
            .iter()
            .find(|d| d.udid.eq_ignore_ascii_case(wanted))
            .or_else(|| devices.iter().find(|d| d.name.eq_ignore_ascii_case(wanted)))
            .ok_or_else(|| {
                let mut names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
                names.sort_unstable();
                names.dedup();
                format!("There's no iOS Simulator called \"{wanted}\". Available: {}.", names.join(", "))
            })?,
        None => devices
            .iter()
            .find(|d| d.booted)
            .or_else(|| devices.iter().find(|d| d.name.starts_with("iPhone")))
            .unwrap_or(&devices[0]),
    };
    Ok(found.clone())
}

/// Starts the device if it isn't running and waits until it's ready.
pub fn boot(device: &Simulator) -> Result<()> {
    if !device.booted {
        let output = simctl(&["boot", &device.udid])?;
        let already = String::from_utf8_lossy(&output.stderr).contains("current state: Booted");
        if !output.status.success() && !already {
            return Err(format!(
                "Couldn't start the {} Simulator: {}",
                device.name,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
    }
    let ready = simctl(&["bootstatus", &device.udid, "-b"])?;
    if !ready.status.success() {
        return Err(format!("The {} Simulator didn't finish starting.", device.name));
    }
    Ok(())
}

/// Opens the Simulator app on the device, so people can see and play the game.
pub fn show(device: &Simulator) {
    let _ = Command::new("open")
        .args(["-a", "Simulator", "--args", "-CurrentDeviceUDID", &device.udid])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn install(device: &Simulator, app: &Path) -> Result<()> {
    let output = simctl(&["install", &device.udid, &app.to_string_lossy()])?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Couldn't install the game on the {} Simulator: {}",
            device.name,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// How a game run in the Simulator ended.
pub struct Ended {
    /// The game's exit code, when it exited by itself.
    pub code: Option<i32>,
    /// Whether it was stopped with Ctrl+C.
    pub stopped: bool,
    /// A crash report the Simulator wrote for this run, if the game crashed. macOS
    /// doesn't always write one (it limits reports for apps that keep crashing).
    pub crash_report: Option<PathBuf>,
}

impl Ended {
    /// The game ended without an exit code and nobody stopped it.
    pub fn crashed(&self) -> bool {
        self.code.is_none() && !self.stopped
    }
}

enum Line {
    ExitCode(i32),
}

/// Starts the installed game and shows its output until it ends. In JSON mode the game's
/// output goes to stderr, so stdout only carries z3d's events.
pub fn launch(device: &Simulator, bundle_id: &str, executable: &str, args: &[String], json: bool) -> Result<Ended> {
    let started_at = SystemTime::now();
    let mut child = Command::new("xcrun")
        .args(["simctl", "launch", "--console-pty", "--terminate-running-process", &device.udid, bundle_id])
        .args(args)
        .env(format!("SIMCTL_CHILD_{RUN_BY_Z3D_VAR}"), "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't run simctl: {e}"))?;

    if json {
        emit(json!({ "event": "game_started", "device": device.name, "udid": device.udid }));
    }

    let (sender, receiver) = mpsc::channel();
    let stdout = child.stdout.take().expect("stdout is piped");
    let pid_prefix = format!("{bundle_id}: ");
    let reader = thread::spawn(move || {
        let mut out: Box<dyn Write> = if json { Box::new(io::stderr()) } else { Box::new(io::stdout()) };
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let line = line.trim_end_matches('\r');
            // simctl's own "<bundle id>: <process id>" line.
            if line.strip_prefix(&pid_prefix).is_some_and(|pid| pid.trim().parse::<u32>().is_ok()) {
                continue;
            }
            if let Some(code) = line.strip_prefix(EXIT_CODE_MARKER).and_then(|c| c.trim().parse().ok()) {
                let _ = sender.send(Line::ExitCode(code));
                continue;
            }
            let _ = writeln!(out, "{line}");
            let _ = out.flush();
        }
    });
    let stderr = child.stderr.take().expect("stderr is piped");
    let errors = thread::spawn(move || {
        BufReader::new(stderr).lines().map_while(|l| l.ok()).collect::<Vec<String>>()
    });

    let interrupts = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&interrupts);
    let _ = ctrlc::set_handler(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    let mut code = None;
    let mut asked_to_stop: Option<Instant> = None;
    let status = loop {
        for line in receiver.try_iter() {
            let Line::ExitCode(c) = line;
            code = Some(c);
        }
        if let Some(status) = child.try_wait().map_err(|e| format!("Lost track of the game: {e}"))? {
            break status;
        }
        let count = interrupts.load(Ordering::SeqCst);
        if count > 0 && asked_to_stop.is_none() {
            asked_to_stop = Some(Instant::now());
            let _ = simctl(&["terminate", &device.udid, bundle_id]);
        }
        if count > 1 || asked_to_stop.is_some_and(|t| t.elapsed() > Duration::from_secs(5)) {
            let _ = child.kill();
        }
        thread::sleep(Duration::from_millis(50));
    };
    let _ = reader.join();
    for Line::ExitCode(c) in receiver.try_iter() {
        code = Some(c);
    }
    let simctl_errors = errors.join().unwrap_or_default();
    if !status.success() && code.is_none() && asked_to_stop.is_none() {
        return Err(format!(
            "The Simulator couldn't start the game: {}",
            simctl_errors.join("\n").trim()
        ));
    }
    let stopped = asked_to_stop.is_some() && code.is_none();
    let crash_report = if code.is_none() && !stopped { crash_report_since(executable, started_at) } else { None };
    Ok(Ended { code, stopped, crash_report })
}

/// The newest crash report for `executable` written after `since`.
fn crash_report_since(executable: &str, since: SystemTime) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let reports = PathBuf::from(home).join("Library/Logs/DiagnosticReports");
    // The report can take several seconds to appear after the crash, more the first
    // time an app crashes.
    for _ in 0..60 {
        let newest = std::fs::read_dir(&reports)
            .ok()?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{executable}-")))
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .filter(|(modified, _)| *modified >= since)
            .max_by_key(|(modified, _)| *modified);
        if let Some((_, path)) = newest {
            return Some(path);
        }
        thread::sleep(Duration::from_millis(250));
    }
    None
}

fn simctl(args: &[&str]) -> Result<std::process::Output> {
    Command::new("xcrun")
        .arg("simctl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run simctl: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Value {
        json!({ "devices": {
            "com.apple.CoreSimulator.SimRuntime.iOS-26-0": [
                { "udid": "OLD-1", "name": "iPhone 17", "state": "Shutdown" }
            ],
            "com.apple.CoreSimulator.SimRuntime.iOS-27-2": [
                { "udid": "NEW-1", "name": "iPad Air 11-inch (M4)", "state": "Shutdown" },
                { "udid": "NEW-2", "name": "iPhone 17", "state": "Shutdown" }
            ],
            "com.apple.CoreSimulator.SimRuntime.watchOS-12-0": [
                { "udid": "WATCH", "name": "Apple Watch", "state": "Booted" }
            ]
        }})
    }

    #[test]
    fn prefers_a_running_device_then_an_iphone_on_the_newest_ios() {
        let mut devices = parse_devices(&list());
        assert_eq!(devices.len(), 3, "only iOS devices");
        assert_eq!(devices[0].runtime, "iOS 27.2");
        assert_eq!(choose(&devices, None).unwrap().udid, "NEW-2");
        devices[2].booted = true;
        assert_eq!(choose(&devices, None).unwrap().udid, "OLD-1");
    }

    #[test]
    fn finds_a_requested_device_by_name_or_udid() {
        let devices = parse_devices(&list());
        assert_eq!(choose(&devices, Some("iphone 17")).unwrap().udid, "NEW-2");
        assert_eq!(choose(&devices, Some("OLD-1")).unwrap().runtime, "iOS 26.0");
        let missing = choose(&devices, Some("iPhone 3G")).unwrap_err();
        assert!(missing.contains("iPad Air 11-inch (M4), iPhone 17"), "{missing}");
        assert!(choose(&[], None).is_err());
    }
}
