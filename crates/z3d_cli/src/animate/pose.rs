//! Posing a rig: a clip's keys, then its pins, and arms and legs that reach. (From Neko
//! Animator, MIT: see NOTICE.md.)

use glam::{DMat3, DMat4, DQuat, DVec3};

use super::clip::{Channel, Clip, Id, Pin};
use super::rig::{Limb, Rig};
use super::scene::Trs;

/// The model as it stands now.
#[derive(Clone)]
pub struct Pose {
    pub local: Vec<Trs>,
    pub world: Vec<DMat4>,
    turn: Vec<DQuat>,
    /// Each face shape's weight.
    pub shapes: Vec<f64>,
}

pub fn vec(v: &[f64]) -> DVec3 {
    DVec3::new(v[0], v[1], v[2])
}

pub fn quat(v: &[f64]) -> DQuat {
    let q = DQuat::from_xyzw(v[0], v[1], v[2], v[3]);
    if q.length_squared() > 1e-12 { q.normalize() } else { DQuat::IDENTITY }
}

/// `b`, or its negative (the same turn) when that's nearer to `a`: `slerp` then goes the short way.
pub fn slerp(a: DQuat, b: DQuat, w: f64) -> DQuat {
    a.slerp(if a.dot(b) < 0.0 { -b } else { b }, w).normalize()
}

pub fn channel_of(t: &Trs, c: Channel) -> Vec<f64> {
    match c {
        Channel::Q => t.q.to_array().to_vec(),
        Channel::P => t.p.to_array().to_vec(),
        _ => t.s.to_array().to_vec(),
    }
}

impl Rig {
    /// A track's value when nothing is keyed.
    pub fn rest_value(&self, id: &Id) -> Option<Vec<f64>> {
        if id.channel == Channel::W {
            return self.shapes.iter().find(|s| s.name == id.node).map(|s| vec![s.rest]);
        }
        self.by_key.get(&id.node).map(|i| channel_of(&self.nodes[*i].rest, id.channel))
    }

    pub fn id(&self, i: usize, c: Channel) -> Id {
        Id::new(&self.nodes[i].key, c)
    }
}

impl Pose {
    pub fn rest(rig: &Rig) -> Pose {
        let mut pose = Pose {
            local: rig.nodes.iter().map(|n| n.rest).collect(),
            world: vec![DMat4::IDENTITY; rig.nodes.len()],
            turn: vec![DQuat::IDENTITY; rig.nodes.len()],
            shapes: rig.shapes.iter().map(|s| s.rest).collect(),
        };
        pose.update_all(rig);
        pose
    }

    fn place(&mut self, rig: &Rig, i: usize) {
        let (m, q) = rig.nodes[i].parent.map_or((DMat4::IDENTITY, DQuat::IDENTITY), |p| (self.world[p], self.turn[p]));
        self.world[i] = m * self.local[i].matrix();
        self.turn[i] = (q * self.local[i].q).normalize();
    }

    pub fn update_all(&mut self, rig: &Rig) {
        for i in 0..self.local.len() {
            self.place(rig, i);
        }
    }

    /// Carries a change of node `i` on to everything under it.
    pub fn update(&mut self, rig: &Rig, i: usize) {
        for k in i..rig.nodes[i].end {
            self.place(rig, k);
        }
    }

    pub fn at(&self, i: usize) -> DVec3 {
        self.world[i].w_axis.truncate()
    }

    pub fn rot(&self, i: usize) -> DQuat {
        self.turn[i]
    }

    fn above(&self, rig: &Rig, i: usize) -> (DMat4, DQuat) {
        rig.nodes[i].parent.map_or((DMat4::IDENTITY, DQuat::IDENTITY), |p| (self.world[p], self.turn[p]))
    }

    /// A place in the scene, as node `i`'s own `p` would say it.
    pub fn to_local(&self, rig: &Rig, i: usize, p: DVec3) -> DVec3 {
        self.above(rig, i).0.inverse().transform_point3(p)
    }

    pub fn to_local_rot(&self, rig: &Rig, i: usize, q: DQuat) -> DQuat {
        (self.above(rig, i).1.inverse() * q).normalize()
    }

    pub fn set_rot(&mut self, rig: &Rig, i: usize, q: DQuat) {
        self.local[i].q = self.to_local_rot(rig, i, q);
        self.update(rig, i);
    }

    pub fn set_at(&mut self, rig: &Rig, i: usize, p: DVec3) {
        self.local[i].p = self.to_local(rig, i, p);
        self.update(rig, i);
    }

