//! The 18 body points many image tools speak (OpenPose): read off the character, and turned back
//! into a pose. (From Neko Animator, MIT: see NOTICE.md.)

use std::collections::BTreeMap;

use glam::{DQuat, DVec3};
use serde_json::Value;

use super::clip::Fit;
use super::hands::{Finger, aim_hand, frame_turn, pose_hand};
use super::names::{Part, SIDES, Side};
use super::pose::{Pose, slerp};
use super::rig::{Limb, Rig};
use super::scene::Scene;

pub const POINTS: [&str; 18] = [
    "nose", "neck", "right_shoulder", "right_elbow", "right_wrist", "left_shoulder", "left_elbow", "left_wrist", "right_hip", "right_knee", "right_ankle", "left_hip", "left_knee", "left_ankle", "right_eye", "left_eye", "right_ear",
    "left_ear",
];

/// Pairs of points joined by a line.
pub const LINES: [(usize, usize); 17] = [(1, 2), (1, 5), (2, 3), (3, 4), (5, 6), (6, 7), (1, 8), (8, 9), (9, 10), (1, 11), (11, 12), (12, 13), (1, 0), (0, 14), (14, 16), (0, 15), (15, 17)];

/// Pixels from the top left, and maybe how far it comes forward: 1 as far towards the viewer as
/// the bone allows, -1 away.
pub type Body = BTreeMap<String, Vec<f64>>;
/// Wrist, then four points along each finger from thumb to little finger.
pub type HandPoints = Vec<Option<[f64; 2]>>;

/// Eyes, ears and nose measured from the head's own mesh, as distances from the head joint at rest.
fn head_marks(scene: &Scene, rig: &Rig) -> Vec<(&'static str, DVec3)> {
    let Some(head) = rig.slot(Side::Center, Part::Head) else { return vec![] };
    let at = rig.nodes[head].rest_p;
    // Side, up and forward of every corner of the mesh that follows the head and nothing else.
    let mut all: Vec<[f64; 3]> = Vec::new();
    for n in &scene.nodes {
        let (Some(mesh), Some(skin)) = (n.mesh, n.skin.and_then(|s| scene.skins.get(s))) else { continue };
        let Some(bone) = skin.joints.iter().position(|j| *j == head) else { continue };
        let m = Pose::rest(rig).world[head] * skin.inverse[bone];
        for s in scene.surfaces(mesh) {
            let step = (s.positions.len() / 60_000).max(1);
            for k in (0..s.positions.len()).step_by(step) {
                let (Some(j), Some(w)) = (s.joints.get(k), s.weights.get(k)) else { break };
                let own: f32 = (0..4).filter(|c| j[*c] as usize == bone).map(|c| w[c]).sum();
                if own >= 0.8 {
                    let v = m.transform_point3(DVec3::from_array(s.positions[k].map(f64::from))) - at;
                    all.push([v.dot(rig.left), v.y, v.dot(rig.forward)]);
                }
            }
        }
    }
    let h = rig.height;
    let (mut side, mut chin, mut top, mut front) = (h * 0.045, 0.0, h * 0.12, h * 0.06);
    if all.len() > 20 {
        let most = |list: &mut dyn Iterator<Item = f64>| list.fold(f64::NEG_INFINITY, f64::max);
        front = most(&mut all.iter().map(|p| p[2]));
        top = most(&mut all.iter().map(|p| p[1]));
        let face = || all.iter().filter(|p| p[2] > front * 0.45);
        chin = -most(&mut face().map(|p| -p[1]));
        side = most(&mut face().map(|p| p[0].abs()));
    }
    let tall = top - chin;
    let mark = |x: f64, y: f64, z: f64| rig.left * x + DVec3::Y * y + rig.forward * z;
    let eye = |s: f64| mark(s * side * 0.48, chin + tall * 0.43, front * 0.88);
    let ear = |s: f64| mark(s * side * 1.04, chin + tall * 0.36, front * 0.1);
    vec![("nose", mark(0.0, chin + tall * 0.27, front)), ("left_eye", eye(1.0)), ("left_ear", ear(1.0)), ("right_eye", eye(-1.0)), ("right_ear", ear(-1.0))]
}

