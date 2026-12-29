//! Animations from other files: turning a file's take into keys, and playing a motion made for
//! one skeleton on another, whatever its bone names, axes, size and proportions. (From Neko
//! Animator, MIT: see NOTICE.md.)

use std::collections::{BTreeMap, BTreeSet, HashMap};

use glam::{DMat3, DMat4, DQuat, DVec3};

use super::clip::{Channel, Clip, Id};
use super::curve::{Ease, Key, Track};
use super::names::{Part, SIDES, Side, plain};
use super::pose::{Pose, channel_of, slerp};
use super::rig::{LimbKind, Rig, Slot};
use super::scene::{Scene, Take};

/// The frame rate a take was saved with.
pub fn rate(take: &Take) -> i32 {
    let mut steps: Vec<f64> = take.channels.iter().filter(|c| c.times.len() > 2).map(|c| (c.times[c.times.len() - 1] - c.times[0]) as f64 / (c.times.len() - 1) as f64).filter(|s| *s > 0.0).collect();
    steps.sort_by(f64::total_cmp);
    let rate = steps.get(steps.len() / 2).map_or(30.0, |s| 1.0 / s);
    [24, 25, 30, 50, 60, 120].into_iter().find(|r| (rate - *r as f64).abs() < *r as f64 * 0.03).unwrap_or(30)
}

/// A file's take as an editable clip on its own skeleton, at the rate it was made: fast moves
/// lose their shape at 30.
pub fn import_take(rig: &Rig, take: &Take) -> Clip {
    let fps = rate(take);
    let length = ((take.seconds() as f64 * fps as f64).round() as i32).max(1);
    let mut clip = Clip::empty(&take.name, fps, length);
    for c in &take.channels {
        let track = |pick: &dyn Fn(Vec<f64>) -> Vec<f64>| -> Track {
            let last = if c.times.len() == 1 { 0 } else { length };
            (0..=last).map(|f| Key { f, v: pick(c.at(f as f64 / fps as f64)), e: Ease::Linear }).collect()
        };
        let channel = match c.path.as_str() {
            "rotation" => Channel::Q,
            "translation" => Channel::P,
            "scale" => Channel::S,
            _ => {
                for s in &rig.shapes {
                    let Some((_, k)) = s.places.iter().find(|p| p.0 == c.node) else { continue };
                    let t = track(&|v| vec![v.get(*k).copied().unwrap_or(0.0)]);
                    if t.iter().any(|k| (k.v[0] - s.rest).abs() > 1e-5) {
                        clip.tracks.insert(Id::new(&s.name, Channel::W), t);
                    }
                }
                continue;
            }
        };
        let width = if channel == Channel::Q { 4 } else { 3 };
        let t = track(&|v| if v.len() == width { v } else { vec![] });
        if t.iter().any(|k| k.v.len() != width) {
            continue;
        }
        // Files often list every bone; the ones that never leave their resting place are only noise.
        let rest = channel_of(&rig.nodes[c.node].rest, channel);
        if t.iter().any(|k| k.v.iter().zip(&rest).any(|(a, b)| (a - b).abs() > 1e-6)) {
            clip.tracks.insert(rig.id(c.node, channel), t);
        }
    }
    clip
}

// ---------- the resting pose ----------

/// Where every node is when the character simply stands there, arms out.
#[derive(Clone)]
pub struct Rest {
    q: Vec<DQuat>,
    p: Vec<DVec3>,
}

fn loaded(rig: &Rig) -> Rest {
    Rest { q: rig.nodes.iter().map(|n| n.rest_q).collect(), p: rig.nodes.iter().map(|n| n.rest_p).collect() }
}

