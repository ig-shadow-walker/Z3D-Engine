//! z3d's self-checking tools: `z3d shot`, `z3d pause` / `step` / `resume`, `z3d press` and
//! `z3d profile`.

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

/// `z3d shot`: a PNG of what the running game's cameras see. Returns the file it saved.
pub fn shot(out: Option<PathBuf>, camera: Option<&str>, size: Option<(u32, u32)>, colliders: bool, viewpoint: Option<([f32; 3], [f32; 3])>, json: bool) -> Result<u8> {
    let (project, session) = running_game()?;
    // Collider outlines drawn for this picture only, unless they were on already.
    let outlines_were_on = if colliders {
        let before = session.call("z3d.physics_outlines", Some(json!({})))?;
        session.call("z3d.physics_outlines", Some(json!({ "show": true })))?;
        before["shown"] == json!(true)
    } else {
        true
    };
    let result = take_shot(&project, &session, out, camera, size, viewpoint, json);
    if !outlines_were_on {
        let _ = session.call("z3d.physics_outlines", Some(json!({ "show": false })));
    }
    result
}

fn take_shot(
    project: &crate::engine::Project,
    session: &super::Session,
    out: Option<PathBuf>,
    camera: Option<&str>,
    size: Option<(u32, u32)>,
    viewpoint: Option<([f32; 3], [f32; 3])>,
    json: bool,
) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let path = match out {
        Some(path) if path.is_absolute() => path,
        Some(path) => cwd.join(path),
        None => project.dir.join(".z3d").join("shots").join(format!("shot-{}.png", super::now())),
    };
    // Without a window, the size from z3d.toml, as the game would have.
    let (width, height) = match size {
        Some(size) => (Some(size.0), Some(size.1)),
        None if session.headless => {
            let settings = crate::settings::Settings::read(project).unwrap_or_default();
            (settings.window.width, settings.window.height)
        }
        None => (None, None),
    };
    let (from, at) = viewpoint.map_or((None, None), |(from, at)| (Some(from), Some(at)));
    let started = session.call("z3d.shot", Some(json!({ "path": path, "camera": camera, "width": width, "height": height, "from": from, "at": at })))?;
    let id = started["id"].clone();
    let start = Instant::now();
    loop {
        let status = session.call("z3d.shot_status", Some(json!({ "id": id })))?;
        if status["done"] == json!(true) {
            if let Some(error) = status["error"].as_str() {
                return Err(format!("Couldn't take the picture: {error}"));
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(30) {
            return Err("The game didn't take the picture within 30 seconds.".into());
        }
        thread::sleep(Duration::from_millis(50));
    }
    // Its measurements: evidence of flat, empty or murky pictures (see `picture`).
    let measures = super::picture::measure(&path).ok();
    if json {
        emit(json!({ "event": "shot", "path": path, "width": started["width"], "height": started["height"], "measures": measures }));
    } else {
        println!("{}", path.display());
        eprintln!("{}×{} picture of {}", started["width"], started["height"], camera.unwrap_or("the game's cameras"));
        if let Some(measures) = &measures {
            eprintln!("Measured: {}", super::picture::describe(measures));
        }
    }
    Ok(0)
}

/// One step of game time while z3d controls the clock: 1/60 of a second.
pub const STEP_SECONDS: f64 = 1.0 / 60.0;

/// `z3d pause`, `z3d resume`, and `z3d step` (which waits until the steps have run).
pub fn clock(action: &str, steps: u64, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let mut status = session.call("z3d.clock", Some(json!({ "action": action, "steps": steps })))?;
    if action == "step" {
        let start = Instant::now();
        while status["steps_left"].as_u64().unwrap_or(0) > 0 {
            if start.elapsed() > Duration::from_secs(600) {
                return Err("The steps didn't finish within 10 minutes.".into());
            }
            thread::sleep(Duration::from_millis(10));
            status = session.call("z3d.clock", Some(json!({})))?;
        }
    }
    if json {
        let mut event = status;
        event["event"] = json!("clock");
        emit(event);
    } else {
        let state = if status["controlled"] == json!(true) { "paused" } else { "running" };
        println!("Game time {:.3} s, frame {}; {state}.", status["game_time"].as_f64().unwrap_or(0.0), status["frame"]);
    }
    Ok(0)
}

/// `z3d press <input>`: presses a key or mouse button, released after `hold` steps (while
/// paused) or frames; or `release` it.
/// `z3d click <address>`.
pub fn click(address: &str, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let result = session.call("z3d.click", Some(json!({ "entity": address })))?;
    let clicked = result["clicked"].as_str().unwrap_or(address);
    if json {
        emit(json!({ "event": "click", "clicked": clicked, "how": result["how"] }));
    } else {
        println!("Clicked {clicked} ({}).", result["how"].as_str().unwrap_or(""));
    }
    Ok(0)
}

pub fn press(input: &str, hold: Option<u64>, release: bool, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let params = if release {
        json!({ "input": input, "action": "release" })
    } else {
        json!({ "input": input, "action": "press", "hold": hold.map_or(json!(1), |h| json!(h)) })
    };
    let result = session.call("z3d.input", Some(params))?;
    if json {
        emit(json!({ "event": "input", "input": result["input"], "action": if release { "release" } else { "press" }, "hold": hold }));
    } else if release {
        println!("Released {}.", result["input"].as_str().unwrap_or(input));
    } else {
        println!("Pressed {}{}.", result["input"].as_str().unwrap_or(input), hold.map(|h| format!(", held for {h}")).unwrap_or_default());
    }
    Ok(0)
}

/// `z3d profile`: measures the running game's frames for `seconds`, then prints their times.
pub fn profile(seconds: f64, json: bool) -> Result<u8> {
    if !(seconds > 0.0 && seconds <= 60.0) {
        return Err("Measure for more than 0 and at most 60 seconds (--seconds).".into());
    }
    let (_, session) = running_game()?;
    session.call("z3d.profile", Some(json!({ "reset": true })))?;
    if !json {
        eprintln!("Measuring for {seconds} s...");
    }
    thread::sleep(Duration::from_secs_f64(seconds));
    let stats = session.call("z3d.profile", Some(json!({})))?;
    if stats["frames"].as_u64().unwrap_or(0) == 0 {
        return Err("The game drew no frames while measuring.".into());
    }
    if json {
        let mut event = stats;
        event["event"] = json!("profile");
        event["seconds"] = json!(seconds);
        emit(event);
        return Ok(0);
    }
    let ms = |v: &serde_json::Value| v.as_f64().map_or("-".to_string(), |v| format!("{v:.2}"));
    let row = |name: &str, s: &serde_json::Value| {
        println!("{name:<10} {:>8} {:>8} {:>8} {:>8} {:>8}", ms(&s["average"]), ms(&s["p50"]), ms(&s["p95"]), ms(&s["p99"]), ms(&s["worst"]));
    };
    // A three.js game says how it draws; it draws every frame, with or without a window.
    let threejs = stats["backend"].as_str();
    match threejs {
        Some(backend) => println!(
            "{} frames, {:.1} frames a second, {} objects in the scene, drawing with {backend}{}",
            stats["frames"],
            stats["frames_per_second"].as_f64().unwrap_or(0.0),
            stats["scene_entities"],
            if stats["headless"] == json!(true) { " (headless: frame times there aren't a player's; profile a window from `z3d run`)" } else { "" },
        ),
        None => println!(
            "{} frames, {:.1} frames a second, {} entities from scene files ({} in all){}",
            stats["frames"],
            stats["frames_per_second"].as_f64().unwrap_or(0.0),
            stats["scene_entities"],
            stats["entities"],
            if stats["headless"] == json!(true) { " (headless)" } else { "" },
        ),
    }
    println!();
    println!("{:<10} {:>8} {:>8} {:>8} {:>8} {:>8}", "ms", "average", "p50", "p95", "p99", "worst");
    row("update", &stats["update_ms"]);
    if threejs.is_none() {
        row("  physics", &stats["physics_ms"]);
    }
    row("render", &stats["render_ms"]);
    if threejs.is_none() {
        row("  waiting", &stats["wait_ms"]);
    }
    row("frame", &stats["frame_ms"]);
    let passes = stats["render_passes"].as_array().cloned().unwrap_or_default();
    if threejs.is_some() {
        println!();
        println!(
            "The last frame: {} draw calls, {} triangles. (update: the game's systems for a tick; render: three.js's render call on the CPU; the GPU's own time shows in the frame time.)",
            stats["draw_calls"], stats["triangles"]
        );
        println!();
        match stats["limited_by"].as_str() {
            Some("display") => println!("Frames keep to the screen's refresh: the browser waits for it, so there's room to spare."),
            Some("gpu") => println!("Limited by the GPU: fewer draw calls (share materials, InstancedMesh), smaller shadow maps, fewer post-processing passes, a lower pixel ratio."),
            Some("update") => println!("Limited by the game's own systems: the code in src/ is the place to look."),
            _ => {}
        }
        if stats["headless"] == json!(true) {
            println!("Headless: frame times aren't a player's (draw calls and triangles are). Real frame times come from a window (`z3d run`, then `z3d profile`), which the person sees.");
        }
        return Ok(0);
    } else if passes.is_empty() && stats["headless"] == json!(true) {
        println!();
        println!("No render times: without a window the game draws nothing (except for z3d shot).");
        println!("Profile a game started with `z3d run` to see them.");
    } else if !passes.is_empty() {
        println!();
        println!("{:<32} {:>8} {:>8}", "render pass (ms)", "cpu", "gpu");
        for pass in &passes {
            println!("{:<32} {:>8} {:>8}", pass["pass"].as_str().unwrap_or("?"), ms(&pass["cpu_ms"]), ms(&pass["gpu_ms"]));
        }
        if passes.iter().all(|p| p["gpu_ms"].is_null()) {
            println!("(No GPU times: this graphics API doesn't report them. Vulkan and DirectX 12 do.)");
        }
    }
    println!();
    match stats["limited_by"].as_str() {
        Some("frame_rate_goal") => println!(
            "Frames keep to the frame-rate goal ({} a second): they wait for it, so these times don't show how much room is left. To measure that, set target_fps = \"max\" and vsync = false for the measurement (`z3d render set target_fps max`, `z3d render set vsync false`).",
            stats["goal_fps"].as_f64().map_or("-".into(), |f| format!("{f:.0}"))
        ),
        Some("gpu") => println!("Limited by the GPU: frames take clearly longer than the CPU's work. Lower settings that cost GPU time (render_scale, anti_aliasing, ambient_occlusion, shadows.map_size, bloom)."),
        Some("render_thread") => println!("Limited by preparing the drawing on the CPU (the render thread): fewer things drawn, fewer shadow-casting lights (shadows.max_lights) and fewer cameras help; the render scale doesn't."),
        Some("update") => println!("Limited by the game's own update on the CPU (its systems{}): the game's code is the place to look; render settings won't help.", if stats["physics_ms"]["average"].as_f64().unwrap_or(0.0) > stats["update_ms"]["average"].as_f64().unwrap_or(1.0) * 0.5 { ", mostly physics" } else { "" }),
        _ => {}
    }
    println!();
    println!("update: the game's systems on the CPU each frame (physics is part of it). render: preparing");
    println!("the drawing on the render thread, alongside the next update; waiting: the render thread");
    println!("waiting for the window's next picture (for the GPU, or the screen). frame: time from one");
    println!("frame to the next (held to the frame-rate goal, or 60 a second headless).");
    Ok(0)
}
