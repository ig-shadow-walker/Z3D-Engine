//! Controlling the game's clock and pressing its keys: `z3d pause`, `z3d step`, `z3d resume`,
//! `z3d press`.
//!
//! Once paused, the game's time only moves when stepped, and each step is exactly 1/60 of a
//! second, however fast frames are drawn. The same inputs and steps then give the same
//! result every time, which playtests rely on. Drawing goes on while paused, so pictures
//! still work.
//!
//! Inputs go in as real keyboard and mouse events, so the game's own input code sees them as
//! it sees a person's. A press is released after a number of steps (while paused) or frames.

use std::time::Duration;

use bevy::diagnostic::FrameCount;
use bevy::input::ButtonState;
use bevy::input::InputSystems;
use bevy::input::gamepad::GamepadButton;
use bevy::input::keyboard::{Key, KeyboardInput, NativeKey};
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use bevy::reflect::enums::{DynamicEnum, DynamicVariant};
use bevy::reflect::{FromReflect, TypeInfo, Typed};
use bevy::remote::{BrpError, BrpResult};
use bevy::time::{TimeSystems, TimeUpdateStrategy};
use bevy::window::PrimaryWindow;
use serde_json::{Value, json};

/// The length of one step of game time.
pub const STEP: Duration = Duration::from_nanos(1_000_000_000 / 60);

#[derive(Resource, Default)]
pub struct Clock {
    /// z3d controls the time: it moves only when stepped.
    controlled: bool,
    steps_left: u32,
    /// Steps taken since z3d took control.
    stepped: u64,
}

/// A key, mouse button, gamepad button (on z3d's virtual gamepad) or action.
#[derive(Clone, Debug, PartialEq)]
enum Input {
    Key(KeyCode),
    Mouse(MouseButton),
    Gamepad(GamepadButton),
    /// An action of player `.1`, pressed with value `.2`.
    Action(String, usize, Vec2),
}

#[derive(Resource, Default)]
pub struct Inputs {
    /// To send this frame.
    send: Vec<(Input, ButtonState)>,
    /// To release later: at this many steps (when the clock is controlled) or frames.
    releases: Vec<(Input, bool, u64)>,
}

pub struct ClockPlugin;

/// Set (by z3d) to start the game with z3d controlling its clock, paused: nothing moves
/// until it's stepped. Playtests start games this way, so every run starts the same.
pub const PAUSED_VAR: &str = "Z3D_PAUSED";

impl Plugin for ClockPlugin {
    fn build(&self, app: &mut App) {
        let paused = std::env::var_os(PAUSED_VAR).is_some();
        if paused {
            app.insert_resource(crate::render::HoldQuality);
        }
        app.insert_resource(Clock { controlled: paused, ..default() })
            .init_resource::<Inputs>()
            .init_resource::<super::input::VirtualPad>()
            .add_systems(First, drive_clock.before(TimeSystems))
            .add_systems(PreUpdate, send_inputs.before(InputSystems));
        if super::headless() {
            app.add_systems(Last, pace_headless);
        }
    }
}