/// The pose the skin was attached in. Animation files often load in the middle of a move, but
/// still carry this. None when it's measured in another space than the scene.
fn bound(scene: &Scene, rig: &Rig) -> Option<Rest> {
    let mut world: Vec<Option<DMat4>> = vec![None; rig.nodes.len()];
    for skin in &scene.skins {
        for (j, m) in skin.joints.iter().zip(&skin.inverse) {
            world[*j].get_or_insert(m.inverse());
        }
    }
    world.iter().find(|m| m.is_some())?;
    let mut rest = loaded(rig);
    for (i, n) in rig.nodes.iter().enumerate() {
        let m = world[i].or_else(|| Some(world[n.parent?]? * n.rest.matrix())).unwrap_or_else(|| DMat4::from_rotation_translation(n.rest_q, n.rest_p));
        world[i] = Some(m);
        rest.q[i] = m.to_scale_rotation_translation().1.normalize();
        rest.p[i] = m.w_axis.truncate();
    }
    // The skin has to be measured in the scene: legs as long as the bones say, head up.
    let long = |p: &dyn Fn(usize) -> DVec3| Some(p(rig.slot(Side::Left, Part::UpperLeg)?).distance(p(rig.slot(Side::Left, Part::LowerLeg)?)));
    let (a, b) = (long(&|i| rest.p[i])?, long(&|i| rig.nodes[i].rest_p)?);
    let up = facing(rig, &rest)? * DVec3::Y;
    ((a / b - 1.0).abs() < 0.03 && up.y > 0.95).then_some(rest)
}

/// Is this a person simply standing there? Only then can two skeletons be compared. Limbs may be
/// bent a little, because each is lined up by itself, but a pose out of a move has to be told apart.
fn stands(rig: &Rig, rest: &Rest, straight: f64) -> bool {
    let at = |side, part| rig.slot(side, part).map(|i| rest.p[i]);
    let dir = |side, a, b| (at(side, b)? - at(side, a)?).try_normalize();
    let Some(axes) = facing(rig, rest) else { return false };
    let (up, ahead) = (axes * DVec3::Y, axes * DVec3::Z);
    SIDES.into_iter().all(|s| {
        let legs = [dir(s, Part::UpperLeg, Part::LowerLeg), dir(s, Part::LowerLeg, Part::Foot)];
        let arm = (dir(s, Part::UpperArm, Part::LowerArm), dir(s, Part::LowerArm, Part::Hand));
        legs.iter().all(|d| d.is_some_and(|d| d.dot(up) < -0.9))
            && match arm {
                (Some(a), Some(b)) => a.dot(b) > straight && a.dot(ahead).abs() < 0.35 && a.dot(up) < 0.3,
                _ => true,
            }
    })
}

/// A model's resting pose, and whether it's sure to be one.
pub fn find_rest(scene: &Scene, rig: &Rig) -> (Rest, bool) {
    if let Some(skin) = bound(scene, rig)
        && stands(rig, &skin, 0.7)
    {
        return (skin, true);
    }
    let first = loaded(rig);
    let good = stands(rig, &first, 0.93);
    (first, good)
}

/// Takes the resting pose from another model with the same bones.
pub fn borrow_rest(rig: &Rig, other: &Rig, rest: &Rest) -> Option<Rest> {
    let names: HashMap<String, usize> = other.bones().map(|i| (plain(&other.nodes[i].label), i)).collect();
    let find = |i: usize| names.get(&plain(&rig.nodes[i].label)).copied();
    if rig.human.is_empty() || rig.human.values().any(|i| find(*i).is_none()) {
        return None;
    }
    let mut out = loaded(rig);
    for i in 0..rig.nodes.len() {
        if let Some(k) = find(i) {
            (out.q[i], out.p[i]) = (rest.q[k], rest.p[k]);
        }
    }
    Some(out)
}

/// Turns [left, up, forward] into the directions this skeleton was built in.
fn facing(rig: &Rig, rest: &Rest) -> Option<DQuat> {
    let at = |side, part| rig.slot(side, part).map(|i| rest.p[i]);
    let (hips, l, r) = (at(Side::Center, Part::Hips)?, at(Side::Left, Part::UpperLeg)?, at(Side::Right, Part::UpperLeg)?);
    let top = [Part::Head, Part::Neck, Part::Spine(2), Part::Spine(1)].into_iter().find_map(|p| at(Side::Center, p))?;
    let snap = |v: DVec3| -> Option<DVec3> {
        let v = v.try_normalize()?;
        Some([DVec3::X, DVec3::Y, DVec3::Z].into_iter().find(|a| v.dot(*a).abs() > 0.97).map_or(v, |a| a * v.dot(a).signum()))
    };
    let up = snap(top - hips)?;
    let left = (l - r).reject_from_normalized(up);
    if left.length() < 1e-9 {
        return None;
    }
    let left = snap(left)?;
    let left = left.reject_from_normalized(up).normalize();
    Some(DQuat::from_mat3(&DMat3::from_cols(left, up, left.cross(up))))
}

