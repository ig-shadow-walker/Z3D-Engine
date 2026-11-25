//! The SDL 3 gamepad calls z3d makes (SDL's names and values, from SDL_gamepad.h), for SDL's
//! controller code that build.rs compiles. Windows, macOS, Linux and iOS; on Android there's
//! nothing here (its controllers come through the game's activity).

#![allow(non_camel_case_types, non_snake_case)]
#![cfg(not(target_os = "android"))]

use std::ffi::{c_char, c_int, c_void};

pub type SDL_JoystickID = u32;

/// An open gamepad.
#[repr(C)]
pub struct SDL_Gamepad {
    _private: [u8; 0],
}

pub const SDL_INIT_JOYSTICK: u32 = 0x0000_0200;
pub const SDL_INIT_HAPTIC: u32 = 0x0000_1000;
pub const SDL_INIT_GAMEPAD: u32 = 0x0000_2000;
pub const SDL_INIT_SENSOR: u32 = 0x0000_8000;

/// SDL_GamepadButton: named by position (south is the bottom face button).
pub mod button {
    pub const SOUTH: i32 = 0;
    pub const EAST: i32 = 1;
    pub const WEST: i32 = 2;
    pub const NORTH: i32 = 3;
    pub const BACK: i32 = 4;
    pub const GUIDE: i32 = 5;
    pub const START: i32 = 6;
    pub const LEFT_STICK: i32 = 7;
    pub const RIGHT_STICK: i32 = 8;
    pub const LEFT_SHOULDER: i32 = 9;
    pub const RIGHT_SHOULDER: i32 = 10;
    pub const DPAD_UP: i32 = 11;
    pub const DPAD_DOWN: i32 = 12;
    pub const DPAD_LEFT: i32 = 13;
    pub const DPAD_RIGHT: i32 = 14;
    /// Share (Xbox Series), Mic (PS5), Capture (Switch).
    pub const MISC1: i32 = 15;
    /// The back paddles (Xbox Elite, Steam Controller, DualSense Edge).
    pub const RIGHT_PADDLE1: i32 = 16;
    pub const LEFT_PADDLE1: i32 = 17;
    pub const RIGHT_PADDLE2: i32 = 18;
    pub const LEFT_PADDLE2: i32 = 19;
    /// Pressing the PlayStation touchpad.
    pub const TOUCHPAD: i32 = 20;
    pub const COUNT: i32 = 26;
}

/// SDL_GamepadAxis: sticks from -32768 to 32767 (down is positive Y); triggers from 0 to 32767.
pub mod axis {
    pub const LEFTX: i32 = 0;
    pub const LEFTY: i32 = 1;
    pub const RIGHTX: i32 = 2;
    pub const RIGHTY: i32 = 3;
    pub const LEFT_TRIGGER: i32 = 4;
    pub const RIGHT_TRIGGER: i32 = 5;
}

/// SDL_GamepadType.
pub mod kind {
    pub const UNKNOWN: i32 = 0;
    pub const STANDARD: i32 = 1;
    pub const XBOX360: i32 = 2;
    pub const XBOXONE: i32 = 3;
    pub const PS3: i32 = 4;
    pub const PS4: i32 = 5;
    pub const PS5: i32 = 6;
    pub const SWITCH_PRO: i32 = 7;
    pub const JOYCON_LEFT: i32 = 8;
    pub const JOYCON_RIGHT: i32 = 9;
    pub const JOYCON_PAIR: i32 = 10;
    pub const GAMECUBE: i32 = 11;
    pub const STEAM: i32 = 12;
}

/// SDL_GamepadButtonLabel: what's printed on a face button.
pub mod label {
    pub const UNKNOWN: i32 = 0;
    pub const A: i32 = 1;
    pub const B: i32 = 2;
    pub const X: i32 = 3;
    pub const Y: i32 = 4;
    pub const CROSS: i32 = 5;
    pub const CIRCLE: i32 = 6;
    pub const SQUARE: i32 = 7;
    pub const TRIANGLE: i32 = 8;
}

/// SDL_SensorType.
pub mod sensor {
    pub const ACCEL: i32 = 1;
    pub const GYRO: i32 = 2;
}

