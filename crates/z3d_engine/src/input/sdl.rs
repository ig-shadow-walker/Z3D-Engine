//! Game controllers through SDL 3 (Windows, macOS, Linux, iOS), as Godot and most PC games
//! read them: Xbox, PlayStation, Switch, Steam Controller, 8BitDo and the many in SDL's
//! controller list, all with the same buttons, named by position (South is the bottom face
//! button whatever's printed on it).
//!
//! Each controller becomes one of Bevy's gamepads (an entity with `Gamepad`), so games read
//! it the usual Bevy way or through z3d's actions; [`GamepadDetails`] says what it is.
//! Bevy's rumble requests (`GamepadRumbleRequest`) make it rumble.

use std::collections::HashMap;
use std::ffi::CStr;

use bevy::input::InputSystems;
use bevy::input::gamepad::GamepadRumbleRequest;
use bevy::prelude::*;
use z3d_sdl_sys as sdl;

use super::feed::{BUTTONS, Feed, PadState};
use super::{GamepadDetails, GamepadKind, GamepadLight, GamepadMotion, ReadMotion, TriggerRumble};

/// SDL's buttons, in the order of feed::BUTTONS.
const SDL_BUTTONS: [i32; BUTTONS.len()] = [
    sdl::button::SOUTH,
    sdl::button::EAST,
    sdl::button::WEST,
    sdl::button::NORTH,
    sdl::button::BACK,
    sdl::button::GUIDE,
    sdl::button::START,
    sdl::button::LEFT_STICK,
    sdl::button::RIGHT_STICK,
    sdl::button::LEFT_SHOULDER,
    sdl::button::RIGHT_SHOULDER,
    sdl::button::DPAD_UP,
    sdl::button::DPAD_DOWN,
    sdl::button::DPAD_LEFT,
    sdl::button::DPAD_RIGHT,
    sdl::button::MISC1,
    sdl::button::RIGHT_PADDLE1,
    sdl::button::LEFT_PADDLE1,
    sdl::button::RIGHT_PADDLE2,
    sdl::button::LEFT_PADDLE2,
    sdl::button::TOUCHPAD,
];

/// One open controller.
struct Pad {
    handle: *mut sdl::SDL_Gamepad,
    entity: Entity,
    state: PadState,
    /// Its motion sensors are on.
    sensing: bool,
}

/// What z3d starts of SDL (and stops again: SDL counts starts, so apps in one process, such
/// as tests, each stop only their own).
const SUBSYSTEMS: u32 = sdl::SDL_INIT_GAMEPAD | sdl::SDL_INIT_HAPTIC | sdl::SDL_INIT_SENSOR;

/// SDL while the game runs, on the main thread (Apple's controller framework wants it there).
struct Sdl {
    pads: HashMap<sdl::SDL_JoystickID, Pad>,
    battery_timer: f32,
}

impl Drop for Sdl {
    fn drop(&mut self) {
        // SAFETY: the handles were opened by SDL_OpenGamepad and are closed once.
        unsafe {
            for pad in self.pads.values() {
                sdl::SDL_CloseGamepad(pad.handle);
            }
            sdl::SDL_QuitSubSystem(SUBSYSTEMS);
        }
    }
}

pub struct SdlGamepadsPlugin;

impl Plugin for SdlGamepadsPlugin {
    fn build(&self, app: &mut App) {
        // SAFETY: SDL is started once, here, on the main thread; its own events are off, as
        // z3d reads controllers' state each frame instead.
        let started = unsafe {
            sdl::SDL_SetMainReady();
            let started = sdl::SDL_Init(SUBSYSTEMS);
            if started {
                sdl::SDL_SetGamepadEventsEnabled(false);
                sdl::SDL_SetJoystickEventsEnabled(false);
            }
            started
        };
        if !started {
            // SAFETY: SDL_GetError returns a valid C string.
            let error = unsafe { CStr::from_ptr(sdl::SDL_GetError()) }.to_string_lossy();
            warn!("Game controllers aren't available: SDL couldn't start ({error}).");
            return;
        }
        app.insert_non_send(Sdl { pads: HashMap::new(), battery_timer: 0.0 })
            .add_systems(PreUpdate, read_controllers.before(InputSystems))
            .add_systems(PreUpdate, read_motion.after(read_controllers))
            .add_systems(PostUpdate, (rumble, rumble_triggers, set_lights));
    }
}

fn text(pointer: *const std::ffi::c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    // SAFETY: SDL returns valid C strings (or null, handled above).
    unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
}