/// The joint a point stands for. Head points have none.
fn joint(rig: &Rig, name: &str) -> Option<usize> {
    let (side, part) = name.split_once('_')?;
    let side = if side == "left" { Side::Left } else { Side::Right };
    let part = match part {
        "shoulder" => Part::UpperArm,
        "elbow" => Part::LowerArm,
        "wrist" => Part::Hand,
        "hip" => Part::UpperLeg,
        "knee" => Part::LowerLeg,
        "ankle" => Part::Foot,
        _ => return None,
    };
    rig.slot(side, part)
}

fn middle(a: Option<DVec3>, b: Option<DVec3>) -> Option<DVec3> {
    Some((a? + b?) * 0.5)
}

/// Where the 18 points are in the scene, in a pose.
pub fn body_marks(scene: &Scene, rig: &Rig, pose: &Pose) -> BTreeMap<String, DVec3> {
    marks_with(&head_marks(scene, rig), rig, pose)
}

fn marks_with(head: &[(&'static str, DVec3)], rig: &Rig, pose: &Pose) -> BTreeMap<String, DVec3> {
    let mut out: BTreeMap<String, DVec3> = POINTS.iter().filter_map(|n| Some((n.to_string(), pose.at(joint(rig, n)?)))).collect();
    if let Some(neck) = middle(out.get("left_shoulder").copied(), out.get("right_shoulder").copied()) {
        out.insert("neck".into(), neck);
    }
    if let Some(i) = rig.slot(Side::Center, Part::Head) {
        let turn = pose.rot(i) * rig.nodes[i].rest_q.inverse();
        out.extend(head.iter().map(|(n, v)| (n.to_string(), turn * *v + pose.at(i))));
    }
    out
}

/// Picture-right and towards-the-viewer, for a viewer this many degrees round to the character's left.
pub fn view_axes(rig: &Rig, view: f64) -> (DVec3, DVec3) {
    let a = view.to_radians();
    let near = rig.forward * a.cos() + rig.left * a.sin();
    (DVec3::Y.cross(near), near)
}

/// Where a place in the scene is in a picture.
pub fn project(rig: &Rig, fit: &Fit, p: DVec3) -> [f64; 2] {
    let (right, _) = view_axes(rig, fit.view);
    [fit.x + p.dot(right) * fit.scale, fit.y - p.y * fit.scale]
}

type Read = (Body, [HandPoints; 2], Option<(f64, f64)>);

/// Reads the usual JSON, with places in pixels or as parts of the picture. On a picture of
/// another size, the points move along with it.
pub fn from_json(text: &str, size: Option<(f64, f64)>) -> Result<Read, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("the pose file isn't JSON: {e}"))?;
    let v = if v.is_array() { v[0].clone() } else { v };
    let person = &v["people"][0];
    let nums = |k: &str| person[k].as_array().into_iter().flatten().filter_map(Value::as_f64).collect::<Vec<f64>>();
    let list = nums("pose_keypoints_2d");
    // The body has 18 points, or 25 when the feet and the middle of the hips are in it too.
    if list.len() != 54 && list.len() != 75 {
        return Err("there's no person with 18 or 25 body points in the pose file".into());
    }
    let canvas = v["canvas_width"].as_f64().zip(v["canvas_height"].as_f64()).filter(|c| c.0 > 0.0 && c.1 > 0.0).or(size);
    let (left, right) = (nums("hand_left_keypoints_2d"), nums("hand_right_keypoints_2d"));
    let parts = [&list, &left, &right].into_iter().all(|l| l.iter().enumerate().all(|(k, v)| k % 3 == 2 || *v <= 1.5));
    let (sx, sy) = match (parts, canvas) {
        (true, None) => return Err("the places in the pose file are parts of a picture, but it doesn't say how big the picture is".into()),
        (true, Some(c)) => c,
        _ => (1.0, 1.0),
    };
    let (gx, gy) = canvas.zip(size).map_or((1.0, 1.0), |(c, s)| (s.0 / c.0, s.1 / c.1));
    let at = |l: &[f64], k: usize| (l[k * 3 + 2] > 0.05).then(|| [l[k * 3] * sx * gx, l[k * 3 + 1] * sy * gy]);
    let mut body = Body::new();
    for (k, name) in POINTS.iter().enumerate() {
        let k = if list.len() == 75 && k >= 8 { k + 1 } else { k };
        if let Some(p) = at(&list, k) {
            body.insert(name.to_string(), p.to_vec());
        }
    }
    let hand = |l: &[f64]| if l.len() == 63 { (0..21).map(|k| at(l, k)).collect() } else { vec![] };
    Ok((body, [hand(&left), hand(&right)], size.or(canvas)))
}