// ---------- the motion ----------

/// Plays a clip made for one skeleton on another. The two may differ in bone names, bone axes,
/// number of spine bones, size, proportions, and in whether they were built with arms out or down.
pub fn retarget(from: &Rig, given: &Clip, a: &Rest, to: &Rig, b: &Rest) -> Result<Clip, String> {
    let axes = facing(from, a).zip(facing(to, b));
    let body = axes.is_some();
    // Bones that aren't part of a body, like tails and hair, go by name.
    let (body_a, body_b): (BTreeSet<usize>, BTreeSet<usize>) = (from.human.values().copied().collect(), to.human.values().copied().collect());
    let by_name: HashMap<String, usize> = from.bones().filter(|i| !(body && body_a.contains(i))).map(|i| (plain(&from.nodes[i].label), i)).collect();
    let has = |i: usize, c| given.tracks.contains_key(&from.id(i, c));
    let named: Vec<(usize, usize)> = to
        .bones()
        .filter(|i| !(body && body_b.contains(i)))
        .filter_map(|i| by_name.get(&plain(&to.nodes[i].label)).map(|k| (i, *k)))
        .filter(|(_, k)| has(*k, Channel::Q) || has(*k, Channel::P))
        .collect();
    let faces: Vec<Id> = to.shapes.iter().map(|s| Id::new(&s.name, Channel::W)).filter(|id| given.tracks.contains_key(id)).collect();
    if !body && named.is_empty() && faces.is_empty() {
        return Err("none of the bones in this animation match this character: it needs hips and legs with usual names, or the same bone names".into());
    }
    let plan = axes.map(|(x, y)| Plan::new(from, a, x, to, b, y));
    let size = to.height / from.height;
    let mut out: BTreeMap<Id, Track> = BTreeMap::new();
    let mut put = |id: Id, f: i32, v: Vec<f64>| out.entry(id).or_default().push(Key { f, v, e: Ease::Linear });
    for f in 0..=given.length {
        let source = Pose::keyed(from, given, f as f64);
        if let Some(plan) = &plan {
            let mut pose = Pose::rest(to);
            plan.pose(from, &source, to, &mut pose);
            for i in plan.jobs.iter().map(|j| j.0) {
                put(to.id(i, Channel::Q), f, channel_of(&pose.local[i], Channel::Q));
            }
            put(to.id(plan.hips, Channel::P), f, channel_of(&pose.local[plan.hips], Channel::P));
        }
        for &(i, k) in &named {
            let (n, s, now) = (&to.nodes[i], &from.nodes[k], &source.local[k]);
            put(to.id(i, Channel::Q), f, (n.rest.q * s.rest.q.inverse() * now.q).normalize().to_array().to_vec());
            if !body && has(k, Channel::P) {
                put(to.id(i, Channel::P), f, ((now.p - s.rest.p) * size + n.rest.p).to_array().to_vec());
            }
        }
    }
    out.retain(|id, keys| {
        let rest = to.rest_value(id).unwrap_or_default();
        keys.iter().any(|k| k.v.iter().zip(&rest).any(|(x, r)| (x - r).abs() > 1e-6 * r.abs().max(1.0)))
    });
    for id in faces {
        let track = given.tracks[&id].clone();
        out.insert(id, track);
    }
    Ok(Clip { tracks: out, pins: vec![], holds: vec![], ..given.clone() })
}

/// How a target bone gets its turn: from one source bone, or from between two (spines).
struct Turn {
    low: usize,
    high: usize,
    between: f64,
    /// Turns the target's rest into the source's, then its rest.
    start: DQuat,
}

struct Plan {
    hips: usize,
    hips_from: usize,
    /// Target bones, parents first.
    jobs: Vec<(usize, Turn)>,
    across: DQuat,
    rest_from: Vec<DQuat>,
    scale: f64,
    lift: f64,
    floor_from: DVec3,
    floor_to: DVec3,
    /// Target limb number and source foot.
    feet: Vec<(usize, usize)>,
    /// Target limb numbers and source hands, left then right, with the arms' lengths.
    hands: Option<([usize; 2], [usize; 2], f64, f64)>,
}

