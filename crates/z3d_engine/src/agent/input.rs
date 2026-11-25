//! `z3d input`: the game's controllers and actions, and driving them, for agents and
//! playtests.
//!
//! - `z3d.actions` → players, gamepads (with what they are and whose they are), contexts, and
//!   every action: its bindings (and whether a player changed them) and each player's state.
//! - `z3d.actions_set`:
//!   - `{ "action": "move", "value": [1, 0], "player": 0 }` holds an action at a value (until
//!     `{ "release": "move" }`);
//!   - `{ "bind": "jump", "bindings": ["K", "gamepad:South"] }`, `{ "reset": "jump" }` (or
//!     `"*"` for all);
//!   - `{ "context": "menu", "on": true }`;
//!   - `{ "gamepad": "connect" }` / `"disconnect"`: z3d's virtual gamepad, which
//!     `z3d press gamepad:South` presses;
//!   - `{ "stick": "left", "value": [0, 1] }` moves its sticks, `{ "trigger": "right",
//!     "value": 1 }` its triggers.

use bevy::ecs::system::SystemParam;
use bevy::input::gamepad::{
    Gamepad, GamepadAxis, GamepadButton, GamepadConnection, GamepadConnectionEvent, RawGamepadAxisChangedEvent, RawGamepadButtonChangedEvent, RawGamepadEvent,
};
use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::input::{Actions, Binding, GamepadDetails, GamepadKind};

/// z3d's virtual gamepad, while connected.
#[derive(Resource, Default)]
pub struct VirtualPad(Option<Entity>);

/// Marks z3d's virtual gamepad.
#[derive(Component)]
pub struct VirtualGamepad;

/// Presses the virtual gamepad's buttons (connecting it first is `z3d.input`'s job).
#[derive(SystemParam)]
pub struct VirtualPadWriter<'w> {
    pad: Res<'w, VirtualPad>,
    events: MessageWriter<'w, RawGamepadEvent>,
}

impl VirtualPadWriter<'_> {
    pub fn button(&mut self, _commands: &mut Commands, button: GamepadButton, value: f32) {
        if let Some(pad) = self.pad.0 {
            self.events.write(RawGamepadButtonChangedEvent::new(pad, button, value).into());
        }
    }
}

/// Connects z3d's virtual gamepad (an Xbox-style controller), if it isn't already.
pub fn connect_virtual_pad(world: &mut World) -> Entity {
    if let Some(pad) = world.get_resource::<VirtualPad>().and_then(|p| p.0) {
        return pad;
    }
    let details = GamepadDetails { kind: GamepadKind::Xbox, labels: ["A", "B", "X", "Y"].map(String::from), wired: true, ..default() };
    let pad = world.spawn((details, VirtualGamepad, Name::new("z3d virtual gamepad"))).id();
    let event = GamepadConnectionEvent::new(pad, GamepadConnection::Connected { name: "z3d virtual gamepad".into(), vendor_id: None, product_id: None });
    world.write_message(RawGamepadEvent::from(event.clone()));
    world.write_message(event);
    world.insert_resource(VirtualPad(Some(pad)));
    pad
}

fn disconnect_virtual_pad(world: &mut World) {
    let Some(pad) = world.get_resource::<VirtualPad>().and_then(|p| p.0) else { return };
    let event = GamepadConnectionEvent::new(pad, GamepadConnection::Disconnected);
    world.write_message(RawGamepadEvent::from(event.clone()));
    world.write_message(event);
    world.entity_mut(pad).remove::<GamepadDetails>();
    world.insert_resource(VirtualPad(None));
}

fn vec2(value: &Value) -> Option<Vec2> {
    match value {
        Value::Array(xy) => Some(Vec2::new(xy.first()?.as_f64()? as f32, xy.get(1).and_then(Value::as_f64).unwrap_or(0.0) as f32)),
        Value::Number(n) => Some(Vec2::new(n.as_f64()? as f32, 0.0)),
        Value::Bool(b) => Some(if *b { Vec2::X } else { Vec2::ZERO }),
        Value::String(text) => {
            let mut parts = text.split(',').map(|p| p.trim().parse::<f32>());
            let x = parts.next()?.ok()?;
            let y = parts.next().map(|p| p.ok()).unwrap_or(Some(0.0))?;
            Some(Vec2::new(x, y))
        }
        _ => None,
    }
}

/// `z3d.actions`.
pub fn actions(In(_): In<Option<Value>>, world: &mut World) -> BrpResult {
    Ok(describe(world))
}