pub struct Solve {
    /// Degrees the viewer stands round to the character's left: 0 in front, 90 at its left.
    pub view: f64,
    /// Degrees the body is turned to its own left. None: worked out from the shoulders.
    pub facing: Option<f64>,
    /// Pixels for each unit of the scene.
    pub scale: Option<f64>,
    /// Where the scene's zero height is in the picture. None: the lower foot stands on the floor.
    pub floor: Option<f64>,
    /// Which part of the picture is the middle of the scene.
    pub centre: Option<f64>,
}

pub struct Solved {
    pub fit: Fit,
    pub facing: f64,
    pub notes: Vec<String>,
    /// How far each point ended up from where it was asked, in pixels.
    pub off: Vec<(String, f64)>,
}

/// Below this part of its length a bone counts as pointing towards or away from the viewer.
const FLAT: f64 = 0.95;

fn with_length(v: DVec3, length: f64) -> DVec3 {
    v.normalize_or_zero() * length
}

/// Puts the model in the pose of these points. A picture has no depth, so each bone's length says
/// how far it must point towards or away from the viewer; which of the two comes from the point's
/// third value, or from what bodies usually do: knees and hands go forward.
pub fn solve(scene: &Scene, rig: &Rig, pose: &mut Pose, body: &Body, hands: &[HandPoints; 2], o: &Solve) -> Result<Solved, String> {
    const UP: DVec3 = DVec3::Y;
    let (right, near) = view_axes(rig, o.view);
    let mut notes: Vec<String> = Vec::new();
    let p = |n: &str| -> Option<[f64; 2]> { body.get(n).map(|v| [v[0], v[1]]) };
    let depth = |n: &str| -> Option<f64> { body.get(n).and_then(|v| v.get(2).copied()) };
    let named = |s: Side, part: &str| format!("{}_{part}", s.name());
    let mid2 = |a: Option<[f64; 2]>, b: Option<[f64; 2]>| match (a, b) {
        (Some(a), Some(b)) => Some([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]),
        (a, b) => a.or(b),
    };
    let (hip_l, hip_r) = (p("left_hip"), p("right_hip"));
    let (sh_l, sh_r) = (p("left_shoulder"), p("right_shoulder"));
    let (Some(chest2), Some(hips2)) = (mid2(sh_l, sh_r).or(p("neck")), mid2(hip_l, hip_r)) else {
        return Err("the shoulders (or neck) and the hips are needed to know how the body stands".into());
    };
    let rest = |n: &str| joint(rig, n).map(|i| rig.nodes[i].rest_p);
    let (Some(hips_at), Some(rest_hips), Some(rest_chest)) = (rig.hips(), middle(rest("left_hip"), rest("right_hip")), middle(rest("left_shoulder"), rest("right_shoulder"))) else {
        return Err("this model has no hips, shoulders and legs that can be found by name".into());
    };
    let length = |a: &str, b: &str| rest(a).zip(rest(b)).map_or(0.0, |(a, b)| a.distance(b));
    let span = |a: Option<[f64; 2]>, b: Option<[f64; 2]>| a.zip(b).map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]));
    let limb_of = |s: Side, tip: &str| rig.limbs.iter().find(|l| l.id == format!("{}-{tip}", s.name()));

    // ---- how big ----
    let torso = rest_hips.distance(rest_chest);
    let scale = o.scale.unwrap_or_else(|| {
        let long = span(Some(chest2), Some(hips2)).unwrap() / torso;
        let leg = SIDES
            .into_iter()
            .filter_map(|s| {
                let (h, k, a) = (named(s, "hip"), named(s, "knee"), named(s, "ankle"));
                limb_of(s, "foot")?;
                Some((span(p(&h), p(&k))? + span(p(&k), p(&a))?, length(&h, &k) + length(&k, &a)))
            })
            .max_by(|a, b| (a.0 / a.1).total_cmp(&(b.0 / b.1)));
        match leg {
            Some((seen, real)) if (0.8..1.25).contains(&(seen / real / long)) => (seen + long * torso) / (real + torso),
            Some((seen, real)) => long.max(seen / real),
            None => long,
        }
    });
    if scale.is_nan() || scale <= 0.0 {
        return Err("these points are all in one place".into());
    }
    // A step in the picture as a step in the scene, with the depth its real length asks for.
    let step = |a: [f64; 2], b: [f64; 2], deep: Option<f64>, real: f64, usual: f64, flat_from: f64| -> DVec3 {
        let flat = right * ((b[0] - a[0]) / scale) + UP * ((a[1] - b[1]) / scale);
        let seen = flat.length();
        let sign = deep.unwrap_or(if seen < real * flat_from { usual } else { 0.0 });
        if sign == 0.0 {
            return if seen > 1e-9 { with_length(flat, real) } else { near * real };
        }
        with_length(flat + near * ((real * real - seen * seen).max(0.0).sqrt() * sign.clamp(-1.0, 1.0)), real)
    };

    // ---- which way the body faces ----
    let nose = p("nose");
    let facing = o.facing.unwrap_or_else(|| {
        let pair = match (sh_l, sh_r, hip_l, hip_r) {
            (Some(l), Some(r), ..) => Some((r, l, length("left_shoulder", "right_shoulder"))),
            (_, _, Some(l), Some(r)) => Some((r, l, length("left_hip", "right_hip"))),
            _ => None,
        };
        let mut turned = 0.0;
        if let Some((a, b, wide)) = pair {
            let across = (b[0] - a[0]) / scale / wide;
            let part = across.abs().min(1.0);
            // Small differences come from how the points were placed, not from a turn.
            let size = if part > 0.8 { 0.0 } else { part.acos() };
            let nose_to = nose.map_or(0.0, |n| n[0] - chest2[0]);
            turned = if across < 0.0 { std::f64::consts::PI - size } else { size } * if nose_to < 0.0 { -1.0 } else { 1.0 };
            if size > 0.0 {
                notes.push(format!(
                    "The shoulders look narrow, so the body was turned {} degrees from the viewer, {}. Give \"facing\" if that's wrong.",
                    turned.to_degrees().round(),
                    if nose.is_some() { "to the side the nose is on" } else { "and the side is a guess" }
                ));
            }
        }
        o.view + turned.to_degrees()
    });
    let level = DQuat::from_axis_angle(UP, facing.to_radians());
    let (left, ahead) = (level * rig.left, level * rig.forward);
    // Forward for the body, as nearer to or further from the viewer.
    let forth = if ahead.dot(near) >= -0.2 { 1.0 } else { -1.0 };
    let tilted = |a: Option<[f64; 2]>, b: Option<[f64; 2]>| {
        let Some((a, b)) = a.zip(b) else { return left };
        let (flat, rise) = ((b[0] - a[0]).abs() / scale, (a[1] - b[1]) / scale);
        (left + UP * (rise / flat.max(torso * 0.35)).clamp(-1.0, 1.0)).normalize()
    };

    // ---- hips and spine ----
    let spine_up = step(hips2, chest2, depth("neck"), torso, forth, 0.85);
    let turn_for = |across: DVec3, up: DVec3| frame_turn(rig.left, UP, across, up).unwrap_or(DQuat::IDENTITY);
    let hip_turn = turn_for(tilted(hip_r, hip_l), UP.lerp(spine_up.normalize(), 0.4));
    let chest_turn = turn_for(tilted(sh_r, sh_l).reject_from_normalized(spine_up.normalize()), spine_up);
    let face = |pose: &mut Pose, i: usize, turn: DQuat| pose.set_rot(rig, i, turn * rig.nodes[i].rest_q);
    let place = |pose: &Pose, n: &str| joint(rig, n).map(|i| pose.at(i));
    let between = |pose: &Pose, part: &str| middle(place(pose, &format!("left_{part}")), place(pose, &format!("right_{part}"))).unwrap();
    face(pose, hips_at, hip_turn);
    let spine = rig.spine();
    for (k, i) in spine.iter().enumerate() {
        face(pose, *i, slerp(hip_turn, chest_turn, (k + 1) as f64 / spine.len() as f64));
    }
    for s in SIDES {
        for part in [Part::Shoulder, Part::UpperArm, Part::LowerArm, Part::Hand, Part::UpperLeg, Part::LowerLeg, Part::Foot, Part::Toes] {
            if let Some(i) = rig.slot(s, part) {
                pose.local[i].q = rig.nodes[i].rest.q;
            }
        }
    }
    pose.update_all(rig);
    if let Some(&first) = spine.first() {
        let pivot = pose.at(first);
        let from = between(pose, "shoulder") - pivot;
        let to = between(pose, "hip") + spine_up - pivot;
        if let (Some(a), Some(b)) = (from.try_normalize(), to.try_normalize()) {
            pose.turn_by(rig, first, DQuat::from_rotation_arc(a, b));
        }
    }

    // Where a knee or elbow goes: where the picture has it, and for a nearly straight limb the
    // way bodies bend.
    let natural = |seen: DVec3, line: DVec3, usual: DVec3| seen.normalize_or_zero().reject_from_normalized(line.normalize_or(UP)) + usual * 0.2;

    // ---- legs, then how high the hips are ----
    struct Leg<'a> {
        s: Side,
        limb: &'a Limb,
        bend: DVec3,
        to: DVec3,
        ankle: [f64; 2],
        sure: bool,
    }
    let centre = o.centre.unwrap_or(hips2[0]);
    let mut legs: Vec<Leg> = Vec::new();
    for s in SIDES {
        let (h, k, a) = (named(s, "hip"), named(s, "knee"), named(s, "ankle"));
        let (Some(limb), Some(ankle)) = (limb_of(s, "foot"), p(&a)) else { continue };
        let hip = p(&h).unwrap_or(hips2);
        let (thigh_long, shin_long) = (length(&h, &k), length(&k, &a));
        let Some(knee) = p(&k) else {
            legs.push(Leg { s, limb, bend: ahead, to: step(hip, ankle, depth(&a), thigh_long + shin_long, forth, 0.0), ankle, sure: false });
            continue;
        };
        let thigh = step(hip, knee, depth(&k), thigh_long, forth, FLAT);
        let shin = step(knee, ankle, depth(&a), shin_long, -forth, FLAT);
        // Small differences in length are guesses. Then the foot belongs under the hip, not
        // wherever they add up to.
        let seen = (span(Some(hip), Some(knee)).unwrap() / thigh_long).min(span(Some(knee), Some(ankle)).unwrap() / shin_long) / scale;
        legs.push(Leg { s, limb, bend: thigh, to: thigh + shin, ankle, sure: depth(&k).is_some() || depth(&a).is_some() || seen < 0.75 });
    }
    let sole = |l: &Limb| rig.nodes[l.end].rest_p.y;
    let hip_at = |pose: &Pose, s: Side| place(pose, &named(s, "hip")).unwrap();
    let hips_y = between(pose, "hip").y;
    let mut high = rest_hips.y;
    if !legs.is_empty() {
        high = legs.iter().map(|l| hips_y - (hip_at(pose, l.s).y + l.to.y) + sole(l.limb)).fold(f64::NEG_INFINITY, f64::max);
        if let Some(floor) = o.floor {
            high = (floor - hips2[1]) / scale;
        }
    }
    let wanted = right * ((hips2[0] - centre) / scale) + UP * high + near * rest_hips.dot(near);
    let moved = pose.at(hips_at) + wanted - between(pose, "hip");
    pose.set_at(rig, hips_at, moved);
    let fit = Fit { view: o.view, scale, x: centre, y: hips2[1] + high * scale };
    let in_scene = |p: [f64; 2], deep: f64| right * ((p[0] - fit.x) / scale) + UP * ((fit.y - p[1]) / scale) + near * deep;
    for l in &legs {
        let hip = hip_at(pose, l.s);
        let mut at = hip + l.to;
        let floor = sole(l.limb);
        let stands = at.y < floor + rig.height * 0.035;
        if stands && !l.sure {
            let under = (rig.nodes[l.limb.end].rest_p - rest(&named(l.s, "hip")).unwrap()).dot(rig.forward);
            at += near * ((hip + ahead * under).dot(near) - at.dot(near));
        }
        // As far to the side as the picture has it, when the leg is long enough.
        let mut exact = in_scene(l.ankle, at.dot(near));
        if stands {
            exact.y = floor;
        }
        if exact.distance(hip) < l.to.length() * 1.0001 + rig.height * 0.004 {
            at = exact;
        }
        if stands {
            at.y = floor;
        }
        pose.reach(rig, l.limb, at, None);
        pose.bend_toward(rig, l.limb, natural(l.bend, l.to, ahead));
        let flat = level * rig.nodes[l.limb.end].rest_q;
        // A foot in the air hangs partly along with the shin.
        let turn = if stands { flat } else { slerp(flat, pose.rot(l.limb.end), ((at.y - floor) / (rig.height * 0.15)).clamp(0.0, 0.7)) };
        pose.set_rot(rig, l.limb.end, turn);
    }

    // ---- arms ----
    for s in SIDES {
        let (sh, el, wr) = (named(s, "shoulder"), named(s, "elbow"), named(s, "wrist"));
        let (Some(limb), Some(shoulder)) = (limb_of(s, "hand"), p(&sh)) else { continue };
        let (elbow, wrist) = (p(&el), p(&wr));
        if elbow.or(wrist).is_none() {
            continue;
        }
        let (a, b) = (length(&sh, &el), length(&el, &wr));
        let from = place(pose, &sh).unwrap();
        // An arm that hangs down is almost never held out to the viewer, so a little too short
        // means nothing.
        let down = |a: [f64; 2], b: [f64; 2]| b[1] - a[1] > (b[0] - a[0]).abs() * 1.4;
        let hangs = elbow.is_some_and(|e| down(shoulder, e) && wrist.is_none_or(|w| down(e, w)));
        let upper = elbow.map_or(-UP * a, |e| step(shoulder, e, depth(&el), a, forth, if hangs { 0.8 } else { FLAT }));
        let mut at = from
            + match (elbow, wrist) {
                (Some(e), Some(w)) => upper + step(e, w, depth(&wr), b, forth, if hangs { 0.85 } else { FLAT }),
                (Some(_), None) => upper + with_length(upper, b),
                (None, w) => {
                    let w = w.unwrap();
                    let real = (a + b).min((span(Some(shoulder), Some(w)).unwrap() / scale).max((a + b) * 0.8));
                    step(shoulder, w, depth(&wr), real, forth, FLAT)
                }
            };
        if let Some(w) = wrist {
            // Exactly where the picture has it, when the arm is long enough: hands that meet should meet.
            let exact = in_scene(w, at.dot(near));
            if exact.distance(from) < (a + b) * 0.998 {
                at = exact;
            }
        }
        if !pose.reach(rig, limb, at, None) {
            notes.push(format!("The {} arm is too short for its wrist.", s.name()));
        }
        if elbow.is_some() {
            pose.bend_toward(rig, limb, natural(upper, at - from, -ahead));
        }
        pose.local[limb.end].q = rig.nodes[limb.end].rest.q;
        pose.update(rig, limb.end);
        shape_hand(rig, pose, s, &hands[(s == Side::Right) as usize], right);
    }

    let heads = head_marks(scene, rig);
    solve_head(rig, pose, &heads, body, right, scale, chest_turn, spine.last().copied().unwrap_or(hips_at), &mut notes);

    let off = marks_with(&heads, rig, pose)
        .into_iter()
        .filter_map(|(n, at)| {
            let (want, got) = (p(&n)?, project(rig, &fit, at));
            Some((n, (got[0] - want[0]).hypot(got[1] - want[1])))
        })
        .collect();
    Ok(Solved { fit, facing, notes, off })
}