impl Plan {
    fn new(from: &Rig, a: &Rest, axes_a: DQuat, to: &Rig, b: &Rest, axes_b: DQuat) -> Plan {
        // From the source's directions into the character's.
        let across = axes_b * axes_a.inverse();
        let point_a = |(side, part): Slot| from.slot(side, part).map(|i| across * a.p[i]);
        let point_b = |(side, part): Slot| to.slot(side, part).map(|i| b.p[i]);
        type Points<'a> = &'a dyn Fn(Slot) -> Option<DVec3>;
        let line = |at: Points, x: Slot, y: Slot| (at(y)? - at(x)?).try_normalize();

        // One skeleton may be built with its arms out and the other with its arms down. This is
        // the turn from the character's resting limb to the source's, so both start out alike.
        let mut fix: BTreeMap<Slot, DQuat> = BTreeMap::new();
        let straighten = |slot: Slot, next: Slot, first: DQuat| match (line(&point_b, slot, next), line(&point_a, slot, next)) {
            (Some(x), Some(y)) => DQuat::from_rotation_arc((first * x).normalize(), y) * first,
            _ => first,
        };
        for s in SIDES {
            for (x, y) in [(Part::UpperLeg, Part::LowerLeg), (Part::LowerLeg, Part::Foot), (Part::UpperArm, Part::LowerArm), (Part::LowerArm, Part::Hand)] {
                fix.insert((s, x), straighten((s, x), (s, y), DQuat::IDENTITY));
            }
            let knuckle = |f| (s, Part::Finger(f, 1));
            let palm = |at: Points| -> Option<DQuat> {
                let along = line(at, (s, Part::Hand), knuckle(2))?;
                let side = line(at, knuckle(4), knuckle(1)).or_else(|| line(at, knuckle(3), knuckle(1)))?;
                let z = along.cross(side).try_normalize()?;
                Some(DQuat::from_mat3(&DMat3::from_cols(along, z.cross(along), z)))
            };
            let hand = match (palm(&point_b), palm(&point_a)) {
                (Some(x), Some(y)) => y * x.inverse(),
                _ => fix[&(s, Part::LowerArm)],
            };
            fix.insert((s, Part::Hand), hand);
            for finger in 0..5 {
                let mut before = hand;
                for k in 1..=4 {
                    let (slot, next) = ((s, Part::Finger(finger, k)), (s, Part::Finger(finger, k + 1)));
                    if !to.human.contains_key(&slot) {
                        break;
                    }
                    if to.human.contains_key(&next) && from.human.contains_key(&next) {
                        before = straighten(slot, next, hand);
                    }
                    fix.insert(slot, before);
                }
            }
        }

        let (hips_from, hips) = (from.hips().unwrap(), to.hips().unwrap());
        let (spine_a, spine_b) = (from.spine(), to.spine());
        let mut jobs: Vec<(usize, Turn)> = Vec::new();
        for (slot, &i) in &to.human {
            if let Some(k) = spine_b.iter().position(|s| *s == i) {
                if spine_a.is_empty() {
                    continue;
                }
                // The bend is spread over however many spine bones there are.
                let chain: Vec<usize> = std::iter::once(hips_from).chain(spine_a.iter().copied()).collect();
                let x = (k + 1) as f64 / spine_b.len() as f64 * spine_a.len() as f64;
                let low = (x + 1e-9).floor();
                jobs.push((i, Turn { low: chain[low as usize], high: chain[(x - 1e-9).ceil() as usize], between: (x - low).max(0.0), start: b.q[i] }));
            } else if let Some(j) = from.human.get(slot) {
                jobs.push((i, Turn { low: *j, high: *j, between: 0.0, start: fix.get(slot).copied().unwrap_or(DQuat::IDENTITY) * b.q[i] }));
            }
        }
        // Nodes are numbered parents first.
        jobs.sort_by_key(|j| j.0);

        // Everything along the floor and up is scaled by the length of the legs, so feet that
        // stand still keep standing still.
        let base = |at: Points| -> (DVec3, f64, f64) {
            let both = |part| Some((at((Side::Left, part))? + at((Side::Right, part))?) * 0.5);
            let h = at((Side::Center, Part::Hips)).unwrap();
            let top = both(Part::UpperLeg).unwrap_or(h);
            // Along the bones, because without a standing pose to go by the legs may be folded.
            let long = |s| Some(at((s, Part::UpperLeg))?.distance(at((s, Part::LowerLeg))?) + at((s, Part::LowerLeg))?.distance(at((s, Part::Foot))?));
            let leg = (long(Side::Left).unwrap_or(0.0) + long(Side::Right).unwrap_or(0.0)) / 2.0;
            let leg = if leg > 0.0 { leg } else { top.y };
            let foot = |s| at((s, Part::Foot)).map(|p| p.y);
            match foot(Side::Left).zip(foot(Side::Right)) {
                // How high the hips are when this body stands on straight legs.
                Some((l, r)) => (DVec3::new(h.x, l.min(r), h.z), leg, leg + h.y - top.y),
                None => (DVec3::new(h.x, 0.0, h.z), leg, h.y),
            }
        };
        let ((floor_from, leg_a, tall_a), (floor_to, leg_b, tall_b)) = (base(&point_a), base(&point_b));
        let scale = if leg_a > 1e-9 && leg_b > 1e-9 { leg_b / leg_a } else { to.height / from.height };
        let limb = |kind, side| to.limbs.iter().position(|l| l.kind == kind && l.side == side);
        let arm = |at: Points| Some(at((Side::Left, Part::UpperArm))?.distance(at((Side::Left, Part::LowerArm))?) + at((Side::Left, Part::LowerArm))?.distance(at((Side::Left, Part::Hand))?));
        let hands = (|| {
            let limbs = [limb(LimbKind::Arm, Side::Left)?, limb(LimbKind::Arm, Side::Right)?];
            let sources = [from.slot(Side::Left, Part::Hand)?, from.slot(Side::Right, Part::Hand)?];
            Some((limbs, sources, arm(&point_a).filter(|a| *a > 1e-9)?, arm(&point_b)?))
        })();
        Plan {
            hips,
            hips_from,
            jobs,
            across,
            rest_from: a.q.clone(),
            scale,
            lift: tall_b - tall_a * scale,
            floor_from,
            floor_to,
            feet: SIDES.into_iter().filter_map(|s| Some((limb(LimbKind::Leg, s)?, from.slot(s, Part::Foot)?))).collect(),
            hands,
        }
    }