/// SDL_PowerState.
pub mod power {
    pub const ERROR: i32 = -1;
    pub const UNKNOWN: i32 = 0;
    pub const ON_BATTERY: i32 = 1;
    pub const NO_BATTERY: i32 = 2;
    pub const CHARGING: i32 = 3;
    pub const CHARGED: i32 = 4;
}

unsafe extern "C" {
    pub fn SDL_SetMainReady();
    pub fn SDL_Init(flags: u32) -> bool;
    pub fn SDL_FlushEvents(min_type: u32, max_type: u32);
    pub fn SDL_Quit();
    pub fn SDL_QuitSubSystem(flags: u32);
    pub fn SDL_GetError() -> *const c_char;
    pub fn SDL_SetHint(name: *const c_char, value: *const c_char) -> bool;
    pub fn SDL_free(memory: *mut c_void);

    pub fn SDL_SetGamepadEventsEnabled(enabled: bool);
    pub fn SDL_SetJoystickEventsEnabled(enabled: bool);
    pub fn SDL_UpdateGamepads();
    pub fn SDL_GetGamepads(count: *mut c_int) -> *mut SDL_JoystickID;
    pub fn SDL_AddGamepadMapping(mapping: *const c_char) -> c_int;

    pub fn SDL_OpenGamepad(id: SDL_JoystickID) -> *mut SDL_Gamepad;
    pub fn SDL_CloseGamepad(gamepad: *mut SDL_Gamepad);
    pub fn SDL_GamepadConnected(gamepad: *mut SDL_Gamepad) -> bool;
    pub fn SDL_GetGamepadID(gamepad: *mut SDL_Gamepad) -> SDL_JoystickID;
    pub fn SDL_GetGamepadName(gamepad: *mut SDL_Gamepad) -> *const c_char;
    pub fn SDL_GetGamepadType(gamepad: *mut SDL_Gamepad) -> c_int;
    pub fn SDL_GetGamepadVendor(gamepad: *mut SDL_Gamepad) -> u16;
    pub fn SDL_GetGamepadProduct(gamepad: *mut SDL_Gamepad) -> u16;
    pub fn SDL_GetGamepadPowerInfo(gamepad: *mut SDL_Gamepad, percent: *mut c_int) -> c_int;

    pub fn SDL_GetGamepadButton(gamepad: *mut SDL_Gamepad, button: c_int) -> bool;
    pub fn SDL_GetGamepadAxis(gamepad: *mut SDL_Gamepad, axis: c_int) -> i16;
    pub fn SDL_GetGamepadButtonLabel(gamepad: *mut SDL_Gamepad, button: c_int) -> c_int;

    pub fn SDL_GamepadHasSensor(gamepad: *mut SDL_Gamepad, sensor: c_int) -> bool;
    pub fn SDL_SetGamepadSensorEnabled(gamepad: *mut SDL_Gamepad, sensor: c_int, enabled: bool) -> bool;
    pub fn SDL_GetGamepadSensorData(gamepad: *mut SDL_Gamepad, sensor: c_int, data: *mut f32, values: c_int) -> bool;

    pub fn SDL_RumbleGamepad(gamepad: *mut SDL_Gamepad, low: u16, high: u16, duration_ms: u32) -> bool;
    pub fn SDL_RumbleGamepadTriggers(gamepad: *mut SDL_Gamepad, left: u16, right: u16, duration_ms: u32) -> bool;
    pub fn SDL_SetGamepadLED(gamepad: *mut SDL_Gamepad, red: u8, green: u8, blue: u8) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SDL starts its controller subsystems (finding no controllers is fine).
    #[test]
    fn sdl_starts() {
        unsafe {
            assert!(SDL_Init(SDL_INIT_GAMEPAD | SDL_INIT_HAPTIC | SDL_INIT_SENSOR), "{:?}", std::ffi::CStr::from_ptr(SDL_GetError()));
            SDL_SetGamepadEventsEnabled(false);
            SDL_SetJoystickEventsEnabled(false);
            SDL_UpdateGamepads();
            let mut count = 0;
            let ids = SDL_GetGamepads(&mut count);
            assert!(count >= 0);
            SDL_free(ids.cast());
            SDL_Quit();
        }
    }
}