/// What's printed on a face button, from SDL.
fn label(handle: *mut sdl::SDL_Gamepad, button: i32) -> &'static str {
    // SAFETY: the handle is an open gamepad.
    match unsafe { sdl::SDL_GetGamepadButtonLabel(handle, button) } {
        sdl::label::A => "A",
        sdl::label::B => "B",
        sdl::label::X => "X",
        sdl::label::Y => "Y",
        sdl::label::CROSS => "Cross",
        sdl::label::CIRCLE => "Circle",
        sdl::label::SQUARE => "Square",
        sdl::label::TRIANGLE => "Triangle",
        _ => "",
    }
}

fn details(handle: *mut sdl::SDL_Gamepad) -> GamepadDetails {
    // SAFETY: the handle is an open gamepad.
    unsafe {
        let kind = match sdl::SDL_GetGamepadType(handle) {
            sdl::kind::XBOX360 | sdl::kind::XBOXONE => GamepadKind::Xbox,
            sdl::kind::PS3 | sdl::kind::PS4 | sdl::kind::PS5 => GamepadKind::PlayStation,
            sdl::kind::SWITCH_PRO | sdl::kind::JOYCON_LEFT | sdl::kind::JOYCON_RIGHT | sdl::kind::JOYCON_PAIR | sdl::kind::GAMECUBE => GamepadKind::Nintendo,
            sdl::kind::STEAM => GamepadKind::Steam,
            _ => GamepadKind::Other,
        };
        let mut details = GamepadDetails {
            kind,
            labels: [sdl::button::SOUTH, sdl::button::EAST, sdl::button::WEST, sdl::button::NORTH].map(|b| label(handle, b).to_string()),
            has_gyro: sdl::SDL_GamepadHasSensor(handle, sdl::sensor::GYRO),
            has_accelerometer: sdl::SDL_GamepadHasSensor(handle, sdl::sensor::ACCEL),
            ..default()
        };
        read_battery(handle, &mut details);
        details
    }
}

fn read_battery(handle: *mut sdl::SDL_Gamepad, details: &mut GamepadDetails) {
    let mut percent = -1;
    // SAFETY: the handle is an open gamepad.
    let state = unsafe { sdl::SDL_GetGamepadPowerInfo(handle, &mut percent) };
    details.battery = (percent >= 0).then_some(percent as u8);
    details.charging = matches!(state, sdl::power::CHARGING | sdl::power::CHARGED);
    details.wired = state == sdl::power::NO_BATTERY;
}

fn read_controllers(
    mut commands: Commands,
    mut sdl_state: NonSendMut<Sdl>,
    time: Res<Time<Real>>,
    mut details_query: Query<&mut GamepadDetails>,
    mut feed: Feed,
) {
    let Sdl { pads, battery_timer } = &mut *sdl_state;
    // SAFETY: SDL was started in the plugin; the id list is SDL's and freed with SDL_free.
    let connected: Vec<sdl::SDL_JoystickID> = unsafe {
        sdl::SDL_UpdateGamepads();
        // Nothing reads SDL's own event queue: keep it empty.
        sdl::SDL_FlushEvents(0, u32::MAX);
        let mut count = 0;
        let ids = sdl::SDL_GetGamepads(&mut count);
        let list = if ids.is_null() { Vec::new() } else { std::slice::from_raw_parts(ids, count.max(0) as usize).to_vec() };
        sdl::SDL_free(ids.cast());
        list
    };

    // Unplugged controllers.
    pads.retain(|id, pad| {
        if connected.contains(id) {
            return true;
        }
        // SAFETY: opened by SDL_OpenGamepad, closed once.
        unsafe { sdl::SDL_CloseGamepad(pad.handle) };
        feed.disconnected(pad.entity);
        commands.entity(pad.entity).remove::<GamepadDetails>();
        false
    });
    // Plugged-in ones.
    for id in &connected {
        if pads.contains_key(id) {
            continue;
        }
        // SAFETY: the id comes from SDL_GetGamepads.
        let handle = unsafe { sdl::SDL_OpenGamepad(*id) };
        if handle.is_null() {
            continue;
        }
        let details = details(handle);
        // SAFETY: an open gamepad.
        let (name, vendor, product) = unsafe { (text(sdl::SDL_GetGamepadName(handle)), sdl::SDL_GetGamepadVendor(handle), sdl::SDL_GetGamepadProduct(handle)) };
        info!("Game controller connected: {name} ({:?})", details.kind);
        let entity = commands.spawn((details, Name::new(name.clone()))).id();
        feed.connected(entity, name, Some(vendor), Some(product));
        pads.insert(*id, Pad { handle, entity, state: PadState::default(), sensing: false });
    }

    *battery_timer += time.delta_secs();
    let check_batteries = *battery_timer >= 2.0;
    if check_batteries {
        *battery_timer = 0.0;
    }
    for pad in pads.values_mut() {
        let handle = pad.handle;
        let read = |axis: i32| {
            // SAFETY: an open gamepad.
            (unsafe { sdl::SDL_GetGamepadAxis(handle, axis) } as f32 / 32767.0).clamp(-1.0, 1.0)
        };
        let now = PadState {
            // SAFETY: an open gamepad.
            buttons: SDL_BUTTONS.map(|button| unsafe { sdl::SDL_GetGamepadButton(handle, button) }),
            // SDL's sticks have down positive; Bevy's up.
            axes: [
                read(sdl::axis::LEFTX),
                -read(sdl::axis::LEFTY),
                read(sdl::axis::RIGHTX),
                -read(sdl::axis::RIGHTY),
                read(sdl::axis::LEFT_TRIGGER),
                read(sdl::axis::RIGHT_TRIGGER),
            ],
        };
        feed.update(pad.entity, &mut pad.state, now);
        if check_batteries && let Ok(mut details) = details_query.get_mut(pad.entity) {
            let mut fresh = details.clone();
            read_battery(pad.handle, &mut fresh);
            details.set_if_neq(fresh);
        }
    }
}

