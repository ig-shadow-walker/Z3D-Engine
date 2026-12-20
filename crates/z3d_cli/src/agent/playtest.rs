//! `z3d playtest <file>`: a scripted run of the game that checks what happens.
//!
//! A playtest is a TOML file of steps, run in order on the game with its clock paused, so the
//! same playtest gives the same result every time:
//!
//! ```toml
//! description = "Space makes the cube jump"
//! seed = 7                        # the game's random numbers (default 0)
//!
//! [[steps]]
//! expect = "Spin && Transform.translation.y == 0.75"   # a query that must match something
//!
//! [[steps]]
//! press = "Space"                 # a key or mouse button; `hold = 10` keeps it down 10 steps
//!
//! [[steps]]
//! wait = 30                       # steps of 1/60 s; or `seconds = 0.5`
//!
//! [[steps]]
//! expect = "Spin && Transform.translation.y > 1.5"
//! message = "the cube should have jumped"
//!
//! [[steps]]
//! shot = "jump.png"               # a picture, next to the playtest file
//! ```
//!
//! Other steps: `expect_none = "<query>"` (must match nothing), `count = n` (with `expect`:
//! exactly n), `release = "Space"`, `set = { address = "Cube", target = "Spin.speed", value =
//! "2.0" }` (a live change). Before the steps, the game's scenes are reloaded from their
//! files, so each run starts from them. `scene = "scenes/systems/telekinesis.bsn"` (top level)
//! plays that scene in place of the start scene.
//!
//! `restart = true` closes the game and starts it afresh, keeping its player data (saves,
//! volumes, bindings): to check that what's kept between runs is.
//!
//! Physics steps: `push = { address = "Ball", impulse = "0,5,0" }` (also `angular` and `at`),
//! `gravity = "0,-20,0"`, `expect_touching = ["Ball", "Floor"]` and `expect_not_touching =
//! ["Ball", "Floor"]` (whether the first touches the second, or a collider under it).
//!
//! Animation steps: `anim = { address = "Hero", set = { speed = 3.0 } }` (params; or `trigger =
//! "jump"`, or `state = "run"` with `layer` and `fade`), and `expect_state = { address =
//! "Hero", state = "run" }` (with `layer`; the base layer's by default).
//!
//! Navigation steps: `nav = { address = "Guard", to = "Door" }` (or `to = [x, y, z]`; leave
//! `to` out to stop it), `expect_arrived = "Guard"` (it got to its target), and
//! `expect_reachable = { from = "Guard", to = "Door", reachable = true }` (with `kind`).
//!
//! 2D lighting steps: `expect_light = { at = "Thief", max = 0.2 }` (how lit a point is: `at` an
//! entity's address or [x, y]; `min` and `max` from 0, dark, to 1 and above).
//!
//! UI steps: `click = "Menu/Start"` (presses a button as a click would: its `Activate`, or
//! `Interaction::Pressed` for a frame).
//!
//! Particle steps: `expect_particles = { address = "Fire", min = 10, max = 500 }` (how many
//! are alive; `max = 0`: none).
//!
//! Cloth steps: `wind = { speed = 6.0, direction = [1, 0, 0], gusts = 0.0 }` (any of the wind's
//! values), `cloth = { address = "Hero", reset = true }` (or `hold = true` / `hold = false`),
//! and `expect_cloth = { address = "Hero", settled = true, max_stretch = 0.1, inside_body = 0
//! }` (any of: whether it hangs still, the most any edge may be stretched as a share, and the
//! most vertices that may be inside its body shapes; with `moving = true`, that it isn't still).

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use super::Session;
use crate::engine::Result;
use crate::run::emit;

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Playtest {
    #[serde(default)]
    pub description: Option<String>,
    /// The seed for the game's random numbers.
    #[serde(default)]
    pub seed: Option<u64>,
    /// The scene to play in place of the start scene (a system's sandbox scene, such as
    /// `scenes/systems/telekinesis.bsn`). Without it, the start scene.
    #[serde(default)]
    pub scene: Option<String>,
    pub steps: Vec<Step>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub wait: Option<u64>,
    pub seconds: Option<f64>,
    pub press: Option<String>,
    pub hold: Option<u64>,
    /// An action's value when pressed (a number, or [x, y]), or a stick's.
    pub value: Option<serde_json::Value>,
    /// Which player presses an action (1 is the first).
    pub player: Option<u64>,
    /// Move the virtual gamepad's stick ("left" or "right") to `value`.
    pub stick: Option<String>,
    /// Expect a sound file to have started playing since the last check of it (or since
    /// the playtest began).
    pub expect_sound: Option<String>,
    /// Save the game in a slot.
    pub save: Option<String>,
    /// Load a slot's save.
    pub load: Option<String>,
    pub release: Option<String>,
    pub expect: Option<String>,
    pub expect_none: Option<String>,
    pub count: Option<u64>,
    pub message: Option<String>,
    pub set: Option<LiveSet>,
    pub shot: Option<String>,
    pub push: Option<Push>,
    pub gravity: Option<String>,
    pub expect_touching: Option<[String; 2]>,
    pub expect_not_touching: Option<[String; 2]>,
    pub anim: Option<AnimStep>,
    pub expect_state: Option<ExpectState>,
    pub expect_particles: Option<ExpectParticles>,
    pub wind: Option<toml::Table>,
    pub cloth: Option<ClothStep>,
    pub expect_cloth: Option<ExpectCloth>,
    pub nav: Option<NavStep>,
    pub expect_arrived: Option<String>,
    pub expect_reachable: Option<ExpectReachable>,
    pub expect_light: Option<ExpectLight>,
    pub click: Option<String>,
    /// Close the game and start it again, keeping its player data.
    pub restart: Option<bool>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ExpectLight {
    pub at: toml::Value,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct NavStep {
    pub address: String,
    pub to: Option<toml::Value>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ExpectReachable {
    pub from: toml::Value,
    pub to: toml::Value,
    pub kind: Option<String>,
    pub reachable: Option<bool>,
}

/// A place in a playtest: an entity's address, or [x, y, z].
fn nav_place(v: &toml::Value) -> Value {
    match v {
        toml::Value::String(s) => json!(s),
        toml::Value::Array(l) => json!(l.iter().filter_map(|n| n.as_float().or_else(|| n.as_integer().map(|i| i as f64))).collect::<Vec<_>>()),
        other => json!(other.to_string()),
    }
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ExpectParticles {
    pub address: String,
    pub min: Option<u64>,
    pub max: Option<u64>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ClothStep {
    pub address: String,
    pub reset: Option<bool>,
    pub hold: Option<bool>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ExpectCloth {
    pub address: String,
    pub settled: Option<bool>,
    pub moving: Option<bool>,
    pub max_stretch: Option<f64>,
    pub inside_body: Option<u64>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct AnimStep {
    pub address: String,
    pub set: Option<toml::Table>,
    pub trigger: Option<String>,
    pub state: Option<String>,
    pub layer: Option<String>,
    pub fade: Option<f64>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ExpectState {
    pub address: String,
    pub state: String,
    pub layer: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Push {
    pub address: String,
    pub impulse: Option<String>,
    pub angular: Option<String>,
    pub at: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct LiveSet {
    pub address: String,
    pub target: String,
    pub value: Option<String>,
}

impl Step {
    /// What the step does, for reports.
    fn describe(&self) -> String {
        if self.restart.is_some() {
            "restart the game, keeping its player data".into()
        } else if let Some(n) = self.wait {
            format!("wait {n} step{}", if n == 1 { "" } else { "s" })
        } else if let Some(s) = self.seconds {
            format!("wait {s} s")
        } else if let Some(input) = &self.press {
            format!("press {input}{}", self.hold.map(|h| format!(" (hold {h})")).unwrap_or_default())
        } else if let Some(input) = &self.release {
            format!("release {input}")
        } else if let Some(slot) = &self.save {
            format!("save in slot {slot}")
        } else if let Some(slot) = &self.load {
            format!("load slot {slot}")
        } else if let Some(file) = &self.expect_sound {
            format!("expect {file} to have played")
        } else if let Some(stick) = &self.stick {
            format!("move the {stick} stick to {}", self.value.as_ref().map(|v| v.to_string()).unwrap_or_default())
        } else if let Some(query) = &self.expect {
            format!("expect {query}{}", self.count.map(|c| format!(" (×{c})")).unwrap_or_default())
        } else if let Some(query) = &self.expect_none {
            format!("expect none: {query}")
        } else if let Some(set) = &self.set {
            format!("set {} {} {}", set.address, set.target, set.value.as_deref().unwrap_or(""))
        } else if let Some(file) = &self.shot {
            format!("shot {file}")
        } else if let Some(push) = &self.push {
            let parts: Vec<String> = [("", &push.impulse), ("angular ", &push.angular), ("at ", &push.at)]
                .iter()
                .filter_map(|(label, v)| v.as_ref().map(|v| format!("{label}{v}")))
                .collect();
            format!("push {} {}", push.address, parts.join(" "))
        } else if let Some(gravity) = &self.gravity {
            format!("gravity {gravity}")
        } else if let Some([a, b]) = &self.expect_touching {
            format!("expect {a} touching {b}")
        } else if let Some([a, b]) = &self.expect_not_touching {
            format!("expect {a} not touching {b}")
        } else if let Some(anim) = &self.anim {
            let what = match (&anim.set, &anim.trigger, &anim.state) {
                (Some(set), _, _) => format!("set {}", set.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join(", ")),
                (_, Some(t), _) => format!("trigger {t}"),
                (_, _, Some(state)) => format!("go to {state}"),
                _ => String::new(),
            };
            format!("animate {}: {what}", anim.address)
        } else if let Some(button) = &self.click {
            format!("click {button}")
        } else if let Some(l) = &self.expect_light {
            format!("expect the light at {} {}", l.at, match (l.min, l.max) {
                (Some(a), Some(b)) => format!("from {a} to {b}"),
                (Some(a), None) => format!("at least {a}"),
                (None, Some(b)) => format!("at most {b}"),
                _ => "to be anything".into(),
            })
        } else if let Some(n) = &self.nav {
            format!("send {} to {}", n.address, n.to.as_ref().map_or("nowhere (stop)".to_string(), |t| t.to_string()))
        } else if let Some(a) = &self.expect_arrived {
            format!("expect {a} to have arrived")
        } else if let Some(r) = &self.expect_reachable {
            format!("expect {} {}reachable from {}", r.to, if r.reachable == Some(false) { "un" } else { "" }, r.from)
        } else if let Some(e) = &self.expect_particles {
            format!("expect {} to have {} particles", e.address, match (e.min, e.max) {
                (Some(a), Some(b)) => format!("{a} to {b}"),
                (Some(a), None) => format!("at least {a}"),
                (None, Some(b)) => format!("at most {b}"),
                (None, None) => "some".into(),
            })
        } else if let Some(wind) = &self.wind {
            format!("wind {}", wind.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join(", "))
        } else if let Some(c) = &self.cloth {
            format!("{} {}'s cloth", if c.reset == Some(true) { "reset" } else if c.hold == Some(true) { "hold" } else { "release" }, c.address)
        } else if let Some(e) = &self.expect_cloth {
            let mut parts = Vec::new();
            if e.settled == Some(true) {
                parts.push("settled".to_string());
            }
            if e.moving == Some(true) || e.settled == Some(false) {
                parts.push("moving".to_string());
            }
            if let Some(max) = e.max_stretch {
                parts.push(format!("stretched at most {}%", max * 100.0));
            }
            if let Some(max) = e.inside_body {
                parts.push(format!("at most {max} vertices inside its body"));
            }
            format!("expect {}'s cloth {}", e.address, if parts.is_empty() { "running".into() } else { parts.join(", ") })
        } else if let Some(e) = &self.expect_state {
            format!("expect {} in state {}{}", e.address, e.state, e.layer.as_ref().map(|l| format!(" ({l})")).unwrap_or_default())
        } else {
            "(nothing)".into()
        }
    }

    fn actions(&self) -> usize {
        [
            self.wait.is_some(),
            self.seconds.is_some(),
            self.press.is_some(),
            self.release.is_some(),
            self.expect.is_some(),
            self.expect_none.is_some(),
            self.set.is_some(),
            self.shot.is_some(),
            self.push.is_some(),
            self.gravity.is_some(),
            self.expect_touching.is_some(),
            self.expect_not_touching.is_some(),
            self.stick.is_some(),
            self.expect_sound.is_some(),
            self.save.is_some(),
            self.load.is_some(),
            self.anim.is_some(),
            self.expect_state.is_some(),
            self.expect_particles.is_some(),
            self.wind.is_some(),
            self.cloth.is_some(),
            self.expect_cloth.is_some(),
            self.nav.is_some(),
            self.expect_arrived.is_some(),
            self.expect_reachable.is_some(),
            self.expect_light.is_some(),
            self.click.is_some(),
            self.restart == Some(true),
        ]
            .iter()
            .filter(|a| **a)
            .count()
    }
}

impl Playtest {
    pub fn read(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let playtest: Playtest = toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e.to_string().trim_end()))?;
        for (index, step) in playtest.steps.iter().enumerate() {
            if step.actions() != 1 {
                return Err(format!(
                    "{}: step {} needs exactly one of wait, seconds, press, release, expect, expect_none, set, shot, push, gravity, expect_touching, expect_not_touching, stick, expect_sound, save, load, anim, expect_state, expect_particles, wind, cloth, expect_cloth, nav, expect_arrived, expect_reachable, expect_light, click or restart = true",
                    path.display(),
                    index + 1
                ));
            }
            // Physics values are read here too, so a mistake shows before the game is asked.
            let where_ = |problem: String| format!("{}: step {}: {problem}", path.display(), index + 1);
            if let Some(push) = &step.push {
                let action = super::PhysicsAction::Push { address: push.address.clone(), impulse: push.impulse.clone(), angular: push.angular.clone(), at: push.at.clone() };
                super::physics::request(&action, &super::PhysicsFilter::default()).map_err(where_)?;
            }
            if let Some(gravity) = &step.gravity {
                super::physics::request(&super::PhysicsAction::Gravity { gravity: Some(gravity.clone()) }, &super::PhysicsFilter::default()).map_err(where_)?;
            }
            for query in [&step.expect, &step.expect_none].into_iter().flatten() {
                z3d_bsn::parse_query(query).map_err(|e| format!("{}: step {}: {}", path.display(), index + 1, e.display("query", query)))?;
            }
        }
        Ok(playtest)
    }
}

/// The outcome of one run of a playtest.
pub struct Outcome {
    pub passed: bool,
    pub steps: Vec<Value>,
}

/// Runs a playtest on the game the session reaches. A `restart` step replaces the game: the
/// session it ends on comes back with the outcome.
pub fn run(mut session: Session, playtest: &Playtest, folder: &Path, json: bool) -> Result<(Outcome, Session)> {
    prepare(&session, playtest)?;

    let mut passed = true;
    let mut steps = Vec::new();
    // How often each sound had played: expect_sound looks for more.
    let mut sounds = played(&session);
    for (index, step) in playtest.steps.iter().enumerate() {
        let result = if step.restart == Some(true) {
            restart(playtest).map(|new| {
                session = new;
                sounds = played(&session);
                None
            })
        } else {
            run_step(&session, step, folder, &mut sounds)
        };
        let time = session.call("z3d.clock", Some(json!({}))).ok().and_then(|s| s["game_time"].as_f64());
        let (ok, detail) = match result {
            Ok(detail) => (true, detail),
            Err(problem) => (false, Some(problem)),
        };
        let report = json!({ "step": index + 1, "action": step.describe(), "passed": ok, "detail": detail, "game_time": time });
        if json {
            let mut event = report.clone();
            event["event"] = json!("playtest_step");
            emit(event);
        } else {
            let mark = if ok { "✓" } else { "✗" };
            println!("{mark} {:>3}. {}{}", index + 1, step.describe(), detail.as_ref().map(|d| format!("\n        {d}")).unwrap_or_default());
        }
        steps.push(report);
        if !ok {
            passed = false;
            break;
        }
    }
    // A press held past the last step ends with the playtest, and so does its gravity.
    session.call("z3d.input", Some(json!({ "action": "release_all" })))?;
    let _ = session.call("z3d.physics_gravity", Some(json!({ "reset": true })));
    Ok((Outcome { passed, steps }, session))
}

/// A fresh game for the next steps, keeping the player data the last one saved.
fn restart(playtest: &Playtest) -> std::result::Result<Session, String> {
    let (_, session) = super::fresh_paused_game_seeded(Some(playtest.seed.unwrap_or(0)), true)?;
    prepare(&session, playtest)?;
    Ok(session)
}

/// Gets the game ready for the steps: from the scene files, with the clock paused and the
/// random numbers seeded.
fn prepare(session: &Session, playtest: &Playtest) -> Result<()> {
    session.call("z3d.clock", Some(json!({ "action": "pause" })))?;
    // Seeded before the scenes come back, so what draws random numbers as it starts (particle
    // effects, the game's own spawning) draws the same ones every run.
    session.call("z3d.seed", Some(json!({ "seed": playtest.seed.unwrap_or(0) })))?;
    // The playtest's scene (or the start scene, after a playtest that played another).
    match session.call("z3d.open_scene", Some(json!({ "scene": playtest.scene }))) {
        Ok(opened) => {
            if opened["changed"].as_bool() == Some(true) {
                wait_for_open(session, opened["scene"].as_str().unwrap_or_default())?;
            }
        }
        // No start scene, and none asked for: play what's there.
        Err(_) if playtest.scene.is_none() => {}
        Err(e) => return Err(e),
    }
    let status_before = session.call("z3d.scene_status", Some(json!({})))?;
    let reloaded = session.call("z3d.reload", Some(json!({})))?;
    wait_for_reload(session, &status_before, &reloaded)?;
    session.call("z3d.seed", Some(json!({ "seed": playtest.seed.unwrap_or(0) })))?;
    // Gravity as z3d.toml has it, whatever an earlier playtest changed (games without physics
    // have none to reset).
    let _ = session.call("z3d.physics_gravity", Some(json!({ "reset": true })));
    // Nothing held over from before (a `hold` longer than the steps after it).
    session.call("z3d.input", Some(json!({ "action": "release_all" })))?;
    Ok(())
}

/// Waits for a scene `z3d.open_scene` just opened to load (with what it includes).
pub(crate) fn wait_for_open(session: &Session, scene: &str) -> Result<()> {
    let start = Instant::now();
    loop {
        let now = session.call("z3d.scene_status", Some(json!({})))?;
        if let Some(error) = now["files"][scene]["error"]["text"].as_str() {
            return Err(format!("The scene {scene} doesn't load: {error}"));
        }
        if now["files"][scene]["version"].as_u64().unwrap_or(0) > 0 {
            let mut last = now["files"].clone();
            let mut quiet = Instant::now();
            while quiet.elapsed() < Duration::from_millis(250) && start.elapsed() < Duration::from_secs(20) {
                thread::sleep(Duration::from_millis(25));
                let files = session.call("z3d.scene_status", Some(json!({})))?["files"].clone();
                if files != last {
                    last = files;
                    quiet = Instant::now();
                }
            }
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(20) {
            return Err(format!("The scene {scene} didn't load within 20 seconds (is the path right, from assets/?)."));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn wait_for_reload(session: &Session, before: &Value, reloaded: &Value) -> Result<()> {
    let scenes: Vec<String> = reloaded["reloaded"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect();
    let start = Instant::now();
    loop {
        let now = session.call("z3d.scene_status", Some(json!({})))?;
        let done = scenes.iter().all(|scene| now["files"][scene]["version"].as_u64() > before["files"][scene]["version"].as_u64());
        if done {
            for scene in &scenes {
                if let Some(error) = now["files"][scene]["error"]["text"].as_str() {
                    return Err(format!("The scene {scene} doesn't load: {error}"));
                }
            }
            // A file that includes others (prefabs) loads again when they do: wait until no
            // file has loaded for a few frames' time, so the steps start on the final scenes.
            let mut last = now["files"].clone();
            let mut quiet = Instant::now();
            while quiet.elapsed() < Duration::from_millis(250) && start.elapsed() < Duration::from_secs(20) {
                thread::sleep(Duration::from_millis(25));
                let files = session.call("z3d.scene_status", Some(json!({})))?["files"].clone();
                if files != last {
                    last = files;
                    quiet = Instant::now();
                }
            }
            // And until every animated model has loaded: one that finishes loading a step
            // later would start its clips later, and the run would end differently.
            while start.elapsed() < Duration::from_secs(60) {
                let loading = session.call("z3d.scene_status", Some(json!({})))?["loading_animators"].as_u64().unwrap_or(0);
                if loading == 0 {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(20) {
            return Err("The game didn't reload its scenes within 20 seconds.".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Runs one step. Ok carries a detail to show; Err says why it failed.
/// How many times each sound file has played (none for games without audio).
fn played(session: &Session) -> std::collections::HashMap<String, u64> {
    session
        .call("z3d.audio", Some(json!({})))
        .ok()
        .and_then(|a| a["played"].as_object().cloned())
        .map(|p| p.into_iter().filter_map(|(file, n)| n.as_u64().map(|n| (file, n))).collect())
        .unwrap_or_default()
}

fn run_step(session: &Session, step: &Step, folder: &Path, sounds: &mut std::collections::HashMap<String, u64>) -> std::result::Result<Option<String>, String> {
    if let Some(anim) = &step.anim {
        let mut params = json!({ "entity": anim.address });
        match (&anim.set, &anim.trigger, &anim.state) {
            (Some(set), None, None) => {
                let values: serde_json::Map<String, Value> = set
                    .iter()
                    .map(|(k, v)| {
                        let v = v.as_float().or_else(|| v.as_integer().map(|i| i as f64)).or_else(|| v.as_bool().map(|b| if b { 1.0 } else { 0.0 }));
                        v.map(|v| (k.clone(), json!(v))).ok_or(format!("anim set: {k} is a number or true/false"))
                    })
                    .collect::<std::result::Result<_, _>>()?;
                params["set"] = Value::Object(values);
            }
            (None, Some(trigger), None) => params["trigger"] = json!(trigger),
            (None, None, Some(state)) => {
                params["state"] = json!(state);
                params["layer"] = json!(anim.layer.as_deref().unwrap_or("base"));
                params["fade"] = json!(anim.fade.unwrap_or(0.0));
            }
            _ => return Err("an anim step has one of set, trigger or state".into()),
        }
        // A big model (a character from Zetta 3D, say) can take longer to load than the steps
        // before this one: its animator is waited for, up to a minute.
        let start = Instant::now();
        loop {
            match session.call("z3d.anim_set", Some(params.clone())) {
                Err(e) if e.to_string().contains("isn't ready yet") && start.elapsed() < Duration::from_secs(60) => thread::sleep(Duration::from_millis(100)),
                other => {
                    other?;
                    break;
                }
            }
        }
        return Ok(None);
    }
    if let Some(button) = &step.click {
        session.call("z3d.click", Some(json!({ "entity": button })))?;
        return Ok(None);
    }
    if let Some(l) = &step.expect_light {
        let r = session.call("z3d.light", Some(json!({ "at": nav_place(&l.at) })))?;
        let level = r["level"].as_f64().unwrap_or(0.0);
        let ok = l.min.is_none_or(|m| level >= m) && l.max.is_none_or(|m| level <= m);
        return if ok { Ok(Some(format!("light level {level}"))) } else { Err(format!("the light there is {level}")) };
    }
    if let Some(n) = &step.nav {
        session.call("z3d.nav_set", Some(json!({ "entity": n.address, "to": n.to.as_ref().map(nav_place) })))?;
        return Ok(None);
    }
    if let Some(address) = &step.expect_arrived {
        let r = session.call("z3d.nav", Some(json!({ "entity": address })))?;
        let agent = &r["agents"][0];
        return if agent["state"] == "Arrived" { Ok(None) } else { Err(format!("{address} is {} at {}, {} from its target", agent["state"].as_str().unwrap_or("?"), agent["at"], agent["distance"])) };
    }
    if let Some(e) = &step.expect_reachable {
        let r = session.call("z3d.nav_set", Some(json!({ "path": { "from": nav_place(&e.from), "to": nav_place(&e.to), "kind": e.kind } })))?;
        let got = r["complete"] == true;
        let wanted = e.reachable.unwrap_or(true);
        return if got == wanted { Ok(Some(format!("{}", if got { format!("a path {} long", r["length"]) } else { "no way there".into() }))) } else { Err(if wanted { "there's no way there".into() } else { format!("there's a way there, {} long", r["length"]) }) };
    }
    if let Some(expect) = &step.expect_particles {
        let result = session.call("z3d.fx", Some(json!({ "entity": expect.address })))?;
        if result["effects"].as_array().is_none_or(Vec::is_empty) {
            return Err(format!("{} has no particle effect (to check an effect is gone, `expect_none` its address)", expect.address));
        }
        let effect = &result["effects"][0];
        if let Some(error) = effect["error"].as_str() {
            return Err(format!("{} can't play: {error}", expect.address));
        }
        let alive = effect["alive"].as_u64().unwrap_or(0);
        let low = expect.min.unwrap_or(if expect.max.is_none() { 1 } else { 0 });
        let high = expect.max.unwrap_or(u64::MAX);
        return if alive >= low && alive <= high { Ok(Some(format!("{alive} alive"))) } else { Err(format!("{} has {alive} particles alive", expect.address)) };
    }
    if let Some(wind) = &step.wind {
        let wind = serde_json::to_value(wind).map_err(|e| format!("wind: {e}"))?;
        session.call("z3d.cloth_set", Some(json!({ "wind": wind })))?;
        return Ok(None);
    }
    if let Some(cloth) = &step.cloth {
        let params = match (cloth.reset, cloth.hold) {
            (Some(true), None) => json!({ "entity": cloth.address, "reset": true }),
            (None, Some(hold)) => json!({ "entity": cloth.address, "enabled": !hold }),
            _ => return Err("a cloth step has `reset = true` or `hold` (true or false)".into()),
        };
        session.call("z3d.cloth_set", Some(params))?;
        return Ok(None);
    }
    if let Some(expect) = &step.expect_cloth {
        let result = session.call("z3d.cloth", Some(json!({ "entity": expect.address })))?;
        let cloth = &result["cloths"][0];
        if let Some(error) = cloth["error"].as_str() {
            return Err(format!("{}'s cloth can't run: {error}", expect.address));
        }
        if cloth["ready"] != true {
            return Err(format!("{}'s cloth hasn't started yet", expect.address));
        }
        let settled = cloth["settled"] == true;
        let stretch = cloth["stretch"].as_f64().unwrap_or(0.0);
        let inside = cloth["inside_body"].as_u64().unwrap_or(0);
        let seen = format!("stretched {:.1}%, moving {} m/s{}, {inside} inside its body", stretch * 100.0, cloth["speed"], if settled { " (settled)" } else { "" });
        if expect.settled == Some(true) && !settled {
            return Err(format!("{}'s cloth hasn't settled: {seen}", expect.address));
        }
        if (expect.settled == Some(false) || expect.moving == Some(true)) && settled {
            return Err(format!("{}'s cloth hangs still: {seen}", expect.address));
        }
        if expect.max_stretch.is_some_and(|max| stretch > max) {
            return Err(format!("{}'s cloth is stretched too far: {seen}", expect.address));
        }
        if expect.inside_body.is_some_and(|max| inside > max) {
            return Err(format!("{}'s cloth is inside its body: {seen}", expect.address));
        }
        return Ok(Some(seen));
    }
    if let Some(expect) = &step.expect_state {
        let result = session.call("z3d.anim", Some(json!({ "entity": expect.address })))?;
        let animator = &result["animators"][0];
        if let Some(error) = animator["error"].as_str() {
            return Err(format!("{} can't play: {error}", expect.address));
        }
        let layer = expect.layer.as_deref().unwrap_or("base");
        let layers = animator["layers"].as_array().cloned().unwrap_or_default();
        let Some(found) = layers.iter().find(|l| l["name"] == layer) else {
            return Err(if animator["ready"] == true { format!("there's no layer {layer}") } else { format!("{} isn't playing yet", expect.address) });
        };
        let state = found["state"].as_str().unwrap_or_default();
        return if state == expect.state { Ok(None) } else { Err(format!("{} is in state {state}, not {}", expect.address, expect.state)) };
    }
    if let Some(slot) = &step.save {
        session.call("z3d.save", Some(json!({ "slot": slot })))?;
        return Ok(None);
    }
    if let Some(slot) = &step.load {
        let result = session.call("z3d.load", Some(json!({ "slot": slot })))?;
        let warnings: Vec<String> = result["loaded"]["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(str::to_string)).collect();
        return Ok((!warnings.is_empty()).then(|| format!("skipped: {}", warnings.join("; "))));
    }
    if let Some(file) = &step.expect_sound {
        let now = played(session);
        let (before, after) = (sounds.get(file).copied().unwrap_or(0), now.get(file).copied().unwrap_or(0));
        sounds.insert(file.clone(), after);
        return if after > before {
            Ok(Some(format!("played {} time{}", after - before, if after - before == 1 { "" } else { "s" })))
        } else {
            let heard: Vec<String> = now.keys().cloned().collect();
            Err(format!("{file} hasn't played{}", if heard.is_empty() { String::new() } else { format!(" (played so far: {})", heard.join(", ")) }))
        };
    }
    let steps = step.wait.or(step.seconds.map(|s| (s / super::STEP_SECONDS).round().max(1.0) as u64));
    if let Some(steps) = steps {
        let mut status = session.call("z3d.clock", Some(json!({ "action": "step", "steps": steps })))?;
        while status["steps_left"].as_u64().unwrap_or(0) > 0 {
            thread::sleep(Duration::from_millis(5));
            status = session.call("z3d.clock", Some(json!({})))?;
        }
        return Ok(None);
    }
    let player = step.player.unwrap_or(1).saturating_sub(1);
    if let Some(input) = &step.press {
        let mut params = json!({ "input": input, "action": "press", "hold": step.hold.unwrap_or(1), "player": player });
        if let Some(value) = &step.value {
            params["value"] = value.clone();
        }
        session.call("z3d.input", Some(params))?;
        return Ok(None);
    }
    if let Some(input) = &step.release {
        session.call("z3d.input", Some(json!({ "input": input, "action": "release", "player": player })))?;
        return Ok(None);
    }
    if let Some(stick) = &step.stick {
        let value = step.value.clone().ok_or("a stick step needs a value, such as value = [0, 1]")?;
        session.call("z3d.actions_set", Some(json!({ "stick": stick, "value": value })))?;
        return Ok(None);
    }
    if let Some(query) = &step.expect {
        let found = session.call("z3d.query", Some(json!({ "query": query })))?;
        let count = found["count"].as_u64().unwrap_or(0);
        let addresses = addresses(&found);
        let ok = match step.count {
            Some(wanted) => count == wanted,
            None => count > 0,
        };
        return if ok {
            Ok(Some(format!("{count} matched: {addresses}")))
        } else {
            let wanted = step.count.map_or("something".to_string(), |c| c.to_string());
            Err(format!(
                "{}: expected {wanted} to match, {count} did{}{}",
                step.message.as_deref().unwrap_or("not as expected"),
                if count > 0 { format!(" ({addresses})") } else { String::new() },
                compared_values(session, query)
            ))
        };
    }
    if let Some(query) = &step.expect_none {
        let found = session.call("z3d.query", Some(json!({ "query": query })))?;
        let count = found["count"].as_u64().unwrap_or(0);
        return if count == 0 {
            Ok(None)
        } else {
            Err(format!("{}: expected nothing to match, {count} did ({})", step.message.as_deref().unwrap_or("not as expected"), addresses(&found)))
        };
    }
    if let Some(set) = &step.set {
        let (component, field, value) = match &set.value {
            Some(value) => {
                let (component, field) = super::split_target(&set.target);
                (component, field.join("."), value.clone())
            }
            None => {
                let parsed = z3d_bsn::parse_component(&set.target).map_err(|e| e.0)?;
                (z3d_bsn::component_name(&parsed).unwrap_or_default(), String::new(), set.target.clone())
            }
        };
        let result = session.call("z3d.set_live", Some(json!({ "address": set.address, "component": component, "field": field, "value": value })))?;
        return Ok(result["component"].as_str().map(str::to_string));
    }
    if let Some(push) = &step.push {
        let action = super::PhysicsAction::Push { address: push.address.clone(), impulse: push.impulse.clone(), angular: push.angular.clone(), at: push.at.clone() };
        let (method, params) = super::physics::request(&action, &super::PhysicsFilter::default())?;
        session.call(method, Some(params))?;
        return Ok(None);
    }
    if let Some(gravity) = &step.gravity {
        let (method, params) = super::physics::request(&super::PhysicsAction::Gravity { gravity: Some(gravity.clone()) }, &super::PhysicsFilter::default())?;
        session.call(method, Some(params))?;
        return Ok(None);
    }
    let touch = step.expect_touching.as_ref().map(|pair| (pair, true)).or(step.expect_not_touching.as_ref().map(|pair| (pair, false)));
    if let Some(([a, b], wanted)) = touch {
        let result = session.call("z3d.physics_touching", Some(json!({ "address": a, "with": b })))?;
        let touching: Vec<&str> = result["touching"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let now = if touching.is_empty() { "nothing".to_string() } else { touching.join(", ") };
        return if result["touches"] == json!(wanted) {
            Ok(Some(format!("touching: {now}")))
        } else {
            let expected = if wanted { "to touch" } else { "not to touch" };
            Err(format!("{}: expected {a} {expected} {b}; it touches {now}", step.message.as_deref().unwrap_or("not as expected")))
        };
    }
    if let Some(file) = &step.shot {
        let path: PathBuf = folder.join(file);
        let started = session.call("z3d.shot", Some(json!({ "path": path })))?;
        let start = Instant::now();
        loop {
            let status = session.call("z3d.shot_status", Some(json!({ "id": started["id"] })))?;
            if status["done"] == json!(true) {
                return match status["error"].as_str() {
                    Some(error) => Err(error.to_string()),
                    None => Ok(Some(match super::picture::measure(&path) {
                        Ok(measures) => format!("{} ({})", path.display(), super::picture::describe(&measures)),
                        Err(_) => path.display().to_string(),
                    })),
                };
            }
            if start.elapsed() > Duration::from_secs(30) {
                return Err("the picture wasn't taken within 30 seconds".into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(None)
}

/// For a failed `expect`: the values its comparisons read, on the entities the rest of the
/// query matches. `name:Fox && Transform.translation.y > 4.0` → `; now: Fox: Transform.translation.y = 3.2`.
fn compared_values(session: &Session, query: &str) -> String {
    let (base, fields) = without_comparisons(query);
    if fields.is_empty() {
        return String::new();
    }
    let Ok(found) = session.call("z3d.query", Some(json!({ "query": base, "show": fields }))) else { return String::new() };
    let entities = found["entities"].as_array().cloned().unwrap_or_default();
    if entities.is_empty() {
        return format!("; nothing matches `{base}`");
    }
    let shown: Vec<String> = entities
        .iter()
        .take(5)
        .map(|e| {
            let values: Vec<String> = e["values"].as_object().into_iter().flatten().map(|(k, v)| format!("{k} = {}", v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect();
            format!("{}: {}", e["address"].as_str().unwrap_or("?"), values.join(", "))
        })
        .collect();
    let more = if entities.len() > 5 { format!(" (and {} more)", entities.len() - 5) } else { String::new() };
    format!("; now: {}{more}", shown.join("; "))
}

/// A query with each comparison (`Health.current < 20`) replaced by its component (`Health`),
/// and the fields compared.
fn without_comparisons(query: &str) -> (String, Vec<String>) {
    let chars: Vec<char> = query.chars().collect();
    let mut out = String::new();
    let mut fields = Vec::new();
    let mut i = 0;
    let path_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | ':');
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            // A quoted value: copied as it is.
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                i += 1;
            }
            i = (i + 1).min(chars.len());
            out.extend(&chars[start..i]);
            continue;
        }
        let op_len = match (c, chars.get(i + 1)) {
            ('=' | '!' | '<' | '>', Some('=')) => 2,
            ('<' | '>', _) => 1,
            _ => 0,
        };
        if op_len == 0 {
            out.push(c);
            i += 1;
            continue;
        }
        // The left side: the path just written.
        let trimmed = out.trim_end().len();
        let left_start = out[..trimmed].char_indices().rev().take_while(|(_, c)| path_char(*c)).last().map_or(trimmed, |(i, _)| i);
        let left = out[left_start..trimmed].to_string();
        // The right side: up to `&&`, `||`, `)` or the end.
        i += op_len;
        let mut depth = 0;
        while i < chars.len() {
            match chars[i] {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' if depth > 0 => depth -= 1,
                ')' => break,
                '&' | '|' if depth == 0 && chars.get(i + 1) == Some(&chars[i]) => break,
                '"' => {
                    i += 1;
                    while i < chars.len() && chars[i] != '"' {
                        i += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        let component = left.split('.').next().unwrap_or(&left).to_string();
        out.truncate(left_start);
        out.push_str(&component);
        out.push(' ');
        if !left.is_empty() {
            fields.push(left);
        }
    }
    (out.split_whitespace().collect::<Vec<_>>().join(" ").replace(" )", ")"), fields)
}

fn addresses(found: &Value) -> String {
    let all: Vec<&str> = found["entities"].as_array().into_iter().flatten().filter_map(|e| e["address"].as_str()).collect();
    if all.len() > 5 { format!("{} and {} more", all[..5].join(", "), all.len() - 5) } else { all.join(", ") }
}

/// `z3d playtest <file>`, and with `twice`, run in two fresh games and compared. With
/// `exported`, the games are built as exports are (only the Bevy types the game uses
/// registered for reflection), and the game is closed afterwards so later commands get a
/// development build again.
pub fn playtest(file: &Path, twice: bool, paused: bool, exported: bool, json: bool) -> Result<u8> {
    let playtest = Playtest::read(file)?;
    if exported {
        // SAFETY: z3d has started no threads yet; the games it starts inherit this.
        unsafe { std::env::set_var(crate::run::TRIM_REFLECTION_VAR, "1") };
    }
    let folder = file.parent().map(Path::to_path_buf).unwrap_or_default();
    if !json && let Some(description) = &playtest.description {
        println!("{description}");
    }
    let runs = if twice { 2 } else { 1 };
    let mut snapshots = Vec::new();
    let mut outcome = None;
    for run_number in 1..=runs {
        // Each run in a game started fresh with its clock paused from the first frame, so
        // nothing has moved before the steps and nothing carries over from before: what the
        // game's code spawned, its resources, player data. One exception: a game a person
        // started with `z3d run` (a window to watch), which a single run plays in.
        let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
        let person_watching = Session::find(&crate::engine::Project::find(&cwd)?).filter(|s| !s.background && !exported);
        let session = match person_watching {
            Some(session) if !twice => session,
            _ => super::fresh_paused_game_seeded(Some(playtest.seed.unwrap_or(0)), false)?.1,
        };
        if twice && !json {
            println!("Run {run_number} of 2:");
        }
        let (result, session) = run(session, &playtest, &folder, json)?;
        if twice {
            snapshots.push(session.call("z3d.snapshot", None)?);
        }
        if exported && !paused {
            let _ = session.call("z3d.quit", None);
        } else if !paused {
            let _ = session.call("z3d.clock", Some(json!({ "action": "resume" })));
        }
        let passed = result.passed;
        outcome = Some(result);
        if !passed {
            break;
        }
    }
    let outcome = outcome.expect("at least one run");
    let total = playtest.steps.len();
    let done = outcome.steps.len();
    let differences = if snapshots.len() == 2 { compare(&snapshots[0], &snapshots[1]) } else { Vec::new() };
    let same = differences.is_empty();
    if json {
        let mut event = json!({ "event": "playtest", "file": file, "passed": outcome.passed, "steps": total, "steps_run": done });
        if snapshots.len() == 2 {
            event["deterministic"] = json!(same);
            event["differences"] = json!(differences);
        }
        emit(event);
    } else {
        if outcome.passed {
            println!("Passed: {total} steps{}.", if twice { ", twice" } else { "" });
        } else {
            println!("Failed at step {done} of {total}.");
        }
        if snapshots.len() == 2 {
            if same {
                println!("Both runs ended the same: every entity's components matched.");
            } else {
                println!("The two runs ended differently ({} difference{}):", differences.len(), if differences.len() == 1 { "" } else { "s" });
                for difference in differences.iter().take(20) {
                    let text = |v: &Value| v.as_str().map_or_else(|| "(not there)".to_string(), str::to_string);
                    let (first, second) = differing_part(&text(&difference["first"]), &text(&difference["second"]));
                    println!(
                        "  {}  {}\n    run 1: {first}\n    run 2: {second}",
                        difference["address"].as_str().unwrap_or("?"),
                        difference["component"].as_str().unwrap_or("?")
                    );
                }
            }
        }
    }
    Ok(if outcome.passed && same { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    #[test]
    fn takes_the_comparisons_out_of_a_query() {
        let (base, fields) = super::without_comparisons("name:Fox && Transform.translation.y > 4.0");
        assert_eq!(base, "name:Fox && Transform");
        assert_eq!(fields, ["Transform.translation.y"]);
        let (base, fields) = super::without_comparisons("tag:enemy && (Health.current <= 20 || Game.phase == Phase::Paused) && !Dead");
        assert_eq!(base, "tag:enemy && (Health || Game) && !Dead");
        assert_eq!(fields, ["Health.current", "Game.phase"]);
        let (base, _) = super::without_comparisons("Text.0 == \"Score: <3>\"");
        assert_eq!(base, "Text");
    }
}

/// The parts of two values that differ, with a little of what's around them: `…intensity:
/// 255.2, range…` rather than the whole component.
fn differing_part(a: &str, b: &str) -> (String, String) {
    let (ac, bc): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let prefix = ac.iter().zip(&bc).take_while(|(x, y)| x == y).count();
    let suffix = ac[prefix..].iter().rev().zip(bc[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
    let context = 24;
    let cut = |chars: &[char]| {
        let start = prefix.saturating_sub(context);
        // At most 240 characters of a long value (a whole mesh or text layout).
        let end = (chars.len() - suffix + context).min(chars.len()).min(start + 240);
        format!("{}{}{}", if start > 0 { "…" } else { "" }, chars[start..end].iter().collect::<String>(), if end < chars.len() { "…" } else { "" })
    };
    (cut(&ac), cut(&bc))
}

/// What differs between two snapshots: by entity and component.
fn compare(first: &Value, second: &Value) -> Vec<Value> {
    let mut differences = Vec::new();
    let empty = serde_json::Map::new();
    let a = first["entities"].as_object().unwrap_or(&empty);
    let b = second["entities"].as_object().unwrap_or(&empty);
    let mut addresses: Vec<&String> = a.keys().chain(b.keys()).collect();
    addresses.sort();
    addresses.dedup();
    for address in addresses {
        let (ca, cb) = (a.get(address).and_then(Value::as_object), b.get(address).and_then(Value::as_object));
        let mut components: Vec<&String> = ca.into_iter().chain(cb).flat_map(|c| c.keys()).collect();
        components.sort();
        components.dedup();
        for component in components {
            let (va, vb) = (ca.and_then(|c| c.get(component)), cb.and_then(|c| c.get(component)));
            if va != vb {
                differences.push(json!({ "address": address, "component": component, "first": va, "second": vb }));
            }
        }
    }
    differences
}
