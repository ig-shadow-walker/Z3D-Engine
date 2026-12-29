//! Tools for action: whole-body spins and flips, speed, hit pauses, and building one move out of
//! others. (From Neko Animator, MIT: see NOTICE.md.)

use std::collections::{BTreeMap, BTreeSet};

use glam::{DQuat, DVec3};

use super::clip::{Channel, Clip, Hold, Id, Pin};
use super::curve::{Ease, Key, Track, apart, reduce, same_value, sample};
use super::names::{Part, Side};
use super::pose::{Pose, channel_of, quat, slerp, vec};
use super::rig::{Limb, Rig};

/// 0 before `a`, 1 after `b`, soft between.
pub fn soft(x: f64, a: f64, b: f64) -> f64 {
    if b <= a {
        return if x < a { 0.0 } else { 1.0 };
    }
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// ---------- parts of the body ----------

pub const PARTS: [&str; 7] = ["upper-body", "legs", "left-arm", "right-arm", "left-leg", "right-leg", "head"];

/// Every bone of a part, with the fingers, sleeves and whatever else hangs from it.
pub fn part_bones(rig: &Rig, part: &str) -> Vec<usize> {
    let under = |tops: &[Option<usize>]| -> Vec<usize> { rig.bones().filter(|i| tops.iter().flatten().any(|t| *i >= *t && *i < rig.nodes[*t].end)).collect() };
    let arm = |s| rig.slot(s, Part::Shoulder).or(rig.slot(s, Part::UpperArm));
    let leg = |s| rig.slot(s, Part::UpperLeg);
    match part {
        "left-arm" => under(&[arm(Side::Left)]),
        "right-arm" => under(&[arm(Side::Right)]),
        "left-leg" => under(&[leg(Side::Left)]),
        "right-leg" => under(&[leg(Side::Right)]),
        "legs" => under(&[leg(Side::Left), leg(Side::Right)]),
        "head" => under(&[rig.slot(Side::Center, Part::Neck).or(rig.slot(Side::Center, Part::Head))]),
        _ => {
            // Some rigs hang the spine beside the hips, not under them.
            let legs = under(&[leg(Side::Left), leg(Side::Right)]);
            let tops = [rig.hips(), rig.slot(Side::Center, Part::Spine(1))];
            under(&tops).into_iter().filter(|i| Some(*i) != rig.hips() && !legs.contains(i)).collect()
        }
    }
}

/// The node that carries the whole body: the hips, or whatever is moved instead.
pub fn body_node(rig: &Rig, clip: &Clip) -> usize {
    rig.hips().or_else(|| rig.bones().find(|i| clip.tracks.contains_key(&rig.id(*i, Channel::P)))).or_else(|| rig.bones().next()).unwrap_or(0)
}

/// Bones that make up a pose: the body and whatever the clip moves, or every bone on other rigs.
pub fn body_bones(rig: &Rig, clip: &Clip) -> Vec<usize> {
    let human: BTreeSet<usize> = rig.human.values().copied().collect();
    let mut out = if human.len() >= 10 { human } else { rig.bones().collect() };
    out.extend(rig.bones().filter(|i| clip.tracks.contains_key(&rig.id(*i, Channel::Q)) || clip.tracks.contains_key(&rig.id(*i, Channel::P))));
    out.into_iter().collect()
}

// ---------- rewriting tracks ----------

/// How far a track may drift when keys are thinned out: about half a degree, or a few millimetres.
pub fn tolerance(rig: &Rig, id: &Id) -> f64 {
    match id.channel {
        Channel::Q => 0.009,
        Channel::P => {
            let mut scale = 1.0;
            let mut up = rig.by_key.get(&id.node).and_then(|i| rig.nodes[*i].parent);
            while let Some(p) = up {
                scale *= rig.nodes[p].rest.s.x.abs();
                up = rig.nodes[p].parent;
            }
            rig.height * 0.0015 / scale.max(1e-9)
        }
        _ => 0.01,
    }
}

/// Recorded motion has a key on nearly every frame. Hand-made motion has a few, and keeps a few.
pub fn recorded(t: &[Key]) -> bool {
    t.len() > 8 && t.len() as f64 > (t[t.len() - 1].f - t[0].f) as f64 * 0.5
}

/// Fewer keys, the same motion. Says how many there were and are.
pub fn simplify(rig: &Rig, clip: &mut Clip) -> (usize, usize) {
    let before = clip.key_count();
    for (id, t) in &mut clip.tracks {
        *t = reduce(t, id.turns(), tolerance(rig, id));
    }
    (before, clip.key_count())
}

/// Gives the frames from `a` to `b` new values and leaves the rest of the track alone.
fn rewrite(rig: &Rig, clip: &mut Clip, id: &Id, (a, b): (i32, i32), loose: f64, mut value: impl FnMut(i32, Vec<f64>) -> Vec<f64>) {
    let Some(rest) = rig.rest_value(id) else { return };
    let quat = id.turns();
    let was = clip.tracks.get(id).cloned().unwrap_or_else(|| vec![Key { f: 0, v: rest, e: Ease::Auto }]);
    let looped = clip.loop_length();
    let (first, last) = (a.max(0), b.min(clip.length));
    let (mut from, mut to) = (first, last);
    let few = !recorded(&was);
    // A curve between two keys far apart would bend when one is added, so the whole stretch is redone.
    if few {
        from = was.iter().rfind(|k| k.f <= from).map_or(from, |k| k.f);
        to = was.iter().find(|k| k.f >= to).map_or(to, |k| k.f);
    }
    let keys: Track = (from..=to)
        .map(|f| {
            let now = sample(&was, f as f64, quat, looped);
            Key { f, v: if f >= first && f <= last { value(f, now) } else { now }, e: Ease::Linear }
        })
        .collect();
    let mut out: Track = was.iter().filter(|k| k.f < from).cloned().collect();
    let after: Track = was.into_iter().filter(|k| k.f > to).collect();
    let mut mid = if few { reduce(&keys, quat, tolerance(rig, id) * loose) } else { keys.clone() };
    if mid.len() == 1 && keys.len() > 1 && !(out.is_empty() && after.is_empty()) {
        mid = vec![Key { e: Ease::Auto, ..keys[0].clone() }, Key { e: Ease::Auto, ..keys[keys.len() - 1].clone() }];
    }
    out.extend(mid);
    out.extend(after);
    clip.tracks.insert(id.clone(), out);
}

/// Shows an older frame at each new one.
fn retime(rig: &Rig, clip: &Clip, length: i32, old: impl Fn(f64) -> f64, only: impl Fn(&Id) -> bool) -> BTreeMap<Id, Track> {
    let looped = clip.loop_length();
    clip.tracks
        .iter()
        .map(|(id, t)| {
            if !only(id) {
                return (id.clone(), t.clone());
            }
            if t.len() == 1 {
                return (id.clone(), vec![Key { f: 0, ..t[0].clone() }]);
            }
            let keys: Track = (0..=length).map(|f| Key { f, v: sample(t, old(f as f64).clamp(0.0, clip.length as f64), id.turns(), looped), e: Ease::Linear }).collect();
            (id.clone(), if recorded(t) { keys } else { reduce(&keys, id.turns(), tolerance(rig, id) * 0.5) })
        })
        .collect()
}

/// How far a change on one frame reaches.
#[derive(Clone, Copy, Debug)]
pub struct Spread {
    pub from: i32,
    pub to: i32,
    /// Frames before and after over which it wears off.
    pub fade: i32,
    /// Hold exactly this value, instead of adding the same change to whatever is there.
    pub same: bool,
}

/// Makes a change on one frame count for the frames round it too, on top of the motion there.
pub fn spread_key(rig: &Rig, clip: &mut Clip, id: &Id, frame: i32, value: &[f64], o: Spread) {
    let Some(rest) = rig.rest_value(id) else { return };
    let here = clip.value(id, frame as f64).unwrap_or(rest);
    let turns = id.turns();
    let weight = |f: i32| {
        let (f, from, to, fade) = (f as f64, o.from as f64, o.to as f64, o.fade as f64);
        if fade <= 0.0 { (f >= from && f <= to) as u8 as f64 } else { soft(f, from - fade, from) * (1.0 - soft(f, to, to + fade)) }
    };
    rewrite(rig, clip, id, (o.from - o.fade, o.to + o.fade), 0.5, |f, now| {
        let w = weight(f);
        if !turns {
            return (0..now.len()).map(|k| now[k] + if o.same { value[k] - now[k] } else { value[k] - here[k] } * w).collect();
        }
        let q = quat(&now);
        let to = if o.same { quat(value) } else { q * quat(&here).inverse() * quat(value) };
        slerp(q, to, w).to_array().to_vec()
    });
}

// ---------- moving the whole body ----------

/// A body in the air may drift a centimetre or a degree and a half, for keys that can still be
/// edited by hand.
const BODY_LOOSE: f64 = 3.0;

/// Moves the body in the scene, frame by frame. `change` gets where it is and says where it should be.
fn move_body(rig: &Rig, clip: &mut Clip, a: f64, b: f64, turns: bool, mut change: impl FnMut(f64, DVec3, DQuat) -> (DVec3, DQuat)) {
    let i = body_node(rig, clip);
    let (from, to) = ((a.floor() as i32).max(0), (b.ceil() as i32).min(clip.length));
    let spots: Vec<(Vec<f64>, Vec<f64>)> = (from..=to)
        .map(|f| {
            let pose = Pose::keyed(rig, clip, f as f64);
            let (p, q) = change(f as f64, pose.at(i), pose.rot(i));
            (pose.to_local(rig, i, p).to_array().to_vec(), pose.to_local_rot(rig, i, q).to_array().to_vec())
        })
        .collect();
    rewrite(rig, clip, &rig.id(i, Channel::P), (from, to), BODY_LOOSE, |f, _| spots[(f - from) as usize].0.clone());
    if turns {
        rewrite(rig, clip, &rig.id(i, Channel::Q), (from, to), BODY_LOOSE, |f, _| spots[(f - from) as usize].1.clone());
    }
}

pub const SPINS: [&str; 4] = ["turn", "backflip", "frontflip", "side-flip"];

pub struct Spin {
    pub from: i32,
    pub to: i32,
    pub kind: String,
    /// Whole turns; minus goes the other way. Only `turn` may end part of the way round.
    pub turns: f64,
    /// For `turn`: degrees the body tips over while it goes round, and which way the head goes
    /// (0 ahead, 90 to its left).
    pub lean: f64,
    pub lean_to: f64,
    /// 0 is the same speed throughout, 1 starts and stops softly.
    pub softness: f64,
    /// How much higher the body goes halfway, in the scene's units.
    pub hop: f64,
    /// Where it ends up, as a distance in the scene.
    pub travel: DVec3,
}

/// Turns the whole body over or round, on top of whatever the arms, legs and hips already do.
pub fn spin(rig: &Rig, clip: &mut Clip, o: &Spin) -> Result<(), String> {
    use std::f64::consts::TAU;
    let span = (o.to - o.from) as f64;
    if span < 1.0 {
        return Err("a spin needs at least two frames".into());
    }
    let part = (o.turns - o.turns.round()).abs() > 1e-6;
    if part && o.kind != "turn" {
        return Err("a flip has to go all the way round, or it ends upside down: use a whole number of turns".into());
    }
    let pace = o.turns.abs() * 360.0 / span;
    if pace > 120.0 {
        return Err(format!("that is {pace:.0} degrees every frame, too fast to see which way it goes: use more frames, or a higher fps"));
    }
    if clip.pins.iter().any(|p| p.start < o.to && p.end.unwrap_or(clip.length + 1) > o.from) {
        return Err("a hand or foot is pinned during this spin and would be left behind: unpin it there first".into());
    }
    let about = match o.kind.as_str() {
        "turn" => DVec3::Y,
        "backflip" => -rig.left,
        "frontflip" => rig.left,
        "side-flip" => -rig.forward,
        k => return Err(format!("no spin called \"{k}\": it's one of {}", SPINS.join(", "))),
    };
    let head = DQuat::from_axis_angle(DVec3::Y, o.lean_to.to_radians()) * rig.forward;
    let tilt = DVec3::Y.cross(head).normalize();
    let lean = if o.kind == "turn" { o.lean.to_radians() } else { 0.0 };
    // The body leans in a little before the turn and comes upright a little after it.
    let ramp = (clip.fps as f64 * 0.1).min(span * 0.25);
    let k = o.softness.clamp(0.0, 1.0) / TAU;
    let (from, to) = (o.from as f64, o.to as f64);
    let pivot = Pose::keyed(rig, clip, to).at(body_node(rig, clip));
    let back = if part { DQuat::from_axis_angle(DVec3::Y, TAU * o.turns) } else { DQuat::IDENTITY };
    let end = if part || o.travel.length_squared() > 0.0 { clip.length as f64 } else if lean != 0.0 { to + ramp } else { to };
    move_body(rig, clip, if lean != 0.0 { from - ramp * 0.6 } else { from }, end, true, |f, p, q| {
        let u = ((f - from) / span).clamp(0.0, 1.0);
        let angle = TAU * o.turns * (u - (u * TAU).sin() * k);
        let mut q = if u < 1.0 { DQuat::from_axis_angle(about, angle) } else { back } * q;
        if lean != 0.0 {
            q = DQuat::from_axis_angle(tilt, lean * soft(f, from - ramp * 0.6, from + ramp) * (1.0 - soft(f, to - ramp, to + ramp))) * q;
        }
        let p = if u < 1.0 { p } else { back * (p - pivot) + pivot };
        (p + o.travel * u + DVec3::Y * (o.hop * 4.0 * u * (1.0 - u)), q)
    });
    Ok(())
}

fn flat(v: DVec3) -> DVec3 {
    DVec3::new(v.x, 0.0, v.z)
}

/// Makes the body cover more or less ground between two frames. What comes after moves along.
pub fn scale_travel(rig: &Rig, clip: &mut Clip, from: i32, to: i32, times: f64) {
    let i = body_node(rig, clip);
    let start = flat(Pose::keyed(rig, clip, from as f64).at(i));
    let more = (flat(Pose::keyed(rig, clip, to as f64).at(i)) - start) * (times - 1.0);
    move_body(rig, clip, from as f64, clip.length as f64, false, |f, p, q| (p + if f >= to as f64 { more } else { (flat(p) - start) * (times - 1.0) }, q));
}

/// Takes out the steady travel along the floor and keeps the sway: walking on the spot. False when
/// it doesn't go anywhere.
pub fn in_place(rig: &Rig, clip: &mut Clip) -> bool {
    let i = body_node(rig, clip);
    let at = |f: i32| flat(Pose::keyed(rig, clip, f as f64).at(i));
    let trip = at(clip.length) - at(0);
    if trip.length() < rig.height * 1e-4 {
        return false;
    }
    let length = clip.length as f64;
    // The whole trip comes off, key by key, so few keys stay few.
    let pose = Pose::keyed(rig, clip, 0.0);
    let local = pose.to_local(rig, i, trip) - pose.to_local(rig, i, DVec3::ZERO);
    for k in clip.tracks.get_mut(&rig.id(i, Channel::P)).into_iter().flatten() {
        k.v = (vec(&k.v) - local * (k.f as f64 / length)).to_array().to_vec();
    }
    true
}

fn moved_pins(clip: &Clip, turn: DQuat, place: impl Fn(DVec3) -> DVec3) -> Vec<Pin> {
    clip.pins.iter().map(|p| Pin { pos: place(vec(&p.pos)).to_array(), rot: (turn * quat(&p.rot)).to_array(), ..p.clone() }).collect()
}

/// Turns a whole animation to face another way, path and all, about the spot where it starts.
pub fn turn_all(rig: &Rig, clip: &mut Clip, degrees: f64) {
    let start = Pose::keyed(rig, clip, 0.0).at(body_node(rig, clip));
    let turn = DQuat::from_axis_angle(DVec3::Y, degrees.to_radians());
    place_clip(rig, clip, turn, |p| turn * (p - start) + start);
}

// ---------- time ----------

/// The same motion on a new clock: `old` says which frame to show, `now` where an old one went.
fn reclock(rig: &Rig, clip: &mut Clip, length: i32, old: impl Fn(f64) -> f64, now: impl Fn(i32) -> f64) {
    let at = |f: i32| (now(f).round() as i32).min(length);
    clip.tracks = retime(rig, clip, length, old, |_| true);
    for p in &mut clip.pins {
        let start = at(p.start);
        p.end = p.end.map(|e| at(e).max(start + 1));
        p.start = start;
    }
    clip.length = length;
    clip.map_holds(|f| Some(at(f)));
}

/// Plays a stretch faster or slower. Over `ramp` frames at each end the speed changes gradually.
pub fn change_speed(rig: &Rig, clip: &mut Clip, from: i32, to: i32, speed: f64, ramp: i32) -> Result<(), String> {
    if !(0.05..=20.0).contains(&speed) {
        return Err("the speed has to be between 0.05 and 20".into());
    }
    if to - from < 1 {
        return Err("choose at least two frames".into());
    }
    let (from, to) = (from as f64, to as f64);
    let edge = (ramp as f64).min((to - from) / 2.0);
    let at = |f: f64| {
        if f < from || f > to {
            1.0
        } else if edge > 0.0 {
            speed.powf(soft(f, from, from + edge) * (1.0 - soft(f, to - edge, to)))
        } else {
            speed
        }
    };
    const FINE: usize = 32;
    let mut clock = vec![0.0f64];
    for k in 0..clip.length as usize * FINE {
        clock.push(clock[k] + 1.0 / FINE as f64 / at((k as f64 + 0.5) / FINE as f64));
    }
    let total = clock[clock.len() - 1];
    let length = (total.round() as i32).max(1);
    let fit = total / length as f64;
    let old = |f: f64| {
        let want = f * fit;
        let lo = clock.partition_point(|c| *c <= want).saturating_sub(1).min(clock.len() - 2);
        (lo as f64 + ((want - clock[lo]) / (clock[lo + 1] - clock[lo]).max(1e-9)).clamp(0.0, 1.0)) / FINE as f64
    };
    reclock(rig, clip, length, old, |f| clock[(f as usize * FINE).min(clock.len() - 1)] / fit);
    Ok(())
}

/// Stops everything on one frame for a moment, the way games do when a hit lands.
pub fn hit_pause(rig: &Rig, clip: &mut Clip, frame: i32, frames: i32) {
    let (at, wait) = (frame as f64, frames as f64);
    let length = clip.length + frames;
    reclock(rig, clip, length, |f| if f <= at { f } else { at.max(f - wait) }, |f| if f <= frame { f as f64 } else { (f + frames) as f64 });
}

/// Some bones keep their pose from `from` to `to` while the rest goes on, and have caught up at `caught`.
pub fn keep_still(rig: &Rig, clip: &mut Clip, bones: &[usize], from: i32, to: i32, caught: i32) -> Result<(), String> {
    if to <= from || caught <= to {
        return Err("the end has to come after the start, and catching up after that".into());
    }
    let (from, to, caught) = (from as f64, to as f64, caught as f64);
    // Still, but not frozen: it drifts on a little.
    let drift = from + (to - from) * 0.08;
    let old = |f: f64| {
        if f <= from || f >= caught {
            f
        } else if f < to {
            from + (drift - from) * (f - from) / (to - from)
        } else {
            drift + (caught - drift) * soft(f, to, caught)
        }
    };
    let only: BTreeSet<&str> = bones.iter().map(|i| rig.nodes[*i].key.as_str()).collect();
    clip.tracks = retime(rig, clip, clip.length, old, |id| id.channel != Channel::W && only.contains(id.node.as_str()));
    Ok(())
}

// ---------- building a move out of others ----------

pub struct Borrow {
    pub bones: Vec<usize>,
    /// Frame of this clip where it starts.
    pub at: i32,
    /// Which frames of the other clip.
    pub from: i32,
    pub to: i32,
    /// Frames to blend in and out.
    pub blend: i32,
    /// 1 is entirely the other motion.
    pub strength: f64,
}

/// Some bones do what they do in another animation, for a while. Says the last frame it changed.
pub fn borrow(rig: &Rig, clip: &mut Clip, source: &Clip, o: &Borrow) -> Result<i32, String> {
    let pace = source.fps as f64 / clip.fps as f64;
    let end = clip.length.min(o.at + ((o.to - o.from) as f64 / pace).round() as i32);
    if end - o.at < 1 {
        return Err("there's no room for it there".into());
    }
    let (at, last) = (o.at as f64, end as f64);
    let blend = (o.blend as f64).min((last - at) / 2.0);
    for &i in &o.bones {
        let id = rig.id(i, Channel::Q);
        let other = source.tracks.get(&id);
        if other.is_none() && !clip.tracks.contains_key(&id) {
            continue;
        }
        rewrite(rig, clip, &id, (o.at, end), 0.5, |f, now| {
            let f = f as f64;
            let w = o.strength * if blend > 0.0 { soft(f, at, at + blend) * (1.0 - soft(f, last - blend, last)) } else { 1.0 };
            let q = other.map_or(rig.nodes[i].rest.q, |t| quat(&sample(t, (o.from as f64 + (f - at) * pace).min(o.to as f64), true, source.loop_length())));
            slerp(quat(&now), q, w).to_array().to_vec()
        });
    }
    Ok(end)
}

/// What pinned arms and legs do between two frames, with the pins worked in.
fn held_poses(rig: &Rig, clip: &Clip, from: i32, to: i32, limbs: &[Limb]) -> BTreeMap<Id, Vec<Vec<f64>>> {
    let bones: Vec<usize> = limbs.iter().filter(|l| clip.pins.iter().any(|p| p.limb == l.id && p.start <= to && p.end.is_none_or(|e| e >= from))).flat_map(|l| l.bones()).collect();
    let mut out: BTreeMap<Id, Vec<Vec<f64>>> = bones.iter().map(|i| (rig.id(*i, Channel::Q), vec![])).collect();
    if !bones.is_empty() {
        for f in from..=to {
            let (pose, _) = Pose::of(rig, clip, f as f64, limbs);
            for i in out.keys().map(|id| rig.by_key[&id.node]).collect::<BTreeSet<_>>() {
                out.get_mut(&rig.id(i, Channel::Q)).unwrap().push(channel_of(&pose.local[i], Channel::Q));
            }
        }
    }
    out
}

/// Moves and turns a whole clip as one piece, key by key, so its easing and pins stay as they were.
fn place_clip(rig: &Rig, clip: &mut Clip, turn: DQuat, place: impl Fn(DVec3) -> DVec3) {
    let i = body_node(rig, clip);
    let pins = moved_pins(clip, turn, &place);
    let mut up = rig.nodes[i].parent;
    let mut carried = false;
    while let Some(k) = up {
        carried |= [Channel::P, Channel::Q, Channel::S].iter().any(|c| clip.tracks.contains_key(&rig.id(k, *c)));
        up = rig.nodes[k].parent;
    }
    if carried {
        move_body(rig, clip, 0.0, clip.length as f64, true, |_, p, q| (place(p), turn * q));
    } else {
        let pose = Pose::rest(rig);
        let above = rig.nodes[i].parent;
        let out_of = |p: DVec3| above.map_or(p, |k| pose.world[k].transform_point3(p));
        let turned = above.map_or(DQuat::IDENTITY, |k| pose.rot(k));
        for c in [Channel::P, Channel::Q] {
            let id = rig.id(i, c);
            let track = clip.tracks.entry(id).or_insert_with(|| vec![Key { f: 0, v: channel_of(&rig.nodes[i].rest, c), e: Ease::Auto }]);
            for k in track {
                k.v = if c == Channel::P { pose.to_local(rig, i, place(out_of(vec(&k.v)))).to_array().to_vec() } else { (turned.inverse() * turn * turned * quat(&k.v)).normalize().to_array().to_vec() };
            }
        }
    }
    clip.pins = pins;
}

/// Which way the body faces, as a turn about the vertical from how the model was made.
fn heading(rig: &Rig, pose: &Pose, i: usize) -> f64 {
    let q = pose.rot(i) * rig.nodes[i].rest_q.inverse();
    2.0 * q.y.atan2(q.w)
}

/// Plays `second` after `clip`, from the place where `clip` ends. `blend` frames overlap; `turn`
/// degrees turn the second to its left, and `face` turns it to face where the first ends. Says
/// the frame where the second starts.
pub fn join(rig: &Rig, clip: &mut Clip, second: &Clip, blend: i32, turn: f64, face: bool, limbs: &[Limb]) -> Result<i32, String> {
    let fps = clip.fps.max(second.fps);
    let (mut a, mut b) = (clip.clone(), second.clone());
    let blend = (blend as f64 * fps as f64 / a.fps as f64).round() as i32;
    a.set_fps(fps);
    b.set_fps(fps);
    (a.looping, b.looping) = (false, false);
    let blend = blend.min(a.length - 1).min(b.length - 1).max(1);
    let start = a.length - blend;
    if start < 0 {
        return Err("the first animation is too short to join".into());
    }
    let i = body_node(rig, &a);
    let stand = |c: &Clip, f: i32| {
        let (pose, _) = Pose::of(rig, c, f as f64, limbs);
        (pose.at(i), heading(rig, &pose, i))
    };
    let (end, begin) = (stand(&a, start), stand(&b, 0));
    let turn = DQuat::from_axis_angle(DVec3::Y, turn.to_radians() + if face { end.1 - begin.1 } else { 0.0 });
    place_clip(rig, &mut b, turn, |p| {
        let moved = turn * (p - begin.0);
        DVec3::new(end.0.x + moved.x, begin.0.y + moved.y, end.0.z + moved.z)
    });
    let length = start + b.length;
    // Pins that reach into the blend stop at its edge, and what they held is worked into the keys there.
    let (held_a, held_b) = (held_poses(rig, &a, start, a.length, limbs), held_poses(rig, &b, 0, blend, limbs));
    let mut pins: Vec<Pin> = a.pins.iter().filter(|p| p.start < start).map(|p| Pin { end: Some(p.end.map_or(start, |e| e.min(start))), ..p.clone() }).collect();
    pins.extend(b.pins.iter().filter(|p| p.end.is_none_or(|e| e > blend)).map(|p| Pin { start: p.start.max(blend) + start, end: p.end.map(|e| e + start), ..p.clone() }));

    let ids: BTreeSet<Id> = a.tracks.keys().chain(b.tracks.keys()).chain(held_a.keys()).chain(held_b.keys()).cloned().collect();
    let mut tracks = BTreeMap::new();
    for id in ids {
        let Some(rest) = rig.rest_value(&id) else { continue };
        let none = vec![Key { f: 0, v: rest, e: Ease::Auto }];
        let x = a.tracks.get(&id).unwrap_or(&none).clone();
        let y: Track = b.tracks.get(&id).unwrap_or(&none).iter().map(|k| Key { f: k.f + start, ..k.clone() }).collect();
        let turns = id.turns();
        let show = |f: i32| -> Vec<f64> {
            let w = soft(f as f64, start as f64, a.length as f64);
            let of = |held: &BTreeMap<Id, Vec<Vec<f64>>>, t: &Track, inside: bool| {
                held.get(&id).filter(|_| inside).and_then(|h| h.get((f - start) as usize)).cloned().unwrap_or_else(|| sample(t, f as f64, turns, None))
            };
            if w <= 0.0 {
                return of(&held_a, &x, f >= start);
            }
            let q = of(&held_b, &y, f <= a.length);
            if w >= 1.0 { q } else { super::curve::blend_value(&of(&held_a, &x, f >= start), &q, w, turns) }
        };
        let dense = |from: i32, to: i32| -> Track { (from..=to).map(|f| Key { f, v: show(f), e: Ease::Linear }).collect() };
        let full = recorded(&x) || recorded(&y);
        let limit = tolerance(rig, &id) * BODY_LOOSE;
        // Only the stretch where one turns into the other is new. The rest keeps the keys it had.
        let mut from = x.iter().rfind(|k| k.f <= start).map_or(0, |k| k.f);
        let mut to = y.iter().find(|k| k.f >= a.length).map_or(a.length, |k| k.f);
        let best = loop {
            let mut mid = if full { dense(from, to) } else { reduce(&dense(from, to), turns, limit * 0.5) };
            if mid.len() == 1 {
                mid.push(Key { f: to, ..mid[0].clone() });
            }
            if let Some(last) = y.iter().find(|k| k.f == to) {
                mid.last_mut().unwrap().e = last.e;
            }
            let mut best: Track = x.iter().filter(|k| k.f < from).cloned().collect();
            best.extend(mid);
            best.extend(y.iter().filter(|k| k.f > to).cloned());
            if full || (from == 0 && to == length) {
                break best;
            }
            // New neighbours bend the curves beside them. Where that shows, that stretch is redone too.
            let wrong: Vec<i32> = dense(0, length).iter().filter(|k| apart(&sample(&best, k.f as f64, turns, None), &k.v, turns) > limit).map(|k| k.f).collect();
            if wrong.is_empty() {
                break best;
            }
            let half = (from + to) / 2;
            let (was_from, was_to) = (from, to);
            if wrong.iter().any(|f| *f < half) {
                from = x.iter().rfind(|k| k.f < was_from).map_or(0, |k| k.f);
            }
            if wrong.iter().any(|f| *f >= half) {
                to = y.iter().find(|k| k.f > was_to).map_or(length, |k| k.f);
            }
            if (from, to) == (was_from, was_to) {
                break best;
            }
        };
        // A value that never changes needs a single key.
        let still = best.iter().all(|k| same_value(&k.v, &best[0].v, false) && apart(&k.v, &best[0].v, false) < 1e-7);
        tracks.insert(id, if still { vec![best[0].clone()] } else { best });
    }
    let swap = (start + a.length) / 2;
    let mut holds: Vec<Hold> = a.holds.into_iter().filter(|h| h.f < swap).collect();
    holds.extend(b.holds.into_iter().map(|h| Hold { f: if h.f == 0 { swap } else { swap.max(h.f + start) }, ..h }));
    *clip = Clip { fps, length, looping: false, tracks, pins, holds, name: a.name, pictures: a.pictures };
    clip.map_holds(Some);
    Ok(start)
}

// ---------- measuring ----------

pub struct Speeds {
    pub fastest: i32,
    /// In scene units per second.
    pub peak: f64,
    /// Stretches at 45% of that or more: where a swing really is a swing.
    pub fast: Vec<(i32, i32)>,
    pub highest: i32,
    pub lowest: i32,
}

/// How fast a point moves through the scene, from where it is on every frame.
pub fn speeds(path: &[DVec3], fps: i32) -> Speeds {
    let last = path.len() - 1;
    let v: Vec<f64> = (0..path.len())
        .map(|f| {
            let (a, b) = (f.saturating_sub(1), (f + 1).min(last));
            path[b].distance(path[a]) / (b - a).max(1) as f64 * fps as f64
        })
        .collect();
    let top = |score: &dyn Fn(usize) -> f64| (0..path.len()).fold(0, |best, f| if score(f) > score(best) { f } else { best });
    let fastest = top(&|f| v[f]);
    let hit: Vec<i32> = (0..path.len()).filter(|f| v[fastest] > 0.0 && v[*f] >= v[fastest] * 0.45).map(|f| f as i32).collect();
    Speeds { fastest: fastest as i32, peak: v[fastest], fast: spans(&hit), highest: top(&|f| path[f].y) as i32, lowest: top(&|f| -path[f].y) as i32 }
}

/// Frames next to each other, as stretches.
pub fn spans(hit: &[i32]) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = Vec::new();
    for &f in hit {
        match out.last_mut() {
            Some(last) if f - last.1 <= 1 => last.1 = f,
            _ => out.push((f, f)),
        }
    }
    out
}
