//! Game input: game controllers on every platform, all with the same standard buttons (named
//! by position, as SDL, Godot and Unity name them: South is the bottom face button, Xbox A,
//! PlayStation Cross, Nintendo B).
//!
//! Controllers are Bevy's gamepads (entities with `Gamepad`), read through SDL 3 on Windows,
//! macOS, Linux and iOS, and through Android's own controller support on Android. [`GamepadDetails`] on each says what kind it is, what its face buttons
//! say (for button prompts), and its battery.

use std::path::PathBuf;

use bevy::input::gamepad::GamepadButton;
use bevy::prelude::*;

pub use actions::{ActionDef, ActionKind, ActionState, Actions, Device, InputConfig, PlayerActions};
pub use bindings::Binding;
pub use touch::{Gestures, TouchButton, TouchStick, TouchStickKnob};

mod actions;
#[cfg(target_os = "android")]
mod android;
pub mod bindings;
mod feed;
mod prompts;
mod touch;
#[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
mod sdl;

/// Buttons beyond Bevy's standard set, the same on every platform.
pub mod buttons {
    use bevy::input::gamepad::GamepadButton;

    /// Share (Xbox Series), Create/Mic (PlayStation 5), Capture (Switch).
    pub const SHARE: GamepadButton = GamepadButton::Other(15);
    /// The back paddles (Xbox Elite, Steam Controller, DualSense Edge): upper right.
    pub const RIGHT_PADDLE_1: GamepadButton = GamepadButton::Other(16);
    /// Upper left back paddle.
    pub const LEFT_PADDLE_1: GamepadButton = GamepadButton::Other(17);
    /// Lower right back paddle.
    pub const RIGHT_PADDLE_2: GamepadButton = GamepadButton::Other(18);
    /// Lower left back paddle.
    pub const LEFT_PADDLE_2: GamepadButton = GamepadButton::Other(19);
    /// Pressing the PlayStation touchpad.
    pub const TOUCHPAD: GamepadButton = GamepadButton::Other(20);
}

/// The family a controller belongs to, for button prompts and colours.
#[derive(Reflect, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GamepadKind {
    Xbox,
    PlayStation,
    Nintendo,
    Steam,
    /// Anything else with the standard layout (8BitDo, generic, ...): shown as Xbox-style.
    #[default]
    Other,
}

/// What a connected controller is, on its gamepad entity.
#[derive(Component, Reflect, Debug, Clone, PartialEq, Default)]
#[reflect(Component)]
pub struct GamepadDetails {
    pub kind: GamepadKind,
    /// What's printed on the South, East, West and North buttons ("A", "Cross", ...; empty
    /// when unknown).
    pub labels: [String; 4],
    /// Battery charge in percent, when the controller says.
    pub battery: Option<u8>,
    pub charging: bool,
    /// Plugged in with no battery.
    pub wired: bool,
    pub has_gyro: bool,
    pub has_accelerometer: bool,
}

impl GamepadDetails {
    /// What's printed on a face button, for prompts ("Press A" / "Press Cross"); `None` for
    /// other buttons or when unknown.
    pub fn label(&self, button: GamepadButton) -> Option<&str> {
        let i = match button {
            GamepadButton::South => 0,
            GamepadButton::East => 1,
            GamepadButton::West => 2,
            GamepadButton::North => 3,
            _ => return None,
        };
        Some(self.labels[i].as_str()).filter(|l| !l.is_empty())
    }
}

/// Add to a gamepad to read its motion sensors (gyro and accelerometer), when it has them:
/// z3d turns them on and keeps [`GamepadMotion`] up to date. Windows, macOS, Linux and iOS.
#[derive(Component, Reflect, Default, Debug, Clone)]
#[reflect(Component, Default)]
pub struct ReadMotion;

/// A gamepad's motion, with [`ReadMotion`]: its turning speed (radians a second, around its
/// x, y and z) and acceleration (metres a second squared, gravity included).
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default)]
pub struct GamepadMotion {
    pub gyro: Vec3,
    pub accelerometer: Vec3,
}

/// Sets a gamepad's light (the PlayStation light bar, for one), when it has one.
#[derive(Component, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Component)]
pub struct GamepadLight(pub Color);

/// Rumbles a gamepad's triggers (Xbox One and later): strengths from 0 to 1.
#[derive(Message, Debug, Clone, Copy)]
pub struct TriggerRumble {
    pub gamepad: Entity,
    pub left: f32,
    pub right: f32,
    pub duration: std::time::Duration,
}

/// z3d's input: game controllers on every platform, and the game's actions.
pub struct InputPlugin {
    /// z3d.toml's `[input]`.
    pub config: InputConfig,
    /// Where players' own bindings are kept.
    pub save_to: Option<PathBuf>,
}

impl Plugin for InputPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<(GamepadDetails, ReadMotion, GamepadMotion, GamepadLight)>()
            .add_message::<TriggerRumble>()
            .add_plugins(actions::ActionsPlugin { config: self.config.clone(), save_to: self.save_to.clone() });
        // In web browsers, Bevy reads game controllers itself (gilrs, through the browser).
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        app.add_plugins(sdl::SdlGamepadsPlugin);
        #[cfg(target_os = "android")]
        app.add_plugins(android::AndroidGamepadsPlugin);
    }
}
