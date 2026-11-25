//! Game controllers on Android: the game's activity (which z3d writes) keeps each controller's
//! state from Android's own controller support, and this reads it every frame, with the same
//! standard buttons as everywhere else (Android names them by position too).

use std::collections::HashMap;

use bevy::input::InputSystems;
use bevy::input::gamepad::GamepadRumbleRequest;
use bevy::prelude::*;
use jni::objects::{JFloatArray, JObject, JString, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};

use super::feed::{BUTTONS, Feed, PadState};
use super::{GamepadDetails, GamepadKind};

/// The digital trigger bits past the standard buttons (controllers without analog triggers).
const LEFT_TRIGGER_BIT: u32 = 21;
const RIGHT_TRIGGER_BIT: u32 = 22;

#[derive(Resource, Default)]
struct AndroidPads {
    /// By Android's device id.
    pads: HashMap<i32, (Entity, PadState)>,
}

pub struct AndroidGamepadsPlugin;

impl Plugin for AndroidGamepadsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AndroidPads>()
            .add_systems(PreUpdate, read_controllers.before(InputSystems))
            .add_systems(PostUpdate, rumble);
    }
}

/// Runs `call` with the Java environment and the game's activity.
fn with_activity<T>(call: impl FnOnce(&mut Env, &JObject) -> jni::errors::Result<T>) -> Option<T> {
    let app = bevy::android::ANDROID_APP.get()?;
    // SAFETY: the pointers come from Android for the life of the app.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| {
        // SAFETY: the activity reference is valid for the life of the app.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        call(env, &activity)
    })
    .ok()
}

/// Each controller's id and 9 values, from the activity.
fn read_state() -> Vec<f32> {
    with_activity(|env, activity| {
        let state = env.call_method(activity, jni_str!("z3dGamepadState"), jni_sig!("()[F"), &[])?.l()?;
        let array = JFloatArray::cast_local(env, state)?;
        let mut values = vec![0.0; array.len(env)?];
        array.get_region(env, 0, &mut values)?;
        Ok(values)
    })
    .unwrap_or_default()
}

/// A controller's vendor, product and name.
fn read_info(id: i32) -> (u16, u16, String) {
    let info = with_activity(|env, activity| {
        let text = env.call_method(activity, jni_str!("z3dGamepadInfo"), jni_sig!("(I)Ljava/lang/String;"), &[JValue::Int(id)])?.l()?;
        let text = env.cast_local::<JString>(text)?;
        text.try_to_string(env)
    })
    .unwrap_or_default();
    let mut parts = info.splitn(3, ':');
    let vendor = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let product = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (vendor, product, parts.next().unwrap_or("Controller").to_string())
}

/// What a controller is, from its maker (Android doesn't say what's printed on the buttons).
fn details(vendor: u16) -> GamepadDetails {
    let kind = match vendor {
        0x045e => GamepadKind::Xbox,
        0x054c => GamepadKind::PlayStation,
        0x057e => GamepadKind::Nintendo,
        0x28de => GamepadKind::Steam,
        _ => GamepadKind::Other,
    };
    let labels = match kind {
        GamepadKind::PlayStation => ["Cross", "Circle", "Square", "Triangle"],
        // Nintendo's A is on the right and B at the bottom.
        GamepadKind::Nintendo => ["B", "A", "Y", "X"],
        _ => ["A", "B", "X", "Y"],
    };
    GamepadDetails { kind, labels: labels.map(String::from), ..default() }
}

fn read_controllers(mut commands: Commands, mut known: ResMut<AndroidPads>, mut feed: Feed) {
    let values = read_state();
    let now: HashMap<i32, &[f32]> = values.as_chunks::<10>().0.iter().map(|pad| (pad[0] as i32, &pad[1..])).collect();

    known.pads.retain(|id, (entity, _)| {
        if now.contains_key(id) {
            return true;
        }
        feed.disconnected(*entity);
        commands.entity(*entity).remove::<GamepadDetails>();
        false
    });
    for (id, pad) in &now {
        let (entity, state) = match known.pads.get_mut(id) {
            Some(known) => known,
            None => {
                let (vendor, product, name) = read_info(*id);
                let details = details(vendor);
                info!("Game controller connected: {name} ({:?})", details.kind);
                let entity = commands.spawn((details, Name::new(name.clone()))).id();
                feed.connected(entity, name, Some(vendor), Some(product));
                known.pads.entry(*id).or_insert((entity, PadState::default()))
            }
        };
        let bits = pad[0] as u32;
        let mut buttons = [false; BUTTONS.len()];
        for (i, button) in buttons.iter_mut().enumerate() {
            *button = bits & (1 << i) != 0;
        }
        // The D-pad as a hat (most controllers) as well as keys.
        let (hat_x, hat_y) = (pad[7], pad[8]);
        buttons[11] |= hat_y < -0.5;
        buttons[12] |= hat_y > 0.5;
        buttons[13] |= hat_x < -0.5;
        buttons[14] |= hat_x > 0.5;
        let digital = |bit: u32| if bits & (1 << bit) != 0 { 1.0 } else { 0.0 };
        let new = PadState {
            buttons,
            axes: [pad[1], pad[2], pad[3], pad[4], pad[5].max(digital(LEFT_TRIGGER_BIT)), pad[6].max(digital(RIGHT_TRIGGER_BIT))]
                .map(|v| v.clamp(-1.0, 1.0)),
        };
        feed.update(*entity, state, new);
    }
}

/// Bevy's rumble requests. Android controllers have one strength for all their motors.
fn rumble(known: Res<AndroidPads>, mut requests: MessageReader<GamepadRumbleRequest>) {
    for request in requests.read() {
        let Some(id) = known.pads.iter().find(|(_, (entity, _))| *entity == request.gamepad()).map(|(id, _)| *id) else { continue };
        let (strength, ms) = match request {
            GamepadRumbleRequest::Add { duration, intensity, .. } => {
                (intensity.strong_motor.max(intensity.weak_motor), duration.as_millis().min(i32::MAX as u128) as i32)
            }
            GamepadRumbleRequest::Stop { .. } => (0.0, 0),
        };
        with_activity(|env, activity| {
            env.call_method(activity, jni_str!("z3dRumble"), jni_sig!("(IFI)V"), &[JValue::Int(id), JValue::Float(strength), JValue::Int(ms)])?;
            Ok(())
        });
    }
}
