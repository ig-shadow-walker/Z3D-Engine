//! Poses that show what the weights do. Bad weights can't be seen at rest and hide in most motions: a
//! coat tied to a hand looks right until the arm goes up. So a character is put through these, and
//! through its own animations.
//!
//! Limbs are pointed somewhere, not turned by so many degrees, so characters made in a T, in an A
//! or with their arms down all come to the same poses.

use glam::{DQuat, DVec3};

use super::joints::Joints;
use super::names::{Part, SIDES, Side};
use super::pose::Pose;
use super::rig::Rig;
use super::work::Work;

pub struct Stance {
    /// `arms up`, or a clip's name with its frame.
    pub name: String,
    pub frame: Option<i32>,
    pub pose: Pose,
}

fn aim(pose: &mut Pose, joints: &Joints, bone: Option<usize>, to: [f64; 3]) {
    let rig = joints.rig;
    let Some((bone, next)) = bone.and_then(|b| Some((b, joints.next(b)?))) else { return };
    let (Some(from), Some(to)) = ((rig.nodes[next].rest_p - rig.nodes[bone].rest_p).try_normalize(), rig.direction(to).try_normalize()) else { return };
    pose.set_rot(rig, bone, DQuat::from_rotation_arc(from, to) * rig.nodes[bone].rest_q);
}

fn turn(pose: &mut Pose, rig: &Rig, bone: Option<usize>, axis: DVec3, degrees: f64) {
    if let Some(b) = bone {
        pose.turn_by(rig, b, DQuat::from_axis_angle(axis, degrees.to_radians()));
    }
}

/// The test poses. A body that isn't a person's has its joints turned one by one.
pub fn tests(joints: &Joints) -> Vec<Stance> {
    let rig = joints.rig;
    let sided = |f: &mut dyn FnMut(Side, f64)| SIDES.into_iter().for_each(|s| f(s, if s == Side::Left { 1.0 } else { -1.0 }));
    let has = |a: Part, b: Part| SIDES.iter().any(|s| rig.slot(*s, a).is_some() && rig.slot(*s, b).is_some());
    let spine = rig.spine();
    let each = 1.0 / spine.len().max(1) as f64;
    let head = rig.slot(Side::Center, Part::Head);
    let mut out = Vec::new();
    let mut add = |name: &str, f: &dyn Fn(&mut Pose)| {
        let mut pose = Pose::rest(rig);
        f(&mut pose);
        out.push(Stance { name: name.into(), frame: None, pose });
    };
    let arms = |pose: &mut Pose, upper: [f64; 3], lower: [f64; 3]| {
        sided(&mut |side, s| aim(pose, joints, rig.slot(side, Part::UpperArm), [upper[0] * s, upper[1], upper[2]]));
        sided(&mut |side, s| aim(pose, joints, rig.slot(side, Part::LowerArm), [lower[0] * s, lower[1], lower[2]]));
    };
    if has(Part::UpperArm, Part::LowerArm) {
        add("arms down", &|p| arms(p, [0.28, -1.0, 0.0], [0.12, -1.0, 0.15]));
        add("arms up", &|p| {
            // The shoulders go some of the way along, as a person's do.
            sided(&mut |side, s| turn(p, rig, rig.slot(side, Part::Shoulder), rig.forward, 18.0 * s));
            arms(p, [0.75, 0.8, 0.0], [0.35, 1.0, 0.0]);
        });
        add("arms forward", &|p| arms(p, [0.25, -0.25, 1.0], [-0.1, 0.75, 0.75]));
    }
    if has(Part::UpperLeg, Part::LowerLeg) {
        add("squat", &|p| {
            sided(&mut |side, s| aim(p, joints, rig.slot(side, Part::UpperLeg), [0.3 * s, -0.35, 1.0]));
            sided(&mut |side, s| aim(p, joints, rig.slot(side, Part::LowerLeg), [0.05 * s, -1.0, -0.4]));
            spine.iter().for_each(|b| turn(p, rig, Some(*b), rig.left, 20.0 * each));
        });
        add("stride", &|p| {
            for (side, part, to) in [(Side::Left, Part::UpperLeg, [0.05, -1.0, 0.75]), (Side::Left, Part::LowerLeg, [0.0, -1.0, 0.1]), (Side::Right, Part::UpperLeg, [-0.05, -1.0, -0.4]), (Side::Right, Part::LowerLeg, [0.0, -0.8, -0.8])] {
                aim(p, joints, rig.slot(side, part), to);
            }
        });
    }
    if !spine.is_empty() {
        add("twist", &|p| {
            spine.iter().for_each(|b| turn(p, rig, Some(*b), DVec3::Y, 40.0 * each));
            turn(p, rig, head, DVec3::Y, 30.0);
        });
        add("bow", &|p| {
            spine.iter().for_each(|b| turn(p, rig, Some(*b), rig.left, 45.0 * each));
            turn(p, rig, head, rig.left, 15.0);
        });
    }
    if !out.is_empty() {
        return out;
    }
    let turned: Vec<(usize, usize)> = joints.list.iter().filter_map(|b| Some((*b, joints.next(*b)?))).take(24).collect();
    for (bone, next) in turned {
        let Some(along) = (rig.nodes[next].rest_p - rig.nodes[bone].rest_p).try_normalize() else { continue };
        // About what's square to the bone and most level, so a leg swings and a tail wags.
        let axis = along.cross(if along.y.abs() > 0.7 { rig.forward } else { DVec3::Y }).normalize();
        let mut pose = Pose::rest(rig);
        turn(&mut pose, rig, Some(bone), axis, 28.0);
        out.push(Stance { name: format!("{} turned", joints.name(bone)), frame: None, pose });
    }
    out
}

/// Moments of one clip, evenly spread.
pub fn moments(work: &Work, clip: &super::clip::Clip, most: usize) -> Vec<Stance> {
    let count = (clip.length as usize + 1).min(most.max(1));
    let mut frames: Vec<i32> = (0..count).map(|k| (k as f64 * clip.length as f64 / (count - 1).max(1) as f64).round() as i32).collect();
    frames.dedup();
    frames.into_iter().map(|f| Stance { name: clip.name.clone(), frame: Some(f), pose: work.pose(clip, f as f64) }).collect()
}

/// Everything a character is judged in: the test poses and its animations. A dense model gets fewer
/// moments of each.
pub fn every(work: &Work, joints: &Joints, points: usize) -> Vec<Stance> {
    let mut out = tests(joints);
    let own: Vec<super::clip::Clip>;
    let clips = if work.doc.clips.is_empty() {
        own = work.scene.takes().iter().filter(|t| t.seconds() > 0.0).map(|t| super::retarget::import_take(&work.rig, t)).collect();
        &own
    } else {
        &work.doc.clips
    };
    let room = (30_000_000 / points.max(1)).clamp(60, 400);
    let each = (room / clips.len().max(1)).clamp(4, 24);
    for c in clips.iter().take(room / each) {
        out.extend(moments(work, c, each));
    }
    out
}
