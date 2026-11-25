//! Button prompts: what to show the player for a binding ("Press A", "Press Cross", "Press
//! Space"), in the names of their controller's family.

use bevy::input::gamepad::GamepadButton;

use super::bindings::{Binding, Stick, gamepad_button_name, key_name};
use super::{GamepadDetails, GamepadKind};

/// A binding's prompt, for the player's controller (`None`: keyboard and mouse, or unknown).
pub fn prompt(binding: &Binding, gamepad: Option<&GamepadDetails>) -> String {
    let kind = gamepad.map_or(GamepadKind::Xbox, |d| d.kind);
    match binding {
        Binding::Key(key) => key_name(*key),
        Binding::Mouse(button) => format!("Mouse {button:?}"),
        Binding::MouseMotion => "Mouse".into(),
        Binding::MouseWheel => "Mouse Wheel".into(),
        Binding::Gamepad(button) => button_prompt(*button, kind, gamepad),
        Binding::Stick(Stick::Left) => if kind == GamepadKind::PlayStation { "Left Stick".into() } else { "LS".into() },
        Binding::Stick(Stick::Right) => if kind == GamepadKind::PlayStation { "Right Stick".into() } else { "RS".into() },
        Binding::Stick(Stick::DPad) => "D-Pad".into(),
        Binding::GamepadAxis(axis) => format!("{axis:?}"),
        Binding::Directions { up, down, left, right } => {
            [up, left, down, right].map(|b| prompt(b, gamepad)).join("")
        }
        Binding::Pair { negative, positive } => format!("{} / {}", prompt(negative, gamepad), prompt(positive, gamepad)),
    }
}

fn button_prompt(button: GamepadButton, kind: GamepadKind, details: Option<&GamepadDetails>) -> String {
    use GamepadButton as B;
    // Face buttons: what the controller says is printed on them.
    if let Some(label) = details.and_then(|d| d.label(button)) {
        return label.to_string();
    }
    let names: Option<[&str; 10]> = match kind {
        // South, East, West, North, shoulders, triggers, Select, Start.
        GamepadKind::PlayStation => Some(["Cross", "Circle", "Square", "Triangle", "L1", "R1", "L2", "R2", "Create", "Options"]),
        GamepadKind::Nintendo => Some(["B", "A", "Y", "X", "L", "R", "ZL", "ZR", "-", "+"]),
        GamepadKind::Xbox | GamepadKind::Steam | GamepadKind::Other => Some(["A", "B", "X", "Y", "LB", "RB", "LT", "RT", "View", "Menu"]),
    };
    let index = match button {
        B::South => 0,
        B::East => 1,
        B::West => 2,
        B::North => 3,
        B::LeftTrigger => 4,
        B::RightTrigger => 5,
        B::LeftTrigger2 => 6,
        B::RightTrigger2 => 7,
        B::Select => 8,
        B::Start => 9,
        _ => return gamepad_button_name(button),
    };
    names.map_or_else(|| gamepad_button_name(button), |n| n[index].to_string())
}
