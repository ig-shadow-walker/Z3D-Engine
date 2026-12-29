//! Fingers: which way each joint closes and leans is worked out from the model itself, so one
//! hand shape fits every rig. (From Neko Animator, MIT: see NOTICE.md.)

use glam::{DQuat, DVec3};

use super::names::{Part, Side};
use super::pose::Pose;
use super::rig::Rig;

/// One finger: how far each joint is closed (0 as modelled, 1 fully), and how far it leans out
/// from the others (-1 to 1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Finger {
    pub bend: [f64; 3],
    pub spread: f64,
}

/// Thumb to little finger. None leaves a finger as it is.
pub type Shape = [Option<Finger>; 5];

pub const SHAPES: [&str; 8] = ["open", "wide", "relaxed", "fist", "grip", "point", "peace", "thumb-up"];

pub fn shape(name: &str) -> Option<Shape> {
    let all = |v: [f64; 5]| v.map(|b| Some(Finger { bend: [b; 3], spread: 0.0 }));
    let lean = |s: f64| Some(Finger { bend: [0.0; 3], spread: s });
    Some(match name {
        "open" => all([0.0; 5]),
        "wide" => [lean(0.8), lean(0.8), lean(0.0), lean(0.6), lean(0.8)],
        "relaxed" => all([0.15, 0.2, 0.27, 0.33, 0.38]),
        "fist" => all([0.8, 1.0, 1.0, 1.0, 1.0]),
        "grip" => all([0.75, 0.72, 0.78, 0.82, 0.86]),
        "point" => all([0.7, 0.0, 1.0, 1.0, 1.0]),
        "peace" => {
            let mut s = all([0.8, 0.0, 0.0, 1.0, 1.0]);
            (s[1], s[2]) = (lean(0.6), lean(-0.5));
            s
        }
        "thumb-up" => all([0.0, 1.0, 1.0, 1.0, 1.0]),
        _ => return None,
    })
}

const BEND: [f64; 3] = [72.0, 92.0, 62.0];
const THUMB_BEND: [f64; 3] = [22.0, 35.0, 48.0];
const SPREAD: [f64; 5] = [30.0, 18.0, 14.0, 14.0, 22.0];

/// Fingers fanned out or pressed together, with the middle one still.
pub fn fan(finger: usize, amount: f64) -> f64 {
    match finger {
        2 => 0.0,
        3 => amount * 0.75,
        _ => amount,
    }
}

/// How a hand lies in the scene when the model is at rest.
pub struct Frame {
    pub hand: usize,
    pub across: DVec3,
    pub along: DVec3,
    pub palm: DVec3,
}

pub fn frame(rig: &Rig, side: Side) -> Option<Frame> {
    let at = |i: usize| rig.nodes[i].rest_p;
    let joint = |f: u8| rig.slot(side, Part::Finger(f, 1));
    let hand = rig.slot(side, Part::Hand)?;
    let index = joint(1)?;
    let outer = joint(4).or(joint(3)).or(joint(2))?;
    let across = (at(index) - at(outer)).try_normalize()?;
    let along = (at(joint(2).unwrap_or(index)) - at(hand)).try_normalize()?;
    let palm = (along.cross(across) * if side == Side::Left { 1.0 } else { -1.0 }).try_normalize()?;
    Some(Frame { hand, across, along, palm })
}

struct Hinge {
    node: usize,
    finger: usize,
    k: usize,
    radians: f64,
    fan: f64,
    dir: DVec3,
    axis: DVec3,
    toward: DVec3,
}

