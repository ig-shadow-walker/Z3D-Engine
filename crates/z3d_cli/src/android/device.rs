//! Android phones and emulators, through `adb`: finding them, installing a game, starting
//! it and following its output in Android's log.

use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::engine::Result;
use crate::run::emit;

/// The tag the engine gives the game's output in Android's log.
const GAME_LOG_TAG: &str = "game";
/// Matches `z3d_engine::EXIT_CODE_MARKER`.
const EXIT_CODE_MARKER: &str = "z3d:exit-code:";
/// Matches the engine's `debug.z3d.run` property.
const RUN_BY_Z3D_PROPERTY: &str = "debug.z3d.run";

/// A phone or emulator `adb` can see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    /// `device` when ready; `unauthorized` until the phone allows this computer.
    pub state: String,
    pub model: String,
}

impl Device {
    pub fn is_emulator(&self) -> bool {
        self.serial.starts_with("emulator-")
    }

    pub fn ready(&self) -> bool {
        self.state == "device"
    }

    pub fn label(&self) -> String {
        if self.model.is_empty() { self.serial.clone() } else { self.model.replace('_', " ") }
    }
}

pub struct Adb {
    pub path: PathBuf,
}

impl Adb {
    fn command(&self) -> Command {
        let mut command = Command::new(&self.path);
        command.stdin(Stdio::null());
        command
    }

    fn on(&self, device: &Device) -> Command {
        let mut command = self.command();
        command.args(["-s", &device.serial]);
        command
    }

    fn shell(&self, device: &Device, args: &[&str]) -> Result<String> {
        let output = self
            .on(device)
            .arg("shell")
            .args(args)
            .output()
            .map_err(|e| format!("Couldn't run adb: {e}"))?;
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// The phones and emulators connected now.
    pub fn devices(&self) -> Result<Vec<Device>> {
        let output = self.command().args(["devices", "-l"]).output().map_err(|e| format!("Couldn't run adb: {e}"))?;
        Ok(parse_devices(&String::from_utf8_lossy(&output.stdout)))
    }

    pub fn install(&self, device: &Device, apk: &Path) -> Result<()> {
        let output = self
            .on(device)
            .args(["install", "-r", "-t"])
            .arg(apk)
            .output()
            .map_err(|e| format!("Couldn't run adb: {e}"))?;
        if output.status.success() {
            return Ok(());
        }
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        let hint = if text.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") {
            " An older copy signed with a different key is installed: uninstall the game from the phone and try again."
        } else if text.contains("INSTALL_FAILED_USER_RESTRICTED") {
            " The phone refused the install: allow installing over USB in Developer options, or accept the prompt on the phone."
        } else {
            ""
        };
        Err(format!("Couldn't install the game on {}: {}{hint}", device.label(), text.trim()))
    }
}

pub fn parse_devices(text: &str) -> Vec<Device> {
    text.lines()
        .skip_while(|line| !line.starts_with("List of devices"))
        .skip(1)
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let serial = words.next()?.to_string();
            let state = words.next()?.to_string();
            let model = words.find_map(|w| w.strip_prefix("model:")).unwrap_or_default().to_string();
            Some(Device { serial, state, model })
        })
        .collect()
}

/// How a game run on a device ended.
pub struct Ended {
    pub code: Option<i32>,
    pub stopped: bool,
    /// Android's crash report for the game, when it crashed.
    pub crash: Option<String>,
}