/// Without a window, frames run back to back while steps of the clock are waiting (a
/// playtest's `wait = 600` takes as long as 600 frames take, not 10 seconds), and 60 a second
/// otherwise, so an idle background game doesn't keep a CPU core busy.
fn pace_headless(clock: Res<Clock>, mut frame_started: Local<Option<std::time::Instant>>) {
    let stepping = clock.controlled && clock.steps_left > 0;
    if !stepping && let Some(started) = *frame_started {
        let target = Duration::from_secs_f64(1.0 / 60.0);
        if let Some(rest) = target.checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    *frame_started = Some(std::time::Instant::now());
}

/// Lets one step of time pass per frame while steps are left, and none otherwise.
fn drive_clock(mut clock: ResMut<Clock>, mut time: ResMut<Time<Virtual>>, mut strategy: ResMut<TimeUpdateStrategy>) {
    if !clock.controlled {
        return;
    }
    *strategy = TimeUpdateStrategy::ManualDuration(STEP);
    if clock.steps_left > 0 {
        time.unpause();
        clock.steps_left -= 1;
        clock.stepped += 1;
    } else {
        time.pause();
    }
}

#[allow(clippy::too_many_arguments)]
fn send_inputs(
    mut commands: Commands,
    mut inputs: ResMut<Inputs>,
    clock: Res<Clock>,
    frames: Res<FrameCount>,
    windows: Query<Entity, With<PrimaryWindow>>,
    mut keys: MessageWriter<KeyboardInput>,
    mut buttons: MessageWriter<MouseButtonInput>,
    mut pad: super::input::VirtualPadWriter,
    mut actions: Option<ResMut<crate::input::Actions>>,
) {
    let window = windows.iter().next().unwrap_or(Entity::PLACEHOLDER);
    // Releases that are due: counted in steps while z3d controls the clock, else in frames.
    let (stepped, frame) = (clock.stepped, u64::from(frames.0));
    let mut due = Vec::new();
    inputs.releases.retain(|(input, in_steps, at)| {
        let now = if *in_steps { stepped } else { frame };
        if now >= *at {
            due.push((input.clone(), ButtonState::Released));
            false
        } else {
            true
        }
    });
    let mut send = std::mem::take(&mut inputs.send);
    send.extend(due);
    for (input, state) in send {
        match input {
            Input::Key(key_code) => {
                let text = character(key_code);
                keys.write(KeyboardInput {
                    key_code,
                    logical_key: match &text {
                        Some(c) => Key::Character(c.as_str().into()),
                        None => Key::Unidentified(NativeKey::Unidentified),
                    },
                    state,
                    text: if state == ButtonState::Pressed { text.map(|c| c.as_str().into()) } else { None },
                    repeat: false,
                    window,
                });
            }
            Input::Mouse(button) => {
                buttons.write(MouseButtonInput { button, state, window });
            }
            Input::Gamepad(button) => {
                pad.button(&mut commands, button, if state == ButtonState::Pressed { 1.0 } else { 0.0 });
            }
            Input::Action(name, player, value) => {
                if let Some(actions) = actions.as_deref_mut() {
                    if state == ButtonState::Pressed {
                        actions.set(player, &name, value);
                    } else {
                        actions.release(player, &name);
                    }
                }
            }
        }
    }
}

/// The character a key types, for keys that type one.
fn character(key: KeyCode) -> Option<String> {
    let name = format!("{key:?}");
    if let Some(letter) = name.strip_prefix("Key").filter(|l| l.len() == 1) {
        return Some(letter.to_lowercase());
    }
    if let Some(digit) = name.strip_prefix("Digit").filter(|d| d.len() == 1) {
        return Some(digit.to_string());
    }
    (key == KeyCode::Space).then(|| " ".to_string())
}

/// A key or button by name: `Space`, `A`, `KeyA`, `7`, `Up`, `ArrowUp`, `Enter`, `Esc`,
/// `Shift`, `mouse:left`, `gamepad:South` (on z3d's virtual gamepad), ...
fn parse_input(name: &str) -> Result<Input, String> {
    let lower = name.to_lowercase();
    if lower.starts_with("gamepad:") || lower.starts_with("pad:") {
        return match crate::input::Binding::parse(name)? {
            crate::input::Binding::Gamepad(button) => Ok(Input::Gamepad(button)),
            _ => Err(format!("`{name}` is a stick; move it with `z3d input stick`")),
        };
    }
    if let Some(button) = lower.strip_prefix("mouse:").or_else(|| lower.strip_prefix("mouse")) {
        return match button {
            "left" => Ok(Input::Mouse(MouseButton::Left)),
            "right" => Ok(Input::Mouse(MouseButton::Right)),
            "middle" => Ok(Input::Mouse(MouseButton::Middle)),
            "back" => Ok(Input::Mouse(MouseButton::Back)),
            "forward" => Ok(Input::Mouse(MouseButton::Forward)),
            _ => Err(format!("`{name}` isn't a mouse button; use mouse:left, mouse:right or mouse:middle")),
        };
    }
    let alias = match lower.as_str() {
        "esc" => "Escape",
        "return" => "Enter",
        "spacebar" => "Space",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "shift" => "ShiftLeft",
        "ctrl" | "control" => "ControlLeft",
        "alt" | "option" => "AltLeft",
        "cmd" | "command" | "super" | "meta" | "win" => "SuperLeft",
        _ => "",
    };
    let mut candidates = vec![alias.to_string(), name.to_string()];
    if name.len() == 1 {
        let c = name.chars().next().unwrap_or(' ');
        if c.is_ascii_alphabetic() {
            candidates.push(format!("Key{}", c.to_ascii_uppercase()));
        } else if c.is_ascii_digit() {
            candidates.push(format!("Digit{c}"));
        }
    }
    let TypeInfo::Enum(info) = KeyCode::type_info() else { unreachable!("KeyCode is an enum") };
    for candidate in candidates.iter().filter(|c| !c.is_empty()) {
        if let Some(variant) = info.variant_names().iter().find(|v| v.eq_ignore_ascii_case(candidate)) {
            let mut dynamic = DynamicEnum::new(*variant, DynamicVariant::Unit);
            dynamic.set_represented_type(Some(KeyCode::type_info()));
            if let Some(key) = KeyCode::from_reflect(&dynamic) {
                return Ok(Input::Key(key));
            }
        }
    }
    Err(format!("`{name}` isn't a key z3d knows. Keys are named like Space, A, 7, Up, Enter, Escape, Shift, F1, or as Bevy names them (KeyA, ArrowUp, ...)"))
}

fn status(world: &World) -> Value {
    let clock = world.resource::<Clock>();
    json!({
        "controlled": clock.controlled,
        "paused": clock.controlled && clock.steps_left == 0,
        "steps_left": clock.steps_left,
        "stepped": clock.stepped,
        "frame": world.get_resource::<FrameCount>().map_or(0, |f| f.0),
        "game_time": world.resource::<Time<Virtual>>().elapsed_secs_f64(),
    })
}

/// z3d takes the clock. Time left over towards the next fixed step (physics) is dropped, so
/// each step of z3d's is exactly one fixed step from here on, whatever ran before.
fn take_control(world: &mut World) {
    if world.resource::<Clock>().controlled {
        return;
    }
    world.resource_mut::<Clock>().controlled = true;
    // The quality stays as it is, so the same steps give the same pictures.
    world.insert_resource(crate::render::HoldQuality);
    if let Some(mut fixed) = world.get_resource_mut::<Time<Fixed>>() {
        let overstep = fixed.overstep();
        fixed.discard_overstep(overstep);
    }
}

/// `z3d.clock`: `{ "action": "pause" | "resume" | "step", "steps": n }` → the clock's state.
pub fn clock(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    match params["action"].as_str().unwrap_or("") {
        "pause" => {
            take_control(world);
            world.resource_mut::<Clock>().steps_left = 0;
        }
        "step" => {
            let steps = params["steps"].as_u64().unwrap_or(1).min(u64::from(u32::MAX)) as u32;
            take_control(world);
            world.resource_mut::<Clock>().steps_left += steps;
        }
        "resume" => {
            world.remove_resource::<crate::render::HoldQuality>();
            let mut clock = world.resource_mut::<Clock>();
            clock.controlled = false;
            clock.steps_left = 0;
            *world.resource_mut::<TimeUpdateStrategy>() = TimeUpdateStrategy::Automatic;
            world.resource_mut::<Time<Virtual>>().unpause();
        }
        "" => {}
        other => return Err(BrpError::internal(format!("`{other}` isn't a clock action; use pause, step or resume"))),
    }
    Ok(status(world))
}

/// `z3d.input`: `{ "input": "Space", "action": "press" | "release", "hold": n }` → presses
/// (and, after `hold` steps or frames, releases) a key or mouse button. `{ "action":
/// "release_all" }` releases everything still held.
pub fn input(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    // `{ "action": "release_all" }`: lets go of everything still held (a playtest's end).
    if params["action"] == "release_all" {
        let mut inputs = world.resource_mut::<Inputs>();
        let held: Vec<Input> = inputs.releases.drain(..).map(|(input, ..)| input).collect();
        for input in &held {
            inputs.send.push((input.clone(), ButtonState::Released));
        }
        return Ok(json!({ "released": held.len() }));
    }
    let name = params["input"].as_str().ok_or_else(|| BrpError::internal("give an `input`, such as Space"))?;
    let player = params["player"].as_u64().unwrap_or(0) as usize;
    // An action by name (the game's own, from z3d.toml), else a key or button.
    let is_action = world.get_resource::<crate::input::Actions>().is_some_and(|a| a.definitions().iter().any(|d| d.name == name));
    let input = if is_action {
        let value = match &params["value"] {
            Value::Array(xy) => Vec2::new(xy.first().and_then(Value::as_f64).unwrap_or(0.0) as f32, xy.get(1).and_then(Value::as_f64).unwrap_or(0.0) as f32),
            Value::Number(n) => Vec2::new(n.as_f64().unwrap_or(1.0) as f32, 0.0),
            _ => Vec2::X,
        };
        Input::Action(name.to_string(), player, value)
    } else {
        parse_input(name).map_err(BrpError::internal)?
    };
    if matches!(input, Input::Gamepad(_)) {
        // The virtual gamepad connects now; its press goes in with the next frame.
        super::input::connect_virtual_pad(world);
    }
    let controlled = world.resource::<Clock>().controlled;
    let now = if controlled { world.resource::<Clock>().stepped } else { u64::from(world.get_resource::<FrameCount>().map_or(0, |f| f.0)) };
    let mut inputs = world.resource_mut::<Inputs>();
    match params["action"].as_str().unwrap_or("press") {
        "press" => {
            inputs.send.push((input.clone(), ButtonState::Pressed));
            // Held for `hold` steps (or frames); a plain press lasts one.
            if params["hold"] != json!(false) {
                let hold = params["hold"].as_u64().unwrap_or(1).max(1);
                inputs.releases.push((input.clone(), controlled, now + hold));
            }
        }
        "release" => {
            let same = |i: &Input| match (i, &input) {
                (Input::Action(a, p, _), Input::Action(b, q, _)) => a == b && p == q,
                (a, b) => a == b,
            };
            inputs.releases.retain(|(i, ..)| !same(i));
            inputs.send.push((input.clone(), ButtonState::Released));
        }
        other => return Err(BrpError::internal(format!("`{other}` isn't an input action; use press or release"))),
    }
    let (name, kind) = match &input {
        Input::Key(key) => (format!("{key:?}"), "key"),
        Input::Mouse(button) => (format!("mouse:{}", format!("{button:?}").to_lowercase()), "mouse"),
        Input::Gamepad(button) => (format!("gamepad:{}", crate::input::bindings::gamepad_button_name(*button)), "gamepad"),
        Input::Action(action, ..) => (action.clone(), "action"),
    };
    Ok(json!({ "input": name, "kind": kind }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keys_the_ways_people_write_them() {
        assert_eq!(parse_input("Space"), Ok(Input::Key(KeyCode::Space)));
        assert_eq!(parse_input("a"), Ok(Input::Key(KeyCode::KeyA)));
        assert_eq!(parse_input("KeyW"), Ok(Input::Key(KeyCode::KeyW)));
        assert_eq!(parse_input("7"), Ok(Input::Key(KeyCode::Digit7)));
        assert_eq!(parse_input("up"), Ok(Input::Key(KeyCode::ArrowUp)));
        assert_eq!(parse_input("Esc"), Ok(Input::Key(KeyCode::Escape)));
        assert_eq!(parse_input("F1"), Ok(Input::Key(KeyCode::F1)));
        assert_eq!(parse_input("mouse:left"), Ok(Input::Mouse(MouseButton::Left)));
        assert!(parse_input("Spce").is_err());
    }
}

/// `z3d.click`: `{ "entity": "<address>" }` → presses a UI button as a click would, without a
/// pointer (games run by agents have no window): a `Button` (Bevy's UI widget) gets its
/// `Activate`, and a node with an `Interaction` reads `Interaction::Pressed` for a frame. An
/// entity inside a button (its text) clicks that button.
#[allow(deprecated)] // Interaction: games may still use it.
pub fn click(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    use bevy::ui::Interaction;
    use bevy::ui_widgets::{Activate, Button};
    let params = params.unwrap_or(Value::Null);
    let address = params["entity"].as_str().ok_or_else(|| BrpError::internal("which button: `entity`"))?;
    let start = super::find_entity(world, address).map_err(BrpError::internal)?;
    let mut entity = Some(start);
    while let Some(e) = entity {
        let disabled = world.get::<bevy::ui::InteractionDisabled>(e).is_some();
        if world.get::<Button>(e).is_some() {
            if disabled {
                return Err(BrpError::internal(format!("{address} is disabled (InteractionDisabled)")));
            }
            world.trigger(Activate { entity: e });
            world.flush();
            return Ok(json!({ "clicked": crate::scene::text::address_of(world, e), "how": "Activate" }));
        }
        if world.get::<Interaction>(e).is_some() {
            *world.get_mut::<Interaction>(e).unwrap() = Interaction::Pressed;
            return Ok(json!({ "clicked": crate::scene::text::address_of(world, e), "how": "Interaction::Pressed" }));
        }
        entity = world.get::<ChildOf>(e).map(ChildOf::parent);
    }
    Err(BrpError::internal(format!("{address} isn't a button, or inside one: it has no Button or Interaction")))
}