/// Motion sensors, for gamepads the game reads them on ([`ReadMotion`]).
fn read_motion(mut commands: Commands, mut sdl_state: NonSendMut<Sdl>, readers: Query<Has<ReadMotion>>, mut motions: Query<&mut GamepadMotion>) {
    for pad in sdl_state.pads.values_mut() {
        let wanted = readers.get(pad.entity).unwrap_or(false);
        if wanted != pad.sensing {
            // SAFETY: an open gamepad.
            unsafe {
                for sensor in [sdl::sensor::GYRO, sdl::sensor::ACCEL] {
                    if sdl::SDL_GamepadHasSensor(pad.handle, sensor) {
                        sdl::SDL_SetGamepadSensorEnabled(pad.handle, sensor, wanted);
                    }
                }
            }
            pad.sensing = wanted;
            if !wanted {
                commands.entity(pad.entity).remove::<GamepadMotion>();
            }
        }
        if !pad.sensing {
            continue;
        }
        let read = |sensor: i32| {
            let mut values = [0.0f32; 3];
            // SAFETY: an open gamepad; three values for the gyro and accelerometer.
            unsafe { sdl::SDL_GetGamepadSensorData(pad.handle, sensor, values.as_mut_ptr(), 3) };
            Vec3::from_array(values)
        };
        let motion = GamepadMotion { gyro: read(sdl::sensor::GYRO), accelerometer: read(sdl::sensor::ACCEL) };
        match motions.get_mut(pad.entity) {
            Ok(mut current) => {
                current.set_if_neq(motion);
            }
            Err(_) => {
                commands.entity(pad.entity).insert(motion);
            }
        }
    }
}

/// Trigger rumble (Xbox One and later controllers).
fn rumble_triggers(sdl_state: NonSend<Sdl>, mut requests: MessageReader<TriggerRumble>) {
    for request in requests.read() {
        let Some(pad) = sdl_state.pads.values().find(|pad| pad.entity == request.gamepad) else { continue };
        let level = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
        let ms = request.duration.as_millis().min(u32::MAX as u128) as u32;
        // SAFETY: an open gamepad.
        unsafe { sdl::SDL_RumbleGamepadTriggers(pad.handle, level(request.left), level(request.right), ms) };
    }
}

/// Gamepads' lights, set with [`GamepadLight`].
fn set_lights(sdl_state: NonSend<Sdl>, lights: Query<(Entity, &GamepadLight), Changed<GamepadLight>>) {
    for (entity, light) in &lights {
        let Some(pad) = sdl_state.pads.values().find(|pad| pad.entity == entity) else { continue };
        let [r, g, b, _] = light.0.to_srgba().to_u8_array();
        // SAFETY: an open gamepad.
        unsafe { sdl::SDL_SetGamepadLED(pad.handle, r, g, b) };
    }
}

/// Bevy's rumble requests: `strong_motor` is the low-frequency motor, `weak_motor` the
/// high-frequency one.
fn rumble(sdl_state: NonSend<Sdl>, mut requests: MessageReader<GamepadRumbleRequest>) {
    for request in requests.read() {
        let Some(pad) = sdl_state.pads.values().find(|pad| pad.entity == request.gamepad()) else { continue };
        let (low, high, ms) = match request {
            GamepadRumbleRequest::Add { duration, intensity, .. } => {
                let level = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
                (level(intensity.strong_motor), level(intensity.weak_motor), duration.as_millis().min(u32::MAX as u128) as u32)
            }
            GamepadRumbleRequest::Stop { .. } => (0, 0, 0),
        };
        // SAFETY: an open gamepad.
        unsafe { sdl::SDL_RumbleGamepad(pad.handle, low, high, ms) };
    }
}