    /// Turns a node about its own joint by a turn in the scene.
    pub fn turn_by(&mut self, rig: &Rig, i: usize, turn: DQuat) {
        self.set_rot(rig, i, turn * self.turn[i]);
    }

    /// The model as a clip shows it at a frame: keys, then pins. Also says which pins are out of reach.
    pub fn of(rig: &Rig, clip: &Clip, frame: f64, limbs: &[Limb]) -> (Pose, Vec<String>) {
        let mut pose = Pose::keyed(rig, clip, frame);
        let mut missed = Vec::new();
        for limb in limbs {
            let held = clip.pins.iter().filter(|p| p.limb == limb.id).map(|p| (p, clip.pin_weight(p, frame))).max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((pin, weight)) = held
                && weight > 0.0
                && !pose.hold(rig, limb, pin, weight)
            {
                missed.push(limb.id.clone());
            }
        }
        (pose, missed)
    }

    /// The same without pins.
    pub fn keyed(rig: &Rig, clip: &Clip, frame: f64) -> Pose {
        let mut pose = Pose::rest(rig);
        for (id, track) in clip.tracks.iter().filter(|(_, t)| !t.is_empty()) {
            let v = super::curve::sample(track, frame, id.turns(), clip.loop_length());
            if id.channel == Channel::W {
                if let Some(k) = rig.shapes.iter().position(|s| s.name == id.node) {
                    pose.shapes[k] = v[0];
                }
            } else if let Some(&i) = rig.by_key.get(&id.node) {
                match id.channel {
                    Channel::Q => pose.local[i].q = quat(&v),
                    Channel::P => pose.local[i].p = vec(&v),
                    _ => pose.local[i].s = vec(&v),
                }
            }
        }
        pose.update_all(rig);
        pose
    }

    fn hold(&mut self, rig: &Rig, limb: &Limb, pin: &Pin, weight: f64) -> bool {
        let at = self.at(limb.end).lerp(vec(&pin.pos), weight);
        let angle = pin.hold_angle.then(|| slerp(self.rot(limb.end), quat(&pin.rot), weight));
        self.reach(rig, limb, at, angle)
    }

    /// Bends a limb so its hand or foot is at a place (and angle). False when that's too far away.
    pub fn reach(&mut self, rig: &Rig, limb: &Limb, at: DVec3, angle: Option<DQuat>) -> bool {
        let hint = self.rot(limb.upper) * limb.hint;
        let (upper, middle, reached) = two_bone(self.at(limb.upper), self.at(limb.middle), self.at(limb.end), at, hint);
        self.turn_by(rig, limb.upper, upper);
        self.turn_by(rig, limb.middle, middle);
        if let Some(q) = angle {
            self.set_rot(rig, limb.end, q);
        }
        reached
    }

    /// Swings the knee or elbow round the line from hip to foot, or shoulder to hand.
    pub fn swivel(&mut self, rig: &Rig, limb: &Limb, angle: f64) {
        let keep = self.rot(limb.end);
        let Some(axis) = (self.at(limb.end) - self.at(limb.upper)).try_normalize() else { return };
        self.turn_by(rig, limb.upper, DQuat::from_axis_angle(axis, angle));
        self.set_rot(rig, limb.end, keep);
    }

    /// Swings the elbow or knee as near as it gets to a direction.
    pub fn bend_toward(&mut self, rig: &Rig, limb: &Limb, toward: DVec3) {
        let [a, b, c] = limb.bones().map(|i| self.at(i));
        let Some(axis) = (c - a).try_normalize() else { return };
        let (now, want) = ((b - a).reject_from_normalized(axis), toward.reject_from_normalized(axis));
        if now.length() > 1e-6 * rig.height && want.length() > 1e-6 * toward.length() {
            self.swivel(rig, limb, now.cross(want).dot(axis).atan2(now.dot(want)));
        }
    }

    /// Flips the pose. `None` trades left and right; `Some(side)` copies the other side onto it.
    /// Says which nodes changed.
    pub fn mirror(&mut self, rig: &Rig, onto: Option<super::names::Side>) -> Vec<usize> {
        let n = rig.left;
        let turns: Vec<DQuat> = (0..rig.nodes.len()).map(|i| self.rot(i) * rig.nodes[i].rest_q.inverse()).collect();
        let is_left = |i: usize| rig.nodes[i].rest_p.dot(n) > rig.nodes[rig.mirror[i]].rest_p.dot(n);
        if onto.is_none()
            && let Some(hips) = rig.hips()
        {
            let (m, _) = self.above(rig, hips);
            let rest = m.transform_point3(rig.nodes[hips].rest.p);
            let away = self.at(hips) - rest;
            self.set_at(rig, hips, rest + away - n * 2.0 * away.dot(n));
        }
        let mut changed = Vec::new();
        for i in rig.bones() {
            let from = rig.mirror[i];
            if let Some(side) = onto
                && (from == i || is_left(i) != (side == super::names::Side::Left))
            {
                continue;
            }
            self.set_rot(rig, i, mirrored(turns[from], n) * rig.nodes[i].rest_q);
            changed.push(i);
        }
        changed
    }
}