    /// Puts the character in the pose the source is in.
    fn pose(&self, _from: &Rig, source: &Pose, to: &Rig, pose: &mut Pose) {
        let place = |i: usize| (self.across * source.at(i) - self.floor_from) * self.scale + self.floor_to;
        pose.set_at(to, self.hips, place(self.hips_from) + DVec3::Y * self.lift);
        // How far a source bone has turned from its resting pose, in the character's directions.
        let turned = |i: usize| (self.across * source.rot(i) * self.rest_from[i].inverse() * self.across.inverse()).normalize();
        for (i, t) in &self.jobs {
            let turn = if t.low == t.high { turned(t.low) } else { slerp(turned(t.low), turned(t.high), t.between) };
            pose.set_rot(to, *i, turn * t.start);
        }
        for &(l, i) in &self.feet {
            let limb = &to.limbs[l];
            let angle = pose.rot(limb.end);
            pose.reach(to, limb, place(i), Some(angle));
        }
        // Two hands on one handle stay together even when the shoulders are wider or the arms shorter.
        if let Some(([left, right], [i, j], arm_a, arm_b)) = self.hands {
            let apart = self.across * (source.at(i) - source.at(j));
            let near = ((0.8 - apart.length() / arm_a) / 0.35).clamp(0.0, 1.0);
            if near > 0.0 {
                let (left, right) = (&to.limbs[left], &to.limbs[right]);
                let goal = pose.at(right.end) + apart * (arm_b / arm_a);
                let at = pose.at(left.end).lerp(goal, near * near * (3.0 - 2.0 * near));
                let angle = pose.rot(left.end);
                pose.reach(to, left, at, Some(angle));
            }
        }
    }
}