/// Turns neck and head until eyes, ears and nose sit the way they do in the picture.
#[allow(clippy::too_many_arguments)]
fn solve_head(rig: &Rig, pose: &mut Pose, heads: &[(&'static str, DVec3)], body: &Body, right: DVec3, scale: f64, chest: DQuat, above: usize, notes: &mut Vec<String>) {
    let Some(head) = rig.slot(Side::Center, Part::Head) else { return };
    let marks: Vec<(DVec3, [f64; 2])> = heads.iter().filter_map(|(n, at)| body.get(*n).map(|p| (*at, [p[0], p[1]]))).collect();
    let mut set = |turn: DQuat| {
        let base = pose.rot(above) * rig.nodes[above].rest_q.inverse();
        if let Some(neck) = rig.slot(Side::Center, Part::Neck) {
            pose.set_rot(rig, neck, slerp(base, turn, 0.4) * rig.nodes[neck].rest_q);
        }
        pose.set_rot(rig, head, turn * rig.nodes[head].rest_q);
    };
    // Upright, unless the picture says more: heads stay level when the body leans.
    let forward = chest * rig.forward;
    let start = DQuat::from_axis_angle(DVec3::Y, forward.dot(rig.left).atan2(forward.dot(rig.forward)));
    if marks.len() < 3 {
        set(start);
        if !marks.is_empty() {
            notes.push("The head stays level: it needs at least three of nose, eyes and ears.".into());
        }
        return;
    }
    let mean = |l: &[[f64; 2]]| [0, 1].map(|c| l.iter().map(|x| x[c]).sum::<f64>() / l.len() as f64);
    let seen: Vec<[f64; 2]> = marks.iter().map(|m| m.1).collect();
    let want = mean(&seen);
    let turn_of = |a: [f64; 3]| start * DQuat::from_axis_angle(DVec3::Y, a[0]) * DQuat::from_axis_angle(rig.left, a[1]) * DQuat::from_axis_angle(rig.forward, a[2]);
    let unit = seen.iter().map(|p| (p[0] - want[0]).hypot(p[1] - want[1])).fold(1e-9, f64::max);
    let cost = |a: [f64; 3]| {
        let turn = turn_of(a);
        let got: Vec<[f64; 2]> = marks.iter().map(|m| turn * m.0).map(|v| [v.dot(right) * scale, -v.y * scale]).collect();
        let c = mean(&got);
        let miss: f64 = got.iter().zip(&seen).map(|(g, p)| ((g[0] - c[0] - p[0] + want[0]).powi(2) + (g[1] - c[1] - p[1] + want[1]).powi(2)) / (unit * unit)).sum();
        miss + 0.02 * a.iter().map(|v| v * v).sum::<f64>()
    };
    let mut best = [0.0; 3];
    for yaw in [-1.0, -0.5, 0.0, 0.5, 1.0] {
        for pitch in [-0.4, 0.0, 0.4] {
            if cost([yaw, pitch, 0.0]) < cost(best) {
                best = [yaw, pitch, 0.0];
            }
        }
    }
    let mut size = 0.3;
    while size > 0.003 {
        let near = (0..6)
            .map(|k| {
                let mut a = best;
                a[k / 2] = (a[k / 2] + if k % 2 == 0 { size } else { -size }).clamp(-1.3, 1.3);
                a
            })
            .min_by(|a, b| cost(*a).total_cmp(&cost(*b)))
            .unwrap();
        if cost(near) < cost(best) {
            best = near;
        } else {
            size /= 2.0;
        }
    }
    set(turn_of(best));
}

/// Turns a hand and closes its fingers the way the 21 points show.
fn shape_hand(rig: &Rig, pose: &mut Pose, side: Side, p: &HandPoints, right: DVec3) {
    let get = |k: usize| p.get(k).copied().flatten();
    let (Some(wrist), Some(index), Some(long), Some(little)) = (get(0), get(5), get(9), get(17)) else { return };
    let go = |a: [f64; 2], b: [f64; 2]| right * (b[0] - a[0]) + DVec3::Y * (a[1] - b[1]);
    let (along, across) = (go(wrist, long), go(little, index));
    let palm = along.cross(across) * if side == Side::Left { 1.0 } else { -1.0 };
    // Seen from the edge, a hand doesn't show which way its palm faces.
    if palm.length() > along.length_squared() * 0.25
        && let (Some(turn), Some(hand)) = (aim_hand(rig, side, along, palm), rig.slot(side, Part::Hand))
    {
        pose.set_rot(rig, hand, turn);
    }
    let shape = std::array::from_fn(|f| {
        let q: Vec<[f64; 2]> = (1..=4).filter_map(|k| get(f * 4 + k)).collect();
        let dist = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        let all: f64 = q.windows(2).map(|w| dist(w[0], w[1])).sum();
        (q.len() == 4 && all > 0.0).then(|| Finger { bend: [((0.97 - dist(q[0], q[3]) / all) / 0.65).clamp(0.0, 1.0); 3], spread: 0.0 })
    });
    for (i, q) in pose_hand(rig, side, &shape) {
        pose.local[i].q = q;
    }
    pose.update_all(rig);
}
