//! Bindings: what drives an action, written as text in z3d.toml and saved rebindings.
//!
//! - Keys: `Space`, `A`, `7`, `Up`, `Enter`, `Escape`, `Shift`, `F1`, or Bevy's names (`KeyA`,
//!   `ArrowUp`, ...).
//! - Mouse: `mouse:Left`, `mouse:Right`, `mouse:Middle`, `mouse:Back`, `mouse:Forward`,
//!   `mouse:Motion` (2D), `mouse:Wheel` (up and right positive).
//! - Gamepad, named by position as everywhere in z3d: `gamepad:South` (Xbox A, PlayStation
//!   Cross), `East`, `West`, `North`; Xbox names work too (`gamepad:A`, `B`, `X`, `Y`, `LB`,
//!   `RB`, `LT`, `RT`) and PlayStation's (`Cross`, `Circle`, `Square`, `Triangle`, `L1`, `R1`,
//!   `L2`, `R2`, `L3`, `R3`); `LeftShoulder`, `RightShoulder`, `LeftTrigger`, `RightTrigger`
//!   (analog), `LeftStickButton`, `RightStickButton`, `Start`, `Select`, `Guide`, `DPadUp`, ...,
//!   `Share`, `Paddle1` to `Paddle4`, `Touchpad`; sticks `gamepad:LeftStick` and `RightStick`
//!   (2D), `LeftStickX`, `LeftStickY`, `RightStickX`, `RightStickY` (1D); `DPad` (2D).
//! - Four keys as one 2D input: `WASD`, `Arrows`, or `{ up = "W", down = "S", left = "A",
//!   right = "D" }`; two as one 1D input: `{ negative = "Q", positive = "E" }`.

use std::fmt;

use bevy::input::gamepad::{GamepadAxis, GamepadButton};
use bevy::prelude::*;
use bevy::reflect::enums::{DynamicEnum, DynamicVariant};
use bevy::reflect::{FromReflect, TypeInfo, Typed};

use super::buttons;

