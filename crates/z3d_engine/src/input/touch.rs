//! Touch: on-screen controls that drive actions, and gestures.
//!
//! Put a [`TouchStick`] or [`TouchButton`] on a UI node (in a scene file or in code) and
//! touching it drives an action, as a stick or a key does:
//!
//! ```bsn
//! #MoveStick
//! Node { position_type: PositionType::Absolute, left: Val::Px(40.0), bottom: Val::Px(40.0), width: Val::Px(160.0), height: Val::Px(160.0) }
//! TouchStick { action: "move" }
//! Children [
//!     #Knob
//!     Node { width: Val::Px(60.0), height: Val::Px(60.0) }
//!     TouchStickKnob
//! ]
//! ```
//!
//! A stick's [`TouchStickKnob`] child (if it has one) follows the finger. Touches that start
//! on no control are gestures: [`Gestures`] has this frame's taps, swipes, pinch and drag.

use std::collections::HashMap;

use bevy::input::touch::Touches;
use bevy::prelude::*;
use bevy::ui::{ComputedNode, UiGlobalTransform, UiTransform, Val2};

use super::actions::Actions;

/// An on-screen stick: dragging a finger in this UI node drives a 2D action (the edge of the
/// node is full tilt).
#[derive(Component, Reflect, Default, Debug, Clone)]
#[reflect(Component, Default)]
pub struct TouchStick {
    pub action: String,
    /// The stick's centre is where the finger first touches, not the node's centre.
    pub floating: bool,
}

/// An on-screen button: touching this UI node presses an action.
#[derive(Component, Reflect, Default, Debug, Clone)]
#[reflect(Component, Default)]
pub struct TouchButton {
    pub action: String,
}

/// The part of a [`TouchStick`] that moves with the finger: a child node of it.
#[derive(Component, Reflect, Default, Debug, Clone)]
#[reflect(Component, Default)]
pub struct TouchStickKnob;

/// This frame's gestures, from touches that didn't start on a control.
#[derive(Resource, Default, Debug, Clone)]
pub struct Gestures {
    /// Where quick touches ended (logical pixels).
    pub taps: Vec<Vec2>,
    /// A quick, long movement that ended this frame: its direction (up positive) and length
    /// in logical pixels.
    pub swipe: Option<Vec2>,
    /// How much two fingers moved apart this frame (1.1: 10% further apart; 1 for none).
    pub pinch: f32,
    /// One finger's movement this frame (up positive).
    pub drag: Vec2,
}

/// A touch on a control, or a gesture's start.
pub(super) struct Held {
    control: Option<Entity>,
    started: f32,
}

pub(super) struct TouchPlugin;

impl Plugin for TouchPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<(TouchStick, TouchButton, TouchStickKnob)>().init_resource::<Gestures>();
    }
}

/// The touch controls' values this frame, and the gestures. Runs before the actions are
/// worked out.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn read_touches(
    touches: Res<Touches>,
    time: Res<Time<Real>>,
    mut actions: ResMut<Actions>,
    mut gestures: ResMut<Gestures>,
    sticks: Query<(Entity, &TouchStick, &ComputedNode, &UiGlobalTransform, Option<&Children>)>,
    buttons: Query<(Entity, &TouchButton, &ComputedNode, &UiGlobalTransform)>,
    mut knobs: Query<&mut UiTransform, With<TouchStickKnob>>,
    mut held: Local<HashMap<u64, Held>>,
    mut last_pinch: Local<Option<f32>>,
) {
    let now = time.elapsed_secs();
    *gestures = Gestures { pinch: 1.0, ..default() };
    // Touch positions are logical pixels; UI nodes are laid out in physical ones.
    let physical = |point: Vec2, node: &ComputedNode| point / node.inverse_scale_factor();

    for touch in touches.iter_just_pressed() {
        let start = touch.start_position();
        let control = sticks
            .iter()
            .find(|(_, _, node, transform, _)| node.contains_point(**transform, physical(start, node)))
            .map(|(e, ..)| e)
            .or_else(|| buttons.iter().find(|(_, _, node, transform)| node.contains_point(**transform, physical(start, node))).map(|(e, ..)| e));
        held.insert(touch.id(), Held { control, started: now });
    }

    let mut values: HashMap<String, Vec2> = HashMap::new();
    let mut free = Vec::new();
    for touch in touches.iter() {
        let Some(control) = held.get(&touch.id()).and_then(|h| h.control) else {
            free.push(touch);
            continue;
        };
        if let Ok((_, stick, node, transform, children)) = sticks.get(control) {
            let centre = if stick.floating {
                transform.try_inverse().map(|t| t.transform_point2(physical(touch.start_position(), node))).unwrap_or_default()
            } else {
                Vec2::ZERO
            };
            let offset = transform.try_inverse().map(|t| t.transform_point2(physical(touch.position(), node))).unwrap_or_default() - centre;
            let half = (node.size() / 2.0).max(Vec2::ONE);
            // UI y grows downwards; actions have up positive.
            let value = Vec2::new(offset.x / half.x, -offset.y / half.y).clamp_length_max(1.0);
            values.insert(stick.action.clone(), value);
            for child in children.into_iter().flatten() {
                if let Ok(mut knob) = knobs.get_mut(*child) {
                    let moved = Vec2::new(value.x, -value.y) * half * node.inverse_scale_factor();
                    knob.translation = Val2::px(moved.x, moved.y);
                }
            }
        } else if let Ok((_, button, ..)) = buttons.get(control) {
            values.insert(button.action.clone(), Vec2::X);
        }
    }
    // Sticks let go of: back to the middle.
    for touch in touches.iter_just_released().chain(touches.iter_just_canceled()) {
        if let Some(Held { control: Some(control), .. }) = held.get(&touch.id())
            && let Ok((.., Some(children))) = sticks.get(*control)
        {
            for child in children {
                if let Ok(mut knob) = knobs.get_mut(*child) {
                    knob.translation = Val2::ZERO;
                }
            }
        }
    }
    actions.set_touch(values);

    // Gestures.
    for touch in touches.iter_just_released() {
        if let Some(Held { control: None, started }) = held.get(&touch.id()) {
            let moved = touch.position() - touch.start_position();
            let quick = now - started < 0.3;
            if quick && moved.length() < 12.0 {
                gestures.taps.push(touch.position());
            } else if quick && moved.length() > 60.0 {
                gestures.swipe = Some(Vec2::new(moved.x, -moved.y));
            }
        }
    }
    match free.as_slice() {
        [one] => {
            let delta = one.delta();
            gestures.drag = Vec2::new(delta.x, -delta.y);
            *last_pinch = None;
        }
        [a, b, ..] => {
            let distance = a.position().distance(b.position());
            if let Some(last) = *last_pinch
                && last > 0.0
            {
                gestures.pinch = distance / last;
            }
            *last_pinch = Some(distance);
        }
        [] => *last_pinch = None,
    }
    held.retain(|id, _| touches.get_pressed(*id).is_some());
}