fn hinges(rig: &Rig, side: Side) -> Vec<Hinge> {
    let Some(Frame { across, along, palm, .. }) = frame(rig, side) else { return vec![] };
    let at = |i: usize| rig.nodes[i].rest_p;
    let mut out = Vec::new();
    for finger in 0..5 {
        let joints: Vec<usize> = (1..=3).filter_map(|k| rig.slot(side, Part::Finger(finger as u8, k))).collect();
        for (k, &i) in joints.iter().enumerate() {
            let dir = match (joints.get(k + 1), k.checked_sub(1)) {
                (Some(next), _) => at(*next) - at(i),
                (None, Some(b)) => at(i) - at(joints[b]),
                _ => along,
            }
            .normalize_or(along);
            let close = if finger == 0 { palm * 0.6 - across } else { palm };
            let Some(axis) = dir.cross(close).try_normalize() else { continue };
            let toward = axis.cross(dir);
            // Leaning turns a finger away from the middle one: to the thumb's side for these three.
            let outward = if finger >= 3 { -1.0 } else { 1.0 };
            let sign = if axis.dot(across) * outward < 0.0 { -1.0 } else { 1.0 };
            let own = rig.nodes[i].rest_q.inverse();
            out.push(Hinge {
                node: i,
                finger,
                k,
                radians: if finger == 0 { THUMB_BEND[k] } else { BEND[k] }.to_radians(),
                fan: (-sign * SPREAD[finger]).to_radians(),
                dir: own * dir,
                axis: own * axis,
                toward: own * toward,
            });
        }
    }
    out
}

/// The local turns that give the fingers this shape.
pub fn pose_hand(rig: &Rig, side: Side, shape: &Shape) -> Vec<(usize, DQuat)> {
    hinges(rig, side)
        .into_iter()
        .filter_map(|j| {
            let f = shape[j.finger]?;
            let mut q = rig.nodes[j.node].rest.q;
            if j.k == 0 && f.spread != 0.0 {
                q *= DQuat::from_axis_angle(j.toward.normalize(), f.spread * j.fan);
            }
            Some((j.node, (q * DQuat::from_axis_angle(j.axis.normalize(), f.bend[j.k] * j.radians)).normalize()))
        })
        .collect()
}

/// The shape a hand has in a pose.
pub fn read_hand(rig: &Rig, pose: &Pose, side: Side) -> [Finger; 5] {
    let mut out = [Finger::default(); 5];
    let tidy = |x: f64| (x * 1000.0).round() / 1000.0 + 0.0;
    for j in hinges(rig, side) {
        let v = rig.nodes[j.node].rest.q.inverse() * pose.local[j.node].q * j.dir;
        let (d, a, t) = (v.dot(j.dir), v.dot(j.axis), v.dot(j.toward));
        let s = if d < 0.0 { -1.0 } else { 1.0 };
        out[j.finger].bend[j.k] = tidy(t.atan2(s * d.hypot(a)) / j.radians);
        // Pointing straight at the palm, a finger leans no way at all.
        if j.k == 0 && d.hypot(a) > 0.05 {
            out[j.finger].spread = tidy((-a * s).atan2(d * s) / j.fan);
        }
    }
    out
}

/// The turn that takes one pair of directions to another. The first of each pair wins when they
/// don't fit.
pub fn frame_turn(a: DVec3, b: DVec3, to_a: DVec3, to_b: DVec3) -> Option<DQuat> {
    let axis = to_a.try_normalize()?;
    let first = DQuat::from_rotation_arc(a.try_normalize()?, axis);
    let (now, want) = ((first * b).reject_from_normalized(axis), to_b.reject_from_normalized(axis));
    if now.length() < 1e-6 || want.length() < 1e-6 * to_b.length().max(1e-9) {
        return None;
    }
    Some(DQuat::from_axis_angle(axis, now.cross(want).dot(axis).atan2(now.dot(want))) * first)
}

/// How a hand is turned in the scene when its fingers point one way and its palm faces another.
pub fn aim_hand(rig: &Rig, side: Side, points: DVec3, palm: DVec3) -> Option<DQuat> {
    let f = frame(rig, side)?;
    Some(frame_turn(f.along, f.palm, points, palm)? * rig.nodes[f.hand].rest_q)
}