/// A turn as seen in a mirror that faces along `n`.
fn mirrored(q: DQuat, n: DVec3) -> DQuat {
    let v = DVec3::new(q.x, q.y, q.z);
    let v = n * (2.0 * v.dot(n)) - v;
    DQuat::from_xyzw(v.x, v.y, v.z, q.w)
}

fn basis(dir: DVec3, normal: DVec3) -> DQuat {
    let x = dir.normalize();
    let z = normal.reject_from_normalized(x).normalize();
    DQuat::from_mat3(&DMat3::from_cols(x, z.cross(x), z))
}

/// Bends a limb a-b-c so that c lands on `target`: the turns for its upper and middle bone, and
/// whether it reached. The bend keeps the direction the limb already bends in. A nearly straight
/// limb has none, so `hint` (which way this knee or elbow points) takes over smoothly: that's
/// what stops knees from flipping.
fn two_bone(a: DVec3, b: DVec3, c: DVec3, target: DVec3, hint: DVec3) -> (DQuat, DQuat, bool) {
    let (upper, lower) = (a.distance(b), b.distance(c));
    let size = upper + lower;
    if upper < 1e-12 || lower < 1e-12 {
        return (DQuat::IDENTITY, DQuat::IDENTITY, false);
    }
    let wanted = target.distance(a);
    let dist = wanted.clamp((upper - lower).abs() + size * 1e-4, size * 0.99995);
    let line = if c.distance(a) < size * 1e-5 { (b - a).normalize() } else { (c - a).normalize() };
    let aim = if wanted < size * 1e-6 { line } else { (target - a) / wanted };
    let mut pole = (b - a).reject_from_normalized(line) / size;
    let pull = hint.reject_from_normalized(line).normalize_or_zero();
    // 0 when clearly bent, 1 when straight.
    let straight = 1.0 - (pole.length() / 0.06).min(1.0);
    pole += pull * (0.06 * straight * straight + 1e-7);
    let pole = if pole.length() < 1e-9 { line.any_orthonormal_vector() } else { pole.normalize() };
    let new_pole = DQuat::from_rotation_arc(line, aim) * pole;
    let cos = ((upper * upper + dist * dist - lower * lower) / (2.0 * upper * dist)).clamp(-1.0, 1.0);
    let elbow = a + aim * (cos * upper) + new_pole * ((1.0 - cos * cos).sqrt() * upper);
    let end = a + aim * dist;
    let (old_normal, new_normal) = (line.cross(pole), aim.cross(new_pole));
    let turn = |from: DVec3, to: DVec3| basis(to, new_normal) * basis(from, old_normal).inverse();
    let first = turn(b - a, elbow - a);
    let second = turn(c - b, end - elbow);
    // The upper bone already carries the middle one along, so that part comes out again.
    (first, second * first.inverse(), wanted <= size * 1.0005)
}

/// Keys the turns of a limb's three bones as a pose has them.
pub fn key_limb(rig: &Rig, clip: &mut Clip, pose: &Pose, limb: &Limb, frame: i32) {
    for i in limb.bones() {
        clip.write_key(&rig.id(i, Channel::Q), frame, channel_of(&pose.local[i], Channel::Q), Some(channel_of(&rig.nodes[i].rest, Channel::Q)));
    }
}

/// Keys the held pose on the frame where a pin lets go (or takes hold), so the animation carries
/// on from exactly there. Without it the hand would jump as the pin ends.
pub fn anchor_pin(rig: &Rig, clip: &mut Clip, limb: &Limb, pin: &Pin, frame: i32, limbs: &[Limb]) {
    if frame < 0 || frame > clip.length {
        return;
    }
    let mut free = clip.clone();
    free.pins.retain(|p| p.limb != limb.id);
    let (mut pose, _) = Pose::of(rig, &free, frame as f64, limbs);
    pose.hold(rig, limb, pin, 1.0);
    key_limb(rig, clip, &pose, limb, frame);
}
