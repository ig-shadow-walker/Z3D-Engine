//! What every controller backend (SDL, Android) shares: the standard buttons in one order, a
//! controller's state, and turning changes in it into Bevy's gamepad events.

use bevy::ecs::system::SystemParam;
use bevy::input::gamepad::{
    GamepadAxis, GamepadButton, GamepadConnection, GamepadConnectionEvent, RawGamepadAxisChangedEvent, RawGamepadButtonChangedEvent, RawGamepadEvent,
};
use bevy::prelude::*;

use super::buttons;

/// The standard buttons, in the order backends report them.
pub(super) const BUTTONS: [GamepadButton; 21] = [
    GamepadButton::South,
    GamepadButton::East,
    GamepadButton::West,
    GamepadButton::North,
    GamepadButton::Select,
    GamepadButton::Mode,
    GamepadButton::Start,
    GamepadButton::LeftThumb,
    GamepadButton::RightThumb,
    GamepadButton::LeftTrigger,
    GamepadButton::RightTrigger,
    GamepadButton::DPadUp,
    GamepadButton::DPadDown,
    GamepadButton::DPadLeft,
    GamepadButton::DPadRight,
    buttons::SHARE,
    buttons::RIGHT_PADDLE_1,
    buttons::LEFT_PADDLE_1,
    buttons::RIGHT_PADDLE_2,
    buttons::LEFT_PADDLE_2,
    buttons::TOUCHPAD,
];

/// The sticks (up and right positive) and triggers (0 to 1), in the order backends report them.
pub(super) const AXES: [GamepadAxis; 6] =
    [GamepadAxis::LeftStickX, GamepadAxis::LeftStickY, GamepadAxis::RightStickX, GamepadAxis::RightStickY, GamepadAxis::LeftZ, GamepadAxis::RightZ];

/// A controller's buttons and axes, as last read.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct PadState {
    pub buttons: [bool; BUTTONS.len()],
    pub axes: [f32; AXES.len()],
}

/// Writes Bevy's gamepad events, as Bevy's own gamepad plugin does.
#[derive(SystemParam)]
pub(super) struct Feed<'w> {
    events: MessageWriter<'w, RawGamepadEvent>,
    connections: MessageWriter<'w, GamepadConnectionEvent>,
    buttons: MessageWriter<'w, RawGamepadButtonChangedEvent>,
    axes: MessageWriter<'w, RawGamepadAxisChangedEvent>,
}

impl Feed<'_> {
    pub fn connected(&mut self, gamepad: Entity, name: String, vendor_id: Option<u16>, product_id: Option<u16>) {
        let event = GamepadConnectionEvent::new(gamepad, GamepadConnection::Connected { name, vendor_id, product_id });
        self.events.write(event.clone().into());
        self.connections.write(event);
    }

    pub fn disconnected(&mut self, gamepad: Entity) {
        let event = GamepadConnectionEvent::new(gamepad, GamepadConnection::Disconnected);
        self.events.write(event.clone().into());
        self.connections.write(event);
    }

    fn button(&mut self, gamepad: Entity, button: GamepadButton, value: f32) {
        self.events.write(RawGamepadButtonChangedEvent::new(gamepad, button, value).into());
        self.buttons.write(RawGamepadButtonChangedEvent::new(gamepad, button, value));
    }

    /// Sends what changed from `old` to `new`, and remembers `new`.
    pub fn update(&mut self, gamepad: Entity, old: &mut PadState, new: PadState) {
        for (i, button) in BUTTONS.iter().enumerate() {
            if new.buttons[i] != old.buttons[i] {
                self.button(gamepad, *button, if new.buttons[i] { 1.0 } else { 0.0 });
            }
        }
        for (i, axis) in AXES.iter().enumerate() {
            if new.axes[i] == old.axes[i] {
                continue;
            }
            self.events.write(RawGamepadAxisChangedEvent::new(gamepad, *axis, new.axes[i]).into());
            self.axes.write(RawGamepadAxisChangedEvent::new(gamepad, *axis, new.axes[i]));
            // Triggers are analog buttons too, as Bevy has them.
            if *axis == GamepadAxis::LeftZ {
                self.button(gamepad, GamepadButton::LeftTrigger2, new.axes[i]);
            } else if *axis == GamepadAxis::RightZ {
                self.button(gamepad, GamepadButton::RightTrigger2, new.axes[i]);
            }
        }
        *old = new;
    }
}