/// Starts the installed game and follows its output until it ends. In JSON mode the game's
/// output goes to stderr.
pub fn launch(adb: &Adb, device: &Device, package: &str, json: bool) -> Result<Ended> {
    // Tell the engine `z3d run` started it, clear old crash reports, start the game.
    let _ = adb.shell(device, &["setprop", RUN_BY_Z3D_PROPERTY, "1"]);
    let _ = adb.on(device).args(["logcat", "-b", "crash", "-c"]).output();
    let _ = adb.shell(device, &["am", "force-stop", package]);
    let started = adb
        .on(device)
        .args(["shell", "am", "start", "-W", "-n", &format!("{package}/.MainActivity")])
        .output()
        .map_err(|e| format!("Couldn't run adb: {e}"))?;
    let started_text = String::from_utf8_lossy(&started.stdout);
    if !started.status.success() || started_text.contains("Error") {
        let _ = adb.shell(device, &["setprop", RUN_BY_Z3D_PROPERTY, "0"]);
        return Err(format!("Couldn't start the game on {}: {}", device.label(), started_text.trim()));
    }

    let mut pid = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while pid.is_none() && Instant::now() < deadline {
        pid = adb.shell(device, &["pidof", package])?.split_whitespace().next().map(str::to_string);
        if pid.is_none() {
            thread::sleep(Duration::from_millis(200));
        }
    }
    let Some(pid) = pid else {
        let _ = adb.shell(device, &["setprop", RUN_BY_Z3D_PROPERTY, "0"]);
        let crash = crash_report(adb, device);
        return Ok(Ended { code: None, stopped: false, crash });
    };
    if json {
        emit(json!({ "event": "game_started", "device": device.label(), "serial": device.serial, "pid": pid }));
    }

    let (sender, receiver) = mpsc::channel::<i32>();
    let mut logcat: Child = adb
        .on(device)
        // Only the game's own output: Bevy also copies its log to Android's log under
        // other tags, and Android's own messages about the app aren't the game's.
        .args(["logcat", "-v", "raw", &format!("--pid={pid}"), &format!("{GAME_LOG_TAG}:V"), "*:S"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't run adb logcat: {e}"))?;
    let stdout = logcat.stdout.take().expect("stdout is piped");
    let reader = thread::spawn(move || {
        let mut out: Box<dyn Write> = if json { Box::new(io::stderr()) } else { Box::new(io::stdout()) };
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let line = line.trim_end_matches('\r');
            if line.starts_with("--------- beginning of") {
                continue;
            }
            if let Some(code) = line.strip_prefix(EXIT_CODE_MARKER).and_then(|c| c.trim().parse().ok()) {
                let _ = sender.send(code);
                continue;
            }
            let _ = writeln!(out, "{line}");
            let _ = out.flush();
        }
    });

    let interrupts = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&interrupts);
    let _ = ctrlc::set_handler(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let mut asked_to_stop = false;
    let mut code = None;
    loop {
        if let Ok(c) = receiver.try_recv() {
            code = Some(c);
        }
        if interrupts.load(Ordering::SeqCst) > 0 && !asked_to_stop {
            asked_to_stop = true;
            let _ = adb.shell(device, &["am", "force-stop", package]);
        }
        let running = adb.shell(device, &["pidof", package]).unwrap_or_default();
        if !running.split_whitespace().any(|p| p == pid) {
            break;
        }
        thread::sleep(Duration::from_millis(400));
    }
    // Let the last lines arrive, then stop following the log.
    thread::sleep(Duration::from_millis(300));
    let _ = logcat.kill();
    let _ = logcat.wait();
    let _ = reader.join();
    if let Ok(c) = receiver.try_recv() {
        code = Some(c);
    }
    let _ = adb.shell(device, &["setprop", RUN_BY_Z3D_PROPERTY, "0"]);
    let stopped = asked_to_stop && code.is_none();
    let crash = if code.is_none() && !stopped { crash_report(adb, device) } else { None };
    Ok(Ended { code, stopped, crash })
}

/// Android's crash log since it was cleared at launch, if anything crashed.
fn crash_report(adb: &Adb, device: &Device) -> Option<String> {
    let output = adb.on(device).args(["logcat", "-b", "crash", "-d", "-v", "raw"]).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with("--------- beginning of")).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Waits for an Android device that's ready, telling people what to do in the meantime.
pub fn wait_for_device(adb: &Adb, want_emulator: bool, requested: Option<&str>, json: bool) -> Result<Device> {
    let deadline = Instant::now() + Duration::from_secs(if json { 0 } else { 300 });
    let mut told = String::new();
    loop {
        let devices = adb.devices()?;
        let matching: Vec<&Device> = devices
            .iter()
            .filter(|d| match requested {
                Some(wanted) => d.serial == wanted || d.label().eq_ignore_ascii_case(wanted),
                None => d.is_emulator() == want_emulator,
            })
            .collect();
        if let Some(device) = matching.iter().find(|d| d.ready()) {
            return Ok((*device).clone());
        }
        let advice = if matching.iter().any(|d| d.state == "unauthorized") {
            "The phone hasn't allowed this computer yet: unlock it and tap Allow on the \"Allow USB debugging?\" prompt."
                .to_string()
        } else if want_emulator {
            "Waiting for the emulator to start...".to_string()
        } else {
            PHONE_STEPS.to_string()
        };
        if Instant::now() >= deadline {
            return Err(advice);
        }
        if advice != told {
            eprintln!("{advice}");
            told = advice;
        }
        thread::sleep(Duration::from_secs(1));
    }
}

pub const PHONE_STEPS: &str = "Connect your Android phone with a USB cable. If it's the first time:\n  \
     1. On the phone, open Settings > About phone and tap Build number seven times (it unlocks Developer options).\n  \
     2. In Settings > Developer options, turn on USB debugging.\n  \
     3. Connect the cable and tap Allow when the phone asks about this computer.\nWaiting for the phone...";

/// Waits until a just-started emulator has finished starting Android.
pub fn wait_for_boot(adb: &Adb, device: &Device) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(240);
    while Instant::now() < deadline {
        if adb.shell(device, &["getprop", "sys.boot_completed"])? == "1" {
            return Ok(());
        }
        thread::sleep(Duration::from_secs(1));
    }
    Err("The emulator didn't finish starting within 4 minutes.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_adb_devices() {
        let text = "* daemon started successfully\nList of devices attached\n\
                    R5CT1234ABC            device usb:1-1 product:o1q model:SM_G991B device:o1q transport_id:1\n\
                    emulator-5554          device product:sdk_gphone64_arm64 model:sdk_gphone64_arm64 device:emu64a\n\
                    0A1B2C3D               unauthorized usb:1-2 transport_id:3\n\n";
        let devices = parse_devices(text);
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].label(), "SM G991B");
        assert!(devices[0].ready() && !devices[0].is_emulator());
        assert!(devices[1].is_emulator());
        assert_eq!(devices[2].state, "unauthorized");
        assert_eq!(devices[2].label(), "0A1B2C3D");
    }
}