/// One way to drive an action.
#[derive(Debug, Clone, PartialEq)]
pub enum Binding {
    Key(KeyCode),
    Mouse(MouseButton),
    /// The mouse's movement this frame, in pixels (up and right positive).
    MouseMotion,
    /// The wheel this frame (up and right positive).
    MouseWheel,
    Gamepad(GamepadButton),
    /// A stick (or the D-pad) as a 2D input.
    Stick(Stick),
    /// One direction of a stick, -1 to 1.
    GamepadAxis(GamepadAxis),
    /// Four keys (or buttons) as a 2D input.
    Directions { up: Box<Binding>, down: Box<Binding>, left: Box<Binding>, right: Box<Binding> },
    /// Two keys (or buttons) as a 1D input from -1 to 1.
    Pair { negative: Box<Binding>, positive: Box<Binding> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stick {
    Left,
    Right,
    DPad,
}

impl Binding {
    /// Whether it gives a 2D value (a stick, the mouse's motion, four keys).
    pub fn is_2d(&self) -> bool {
        matches!(self, Binding::MouseMotion | Binding::MouseWheel | Binding::Stick(_) | Binding::Directions { .. })
    }

    /// Whether its values have no upper limit (the mouse's motion and wheel).
    pub fn is_unbounded(&self) -> bool {
        matches!(self, Binding::MouseMotion | Binding::MouseWheel)
    }

    /// Whether it's a gamepad's.
    pub fn is_gamepad(&self) -> bool {
        match self {
            Binding::Gamepad(_) | Binding::Stick(_) | Binding::GamepadAxis(_) => true,
            Binding::Directions { up, .. } => up.is_gamepad(),
            Binding::Pair { positive, .. } => positive.is_gamepad(),
            _ => false,
        }
    }

    /// Reads a binding as written in z3d.toml: text, or a table of directions.
    pub fn from_toml(value: &toml::Value) -> Result<Binding, String> {
        match value {
            toml::Value::String(text) => Binding::parse(text),
            toml::Value::Table(table) => {
                let part = |key: &str| -> Result<Box<Binding>, String> {
                    let value = table.get(key).ok_or_else(|| format!("missing `{key}`"))?;
                    Ok(Box::new(Binding::from_toml(value)?))
                };
                if table.contains_key("up") || table.contains_key("left") {
                    Ok(Binding::Directions { up: part("up")?, down: part("down")?, left: part("left")?, right: part("right")? })
                } else if table.contains_key("positive") {
                    Ok(Binding::Pair { negative: part("negative")?, positive: part("positive")? })
                } else {
                    Err("a table binding has up/down/left/right (2D) or negative/positive (1D)".into())
                }
            }
            other => Err(format!("a binding is text, such as \"Space\" or \"gamepad:South\", not {other}")),
        }
    }

    /// As written in z3d.toml (the inverse of from_toml).
    pub fn to_toml(&self) -> toml::Value {
        match self {
            Binding::Directions { up, down, left, right } => {
                let mut table = toml::Table::new();
                for (key, part) in [("up", up), ("down", down), ("left", left), ("right", right)] {
                    table.insert(key.into(), part.to_toml());
                }
                toml::Value::Table(table)
            }
            Binding::Pair { negative, positive } => {
                let mut table = toml::Table::new();
                table.insert("negative".into(), negative.to_toml());
                table.insert("positive".into(), positive.to_toml());
                toml::Value::Table(table)
            }
            other => toml::Value::String(other.to_string()),
        }
    }

    /// Reads a binding written as text.
    pub fn parse(text: &str) -> Result<Binding, String> {
        let lower = text.trim().to_lowercase();
        match lower.as_str() {
            "wasd" => return Ok(directions("W", "S", "A", "D")),
            "arrows" => return Ok(directions("Up", "Down", "Left", "Right")),
            _ => {}
        }
        if let Some(name) = lower.strip_prefix("mouse:") {
            return mouse(name).ok_or_else(|| {
                format!("`{text}` isn't a mouse input: mouse:Left, mouse:Right, mouse:Middle, mouse:Back, mouse:Forward, mouse:Motion or mouse:Wheel")
            });
        }
        if let Some(name) = lower.strip_prefix("gamepad:").or_else(|| lower.strip_prefix("pad:")) {
            return gamepad(name).ok_or_else(|| {
                format!(
                    "`{text}` isn't a gamepad input. Buttons are named by position: gamepad:South (Xbox A, PlayStation Cross), East, West, North, \
                     LeftShoulder, RightShoulder, LeftTrigger, RightTrigger, Start, Select, DPadUp, ...; sticks gamepad:LeftStick, RightStick"
                )
            });
        }
        key(text).map(Binding::Key)
    }
}

fn directions(up: &str, down: &str, left: &str, right: &str) -> Binding {
    let key = |name: &str| Box::new(Binding::Key(key(name).expect("z3d's own key names")));
    Binding::Directions { up: key(up), down: key(down), left: key(left), right: key(right) }
}

fn mouse(name: &str) -> Option<Binding> {
    Some(match name {
        "left" => Binding::Mouse(MouseButton::Left),
        "right" => Binding::Mouse(MouseButton::Right),
        "middle" => Binding::Mouse(MouseButton::Middle),
        "back" => Binding::Mouse(MouseButton::Back),
        "forward" => Binding::Mouse(MouseButton::Forward),
        "motion" | "move" => Binding::MouseMotion,
        "wheel" | "scroll" => Binding::MouseWheel,
        _ => return None,
    })
}

fn gamepad(name: &str) -> Option<Binding> {
    use GamepadButton as B;
    let button = match name.replace(['_', '-', ' '], "").as_str() {
        "south" | "a" | "cross" => B::South,
        "east" | "b" | "circle" => B::East,
        "west" | "x" | "square" => B::West,
        "north" | "y" | "triangle" => B::North,
        "leftshoulder" | "lb" | "l1" | "leftbumper" => B::LeftTrigger,
        "rightshoulder" | "rb" | "r1" | "rightbumper" => B::RightTrigger,
        "lefttrigger" | "lt" | "l2" => B::LeftTrigger2,
        "righttrigger" | "rt" | "r2" => B::RightTrigger2,
        "leftstickbutton" | "leftthumb" | "l3" => B::LeftThumb,
        "rightstickbutton" | "rightthumb" | "r3" => B::RightThumb,
        "start" | "menu" | "options" | "plus" => B::Start,
        "select" | "back" | "view" | "minus" => B::Select,
        "guide" | "mode" | "home" => B::Mode,
        "dpadup" | "up" => B::DPadUp,
        "dpaddown" | "down" => B::DPadDown,
        "dpadleft" | "left" => B::DPadLeft,
        "dpadright" | "right" => B::DPadRight,
        "share" | "create" | "capture" | "misc" => buttons::SHARE,
        "paddle1" | "rightpaddle1" => buttons::RIGHT_PADDLE_1,
        "paddle2" | "leftpaddle1" => buttons::LEFT_PADDLE_1,
        "paddle3" | "rightpaddle2" => buttons::RIGHT_PADDLE_2,
        "paddle4" | "leftpaddle2" => buttons::LEFT_PADDLE_2,
        "touchpad" => buttons::TOUCHPAD,
        "leftstick" => return Some(Binding::Stick(Stick::Left)),
        "rightstick" => return Some(Binding::Stick(Stick::Right)),
        "dpad" => return Some(Binding::Stick(Stick::DPad)),
        "leftstickx" => return Some(Binding::GamepadAxis(GamepadAxis::LeftStickX)),
        "leftsticky" => return Some(Binding::GamepadAxis(GamepadAxis::LeftStickY)),
        "rightstickx" => return Some(Binding::GamepadAxis(GamepadAxis::RightStickX)),
        "rightsticky" => return Some(Binding::GamepadAxis(GamepadAxis::RightStickY)),
        _ => return None,
    };
    Some(Binding::Gamepad(button))
}

/// z3d's name for a gamepad button (by position).
pub fn gamepad_button_name(button: GamepadButton) -> String {
    use GamepadButton as B;
    match button {
        B::LeftTrigger => "LeftShoulder".into(),
        B::RightTrigger => "RightShoulder".into(),
        B::LeftTrigger2 => "LeftTrigger".into(),
        B::RightTrigger2 => "RightTrigger".into(),
        B::LeftThumb => "LeftStickButton".into(),
        B::RightThumb => "RightStickButton".into(),
        B::Mode => "Guide".into(),
        b if b == buttons::SHARE => "Share".into(),
        b if b == buttons::RIGHT_PADDLE_1 => "Paddle1".into(),
        b if b == buttons::LEFT_PADDLE_1 => "Paddle2".into(),
        b if b == buttons::RIGHT_PADDLE_2 => "Paddle3".into(),
        b if b == buttons::LEFT_PADDLE_2 => "Paddle4".into(),
        b if b == buttons::TOUCHPAD => "Touchpad".into(),
        other => format!("{other:?}"),
    }
}

/// A key by name: `Space`, `A`, `KeyA`, `7`, `Up`, `ArrowUp`, `Enter`, `Esc`, `Shift`, ...
pub fn key(name: &str) -> Result<KeyCode, String> {
    let lower = name.to_lowercase();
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
    if name.chars().count() == 1 {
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
                return Ok(key);
            }
        }
    }
    Err(format!("`{name}` isn't a key z3d knows. Keys are named like Space, A, 7, Up, Enter, Escape, Shift, F1, or as Bevy names them (KeyA, ArrowUp, ...)"))
}