fn describe(world: &mut World) -> Value {
    let mut pads = world.query::<(Entity, &Gamepad, Option<&GamepadDetails>, Option<&Name>, Has<VirtualGamepad>)>();
    let pads: Vec<(Entity, Option<GamepadDetails>, String, bool)> =
        pads.iter(world).map(|(e, _, d, n, v)| (e, d.cloned(), n.map(|n| n.to_string()).unwrap_or_else(|| "Gamepad".into()), v)).collect();
    let Some(actions) = world.get_resource::<Actions>() else {
        return json!({ "players": 1, "actions": [], "gamepads": [], "contexts_off": [] });
    };
    let gamepads: Vec<Value> = pads
        .iter()
        .map(|(entity, details, name, virtual_pad)| {
            json!({
                "id": entity.to_bits(),
                "name": name,
                "kind": details.as_ref().map(|d| format!("{:?}", d.kind)),
                "labels": details.as_ref().map(|d| d.labels.clone()),
                "battery": details.as_ref().and_then(|d| d.battery),
                "charging": details.as_ref().is_some_and(|d| d.charging),
                "wired": details.as_ref().is_some_and(|d| d.wired),
                "gyro": details.as_ref().is_some_and(|d| d.has_gyro),
                "player": actions.gamepad_player(*entity),
                "virtual": virtual_pad,
            })
        })
        .collect();
    let list: Vec<Value> = actions
        .definitions()
        .iter()
        .map(|def| {
            let players: Vec<Value> = (0..actions.players())
                .map(|player| {
                    let state = actions.player(player).state(&def.name);
                    let details = match actions.device(player) {
                        crate::input::Device::Gamepad(entity) => pads.iter().find(|(e, ..)| *e == entity).and_then(|(_, d, ..)| d.as_ref()),
                        crate::input::Device::KeyboardMouse | crate::input::Device::Touch => None,
                    };
                    json!({
                        "player": player,
                        "value": [state.value.x, state.value.y],
                        "pressed": state.pressed,
                        "triggered": state.triggered,
                        "held": state.held,
                        "prompt": actions.prompt_for(&def.name, player, details),
                    })
                })
                .collect();
            json!({
                "name": def.name,
                "kind": def.kind.key(),
                "bindings": actions.bindings(&def.name).iter().map(|b| b.to_string()).collect::<Vec<_>>(),
                "rebound": actions.is_rebound(&def.name),
                "context": def.context,
                "hold": def.hold,
                "tap": def.tap,
                "double_tap": def.double_tap,
                "chord": def.chord,
                "players": players,
            })
        })
        .collect();
    json!({
        "players": actions.players(),
        "listening": actions.listening().map(|(a, s)| json!({ "action": a, "slot": s })),
        "contexts_off": actions.contexts_off().collect::<Vec<_>>(),
        "gamepads": gamepads,
        "actions": list,
    })
}

/// `z3d.actions_set`. Returns what `z3d.actions` does afterwards.
pub fn actions_set(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let player = params["player"].as_u64().unwrap_or(0) as usize;
    if let Some(command) = params["gamepad"].as_str() {
        match command {
            "connect" => {
                connect_virtual_pad(world);
            }
            "disconnect" => disconnect_virtual_pad(world),
            other => return Err(err(format!("`{other}`: the virtual gamepad can connect or disconnect"))),
        }
    } else if let Some(stick) = params["stick"].as_str() {
        let value = vec2(&params["value"]).ok_or_else(|| err("give the stick a `value` such as [0, 1] (up)"))?;
        let (x, y) = match stick {
            "left" => (GamepadAxis::LeftStickX, GamepadAxis::LeftStickY),
            "right" => (GamepadAxis::RightStickX, GamepadAxis::RightStickY),
            other => return Err(err(format!("`{other}` isn't a stick: left or right"))),
        };
        let pad = connect_virtual_pad(world);
        let value = value.clamp(Vec2::splat(-1.0), Vec2::ONE);
        world.write_message(RawGamepadEvent::from(RawGamepadAxisChangedEvent::new(pad, x, value.x)));
        world.write_message(RawGamepadEvent::from(RawGamepadAxisChangedEvent::new(pad, y, value.y)));
    } else if let Some(trigger) = params["trigger"].as_str() {
        let value = vec2(&params["value"]).map_or(1.0, |v| v.x).clamp(0.0, 1.0);
        let (axis, button) = match trigger {
            "left" => (GamepadAxis::LeftZ, GamepadButton::LeftTrigger2),
            "right" => (GamepadAxis::RightZ, GamepadButton::RightTrigger2),
            other => return Err(err(format!("`{other}` isn't a trigger: left or right"))),
        };
        let pad = connect_virtual_pad(world);
        world.write_message(RawGamepadEvent::from(RawGamepadAxisChangedEvent::new(pad, axis, value)));
        world.write_message(RawGamepadEvent::from(RawGamepadButtonChangedEvent::new(pad, button, value)));
    } else if let Some(context) = params["context"].as_str() {
        let on = params["on"].as_bool().ok_or_else(|| err("give the context `on`: true or false"))?;
        actions_mut(world)?.set_context(context, on);
    } else if let Some(action) = params["bind"].as_str() {
        let list = params["bindings"].as_array().ok_or_else(|| err("give `bindings`: a list, such as [\"K\", \"gamepad:South\"]"))?;
        let bindings: Vec<Binding> = list
            .iter()
            .map(|b| b.as_str().ok_or("bindings are text").map_err(String::from).and_then(Binding::parse))
            .collect::<Result<_, _>>()
            .map_err(err)?;
        actions_mut(world)?.set_bindings(action, bindings).map_err(err)?;
    } else if let Some(action) = params["reset"].as_str() {
        let mut actions = actions_mut(world)?;
        if action == "*" {
            actions.reset_all();
        } else {
            actions.reset(action);
        }
    } else if let Some(action) = params["release"].as_str() {
        actions_mut(world)?.release(player, action);
    } else if let Some(action) = params["action"].as_str() {
        let value = vec2(&params["value"]).unwrap_or(Vec2::X);
        let mut actions = actions_mut(world)?;
        if !actions.definitions().iter().any(|d| d.name == action) {
            return Err(err(format!("there's no action `{action}` in z3d.toml's [input.actions]")));
        }
        if player >= actions.players() {
            return Err(err(format!("there's no player {} (the game has {})", player + 1, actions.players())));
        }
        actions.set(player, action, value);
    } else {
        return Err(err("give an `action` and `value`, `release`, `bind`, `reset`, `context`, `gamepad`, `stick` or `trigger`"));
    }
    Ok(describe(world))
}

fn err(message: impl ToString) -> BrpError {
    BrpError::internal(message)
}

fn actions_mut(world: &mut World) -> Result<Mut<'_, Actions>, BrpError> {
    world.get_resource_mut::<Actions>().ok_or_else(|| BrpError::internal("the game has no actions"))
}