/// z3d's short name for a key: `A`, `7`, `Space`, `Up`.
pub fn key_name(key: KeyCode) -> String {
    let name = format!("{key:?}");
    if let Some(letter) = name.strip_prefix("Key").filter(|l| l.len() == 1) {
        return letter.to_string();
    }
    if let Some(digit) = name.strip_prefix("Digit").filter(|d| d.len() == 1) {
        return digit.to_string();
    }
    name.strip_prefix("Arrow").map(str::to_string).unwrap_or(name)
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Binding::Key(key) => f.write_str(&key_name(*key)),
            Binding::Mouse(button) => write!(f, "mouse:{button:?}"),
            Binding::MouseMotion => f.write_str("mouse:Motion"),
            Binding::MouseWheel => f.write_str("mouse:Wheel"),
            Binding::Gamepad(button) => write!(f, "gamepad:{}", gamepad_button_name(*button)),
            Binding::Stick(Stick::Left) => f.write_str("gamepad:LeftStick"),
            Binding::Stick(Stick::Right) => f.write_str("gamepad:RightStick"),
            Binding::Stick(Stick::DPad) => f.write_str("gamepad:DPad"),
            Binding::GamepadAxis(axis) => write!(f, "gamepad:{axis:?}"),
            Binding::Directions { up, down, left, right } => {
                let keys = [up, down, left, right].map(|b| b.to_string());
                match keys.each_ref().map(String::as_str) {
                    ["W", "S", "A", "D"] => f.write_str("WASD"),
                    ["Up", "Down", "Left", "Right"] => f.write_str("Arrows"),
                    [u, d, l, r] => write!(f, "{{ up = \"{u}\", down = \"{d}\", left = \"{l}\", right = \"{r}\" }}"),
                }
            }
            Binding::Pair { negative, positive } => write!(f, "{{ negative = \"{negative}\", positive = \"{positive}\" }}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_read_and_write_back() {
        for text in ["Space", "A", "7", "Up", "mouse:Left", "mouse:Motion", "gamepad:South", "gamepad:LeftStick", "gamepad:RightTrigger", "WASD", "Arrows", "gamepad:Paddle1"] {
            let binding = Binding::parse(text).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(binding.to_string(), text);
            assert_eq!(Binding::parse(&binding.to_string()).unwrap(), binding);
        }
        // Xbox and PlayStation names are the same positions.
        assert_eq!(Binding::parse("gamepad:A").unwrap(), Binding::parse("gamepad:Cross").unwrap());
        assert_eq!(Binding::parse("gamepad:RB").unwrap(), Binding::Gamepad(GamepadButton::RightTrigger));
        assert_eq!(Binding::parse("gamepad:RT").unwrap(), Binding::Gamepad(GamepadButton::RightTrigger2));
        assert!(Binding::parse("gamepad:Q").unwrap_err().contains("by position"));
        assert!(Binding::parse("Spacebarr").is_err());
        let pair = Binding::from_toml(&toml::Value::Table("negative = \"Q\"\npositive = \"E\"".parse().unwrap())).unwrap();
        assert_eq!(Binding::from_toml(&pair.to_toml()).unwrap(), pair);
    }
}
