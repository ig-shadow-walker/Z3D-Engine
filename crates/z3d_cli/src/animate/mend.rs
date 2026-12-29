//! Changes to the skin's weights: taking a bone off, giving points to another, evening out, copying
//! one side onto the other, a brush, and weighting a part again. Also the mending that picks
//! among them by itself and keeps only what measures better.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use glam::Vec3;
use serde_json::{Value, json};

use super::joints::{Joints, Region};
use super::judge::{Check, Kind, Trouble, check};
use super::names::is_helper;
use super::{limbs, refine};
use super::skin::{Held, Mix, Near, Skin};
use super::stances::Stance;

/// How far evening out reaches along the surface, as a share of the height.
const SPREAD: f32 = 0.03;
/// Below this score a character moves well enough not to ask about weighing a part again.
const AGAIN: f32 = 20.0;

/// The points an operation is for, each with how much of the change it gets (0 to 1).
pub type Points = BTreeMap<usize, f32>;

/// Which points someone means. Distances are in the scene's units.
#[derive(Clone, Default)]
pub struct Where {
    pub trouble: Option<Trouble>,
    pub part: Option<usize>,
    /// Round a place.
    pub near: Option<(Vec3, f32)>,
    /// 1 for the character's left half, -1 for its right.
    pub side: Option<f32>,
    pub above: Option<f32>,
    pub below: Option<f32>,
}

impl Where {
    pub fn points(&self, skin: &Skin, joints: &Joints) -> Result<Points, String> {
        let rig = joints.rig;
        let share = |v: usize| -> f32 {
            let p = skin.rest[v];
            let high = p.y - rig.floor as f32;
            if self.part.is_some_and(|k| skin.part_of[v] as usize != k)
                || self.side.is_some_and(|s| p.dot(rig.left.as_vec3()) * s <= 0.0)
                || self.above.is_some_and(|y| high < y)
                || self.below.is_some_and(|y| high > y)
            {
                return 0.0;
            }
            // All of it near the middle, less towards the edge.
            self.near.map_or(1.0, |(at, r)| ((1.0 - p.distance(at) / r) / 0.4).clamp(0.0, 1.0))
        };
        let all: Box<dyn Iterator<Item = usize>> = match &self.trouble {
            Some(t) => Box::new(t.points.iter().map(|v| *v as usize)),
            None => Box::new(0..skin.rest.len()),
        };
        let out: Points = all.map(|v| (v, share(v))).filter(|p| p.1 > 0.0).collect();
        if out.is_empty() { Err("no point of the character is there".into()) } else { Ok(out) }
    }
}

/// The points within `reach` along the surface of these ones, less the farther they are.
fn spread_from(skin: &Skin, from: impl Iterator<Item = usize>, reach: f32) -> Points {
    let mut far: HashMap<usize, f32> = from.map(|v| (v, 0.0)).collect();
    let mut ring: Vec<usize> = far.keys().copied().collect();
    ring.sort_unstable();
    while !ring.is_empty() {
        let mut next = BTreeSet::new();
        for v in ring {
            for n in skin.links.of(v).iter().map(|n| *n as usize) {
                let d = far[&v] + skin.rest[v].distance(skin.rest[n]);
                if d <= reach && far.get(&n).is_none_or(|o| d < o - 1e-9) {
                    far.insert(n, d);
                    next.insert(n);
                }
            }
        }
        ring = next.into_iter().collect();
    }
    far.into_iter().map(|(v, d)| (v, (1.0 - d / reach.max(1e-9)).max(0.05))).collect()
}

/// Puts the points on one spot (the two sides of a seam) back together, or it would open.
fn close_seams(skin: &mut Skin, points: impl Iterator<Item = usize>) {
    let firsts: BTreeSet<usize> = points.map(|v| skin.twin[v] as usize).collect();
    for first in firsts {
        let group: Vec<usize> = std::iter::once(first).chain(skin.links.of(first).iter().map(|n| *n as usize).filter(|n| skin.twin[*n] as usize == first)).collect();
        if group.len() < 2 || group.iter().all(|v| skin.held[*v] == skin.held[first]) {
            continue;
        }
        let mut mix = Mix::default();
        group.iter().for_each(|v| mix.add_all(skin.held[*v], 1.0 / group.len() as f32));
        group.iter().for_each(|v| {
            skin.set(*v, mix.clone());
        });
    }
}

/// Evens the weights out with the points around, over about `reach`.
pub fn smooth(skin: &mut Skin, points: &Points, amount: f32, reach: f32) {
    let edges = || points.keys().flat_map(|v| skin.links.of(*v).iter().map(|n| skin.rest[*v].distance(skin.rest[*n as usize])));
    let (count, long) = edges().filter(|d| *d > 0.0).fold((0usize, 0.0), |(n, sum), d| (n + 1, sum + d));
    let step = if count == 0 { reach } else { long / count as f32 };
    let rounds = ((reach / step).powi(2) / 2.0).ceil().clamp(3.0, 40.0) as usize;
    let order: Vec<(usize, f32)> = points.iter().map(|(v, s)| (*v, (s * amount).min(1.0))).collect();
    let place: HashMap<usize, usize> = order.iter().enumerate().map(|(k, p)| (p.0, k)).collect();
    let around: Vec<Vec<(usize, Option<usize>)>> = order.iter().map(|(v, _)| skin.links.of(*v).iter().map(|n| (*n as usize, place.get(&(*n as usize)).copied())).collect()).collect();
    let mix_of = |h: Held| Mix(h.iter().collect());
    let mut now: Vec<Mix> = order.iter().map(|(v, _)| mix_of(skin.held[*v])).collect();
    for _ in 0..rounds {
        now = order
            .iter()
            .enumerate()
            .map(|(k, (_, pull))| {
                let mut mix = now[k].clone();
                if !around[k].is_empty() {
                    mix.0.iter_mut().for_each(|m| m.1 *= 1.0 - pull);
                    let each = pull / around[k].len() as f32;
                    for (n, own) in &around[k] {
                        match own {
                            Some(o) => now[*o].0.iter().for_each(|m| mix.add(m.0, m.1 * each)),
                            None => mix.add_all(skin.held[*n], each),
                        }
                    }
                    mix.0.retain(|m| m.1 > 1e-4);
                }
                mix
            })
            .collect();
    }
    for ((v, _), mix) in order.iter().zip(now) {
        skin.set(*v, mix);
    }
    close_seams(skin, order.iter().map(|p| p.0));
}

/// Every bone that goes with one of these joints: a hand's fingers, an arm's twist bones.
fn with_helpers(skin: &Skin, joints: &Joints, bones: &[usize]) -> BTreeSet<usize> {
    skin.bones().into_iter().filter(|b| bones.contains(b) || bones.contains(&joints.main(*b))).collect()
}

/// The surface round a trouble that the bones still hold: taking them off only where it shows would
/// leave a rim that they pull on. Where it has grown together with the limb itself, it stops at the limb.
fn patch(skin: &Skin, joints: &Joints, t: &Trouble, gone: &BTreeSet<usize>, limb: &[usize]) -> BTreeSet<usize> {
    // Nor off what the limb wears: a sleeve stays on its arm.
    let worn = skin.worn(joints);
    let wears = |v: usize| worn[v].is_some_and(|l| limb.iter().any(|b| joints.region(*b) == joints.region(l)));
    let own = |v: usize| wears(v) || t.fused && limb.iter().any(|b| joints.from_bone(*b, skin.rest[v]) < joints.thick(*b) + 0.012 * joints.height);
    let holds = |v: usize| skin.held[v].iter().any(|(b, _)| gone.contains(&b));
    let mut queue: Vec<usize> = t.points.iter().map(|v| *v as usize).collect();
    let mut seen: BTreeSet<usize> = queue.iter().copied().collect();
    let mut out = BTreeSet::new();
    while let Some(v) = queue.pop() {
        let held = holds(v);
        if held && own(v) {
            continue;
        }
        if held {
            out.insert(v);
        }
        for n in skin.links.of(v).iter().map(|n| *n as usize) {
            if seen.insert(n) && holds(n) {
                queue.push(n);
            }
        }
    }
    out
}

/// Takes bones off points. What's left there shares it out; a point that only they held takes after
/// the points around it. Says how many changed, and how many had nothing else to go to.
fn take(skin: &mut Skin, points: impl Iterator<Item = usize>, gone: &BTreeSet<usize>) -> (Vec<usize>, usize) {
    let without = |h: Held| Mix(h.iter().filter(|(b, _)| !gone.contains(b)).collect());
    let (mut done, mut empty) = (Vec::new(), BTreeSet::new());
    for v in points {
        if !skin.held[v].iter().any(|(b, _)| gone.contains(&b)) {
            continue;
        }
        let kept = without(skin.held[v]);
        if kept.total() > 0.25 {
            skin.set(v, kept);
            done.push(v);
        } else {
            empty.insert(v);
        }
    }
    // In rings from the edge of what is held.
    while !empty.is_empty() {
        let ring: Vec<(usize, Mix)> = empty
            .iter()
            .map(|v| {
                let mut mix = Mix::default();
                skin.links.of(*v).iter().map(|n| *n as usize).filter(|n| !empty.contains(n)).for_each(|n| without(skin.held[n]).0.iter().for_each(|m| mix.add(m.0, m.1)));
                (*v, mix)
            })
            .filter(|(_, m)| m.total() > 1e-4)
            .collect();
        let mut moved = false;
        for (v, mix) in ring {
            if skin.set(v, mix) {
                empty.remove(&v);
                done.push(v);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    (done, empty.len())
}

fn names(joints: &Joints, bones: &[usize]) -> String {
    let mut out: Vec<String> = bones.iter().map(|b| joints.name(*b)).collect();
    out.dedup();
    out.join(", ")
}

pub fn take_off(skin: &mut Skin, joints: &Joints, at: &Where, bones: Option<Vec<usize>>) -> Result<Value, String> {
    let points = at.points(skin, joints)?;
    let limb = bones.or_else(|| at.trouble.as_ref()?.wrong.map(|w| joints.limb(w))).ok_or("say which bones to take off: there's no joint that plainly doesn't belong there")?;
    let gone = with_helpers(skin, joints, &limb);
    let which = match &at.trouble {
        Some(t) => patch(skin, joints, t, &gone, &limb).into_iter().filter(|v| at.part.is_none_or(|p| skin.part_of[*v] as usize == p)).collect(),
        None => points.keys().copied().collect::<BTreeSet<_>>(),
    };
    let (done, stuck) = take(skin, which.into_iter(), &gone);
    if done.is_empty() {
        return Err(if stuck > 0 { format!("nothing but the {} holds that: say what should with weights-give", names(joints, &limb)) } else { format!("the {} doesn't hold anything there", names(joints, &limb)) });
    }
    let round = spread_from(skin, done.iter().copied(), joints.height * 0.02);
    smooth(skin, &round, 0.6, joints.height * SPREAD);
    // Evening out must not bring back what was just taken off.
    take(skin, done.iter().copied(), &gone);
    close_seams(skin, done.iter().copied());
    let mut out = json!({ "taken_off": limb.iter().map(|b| joints.name(*b)).collect::<Vec<_>>(), "points": done.len() });
    if stuck > 0 {
        out["left"] = json!(stuck);
        out["note"] = json!("The points left have nothing else holding them or anything next to them: say what should with weights-give.");
    }
    Ok(out)
}

pub fn give(skin: &mut Skin, joints: &Joints, at: &Where, to: usize, bones: Option<Vec<usize>>, amount: f32) -> Result<Value, String> {
    let from = bones.map(|b| with_helpers(skin, joints, &b));
    let mut done = Vec::new();
    let mut barred = 0;
    for (v, share) in at.points(skin, joints)? {
        if !skin.may(v, to) {
            barred += 1;
            continue;
        }
        let mut mix = Mix(skin.held[v].iter().collect());
        let mut moved = 0.0;
        for m in mix.0.iter_mut().filter(|m| m.0 != to && from.as_ref().is_none_or(|f| f.contains(&m.0))) {
            let part = m.1 * amount * share;
            m.1 -= part;
            moved += part;
        }
        if moved > 1e-4 {
            mix.add(to, moved);
            skin.set(v, mix);
            done.push(v);
        }
    }
    if done.is_empty() {
        return Err(if barred > 0 { format!("that part isn't on the skeleton of the {}", joints.name(to)) } else { "nothing there is held by those bones".into() });
    }
    close_seams(skin, done.iter().copied());
    Ok(json!({ "given_to": joints.name(to), "points": done.len() }))
}

pub fn even(skin: &mut Skin, joints: &Joints, at: &Where, amount: f32, reach: f32) -> Result<Value, String> {
    let points = at.points(skin, joints)?;
    let wide = if at.trouble.is_some() { spread_from(skin, points.into_keys(), reach) } else { points };
    let was = skin.held.clone();
    smooth(skin, &wide, amount, reach);
    let changed = wide.keys().filter(|v| !skin.held[**v].like(was[**v])).count();
    if changed == 0 { Err("the weights there are even already".into()) } else { Ok(json!({ "points": changed })) }
}

pub fn follow(skin: &mut Skin, joints: &Joints, t: &Trouble) -> Result<Value, String> {
    if let (Kind::StaysBehind, Some((limb, _))) = (t.kind, t.between) {
        // With what hangs from the tube: all the surface joined to it that's nearer this limb than
        // anything else.
        let region = joints.region(limb);
        let limb = joints.limb(limb);
        let near = |v: usize| joints.list.iter().filter(|b| joints.region(**b).is_some()).min_by(|a, b| joints.from_bone(**a, skin.rest[v]).total_cmp(&joints.from_bone(**b, skin.rest[v]))).is_some_and(|b| joints.region(*b) == region);
        let mut all: Vec<usize> = t.points.iter().map(|v| *v as usize).collect();
        let mut seen: BTreeSet<usize> = all.iter().copied().collect();
        let mut k = 0;
        while k < all.len() {
            for n in skin.links.of(all[k]).iter().map(|n| *n as usize) {
                if !seen.contains(&n) && near(n) {
                    seen.insert(n);
                    all.push(n);
                }
            }
            k += 1;
        }
        let mut done = Vec::new();
        for v in all {
            let mut mix = Mix::default();
            limb.iter().filter(|b| skin.may(v, **b)).for_each(|b| mix.add(*b, (joints.from_bone(*b, skin.rest[v]) / joints.height + 0.006).powi(-4)));
            if skin.set(v, mix) {
                done.push(v);
            }
        }
        if done.is_empty() {
            return Err("it isn't on the skeleton of that limb".into());
        }
        let round = spread_from(skin, done.iter().copied(), joints.height * SPREAD);
        smooth(skin, &round, 0.6, joints.height * SPREAD);
        return Ok(json!({ "points": done.len() }));
    }
    if t.beside.0.is_empty() {
        return Err("this is for a loose piece that comes away (a buckle, a pocket) or a sleeve that stays behind: give its trouble".into());
    }
    let done = t.points.iter().filter(|v| skin.set(**v as usize, t.beside.clone())).count();
    if done == 0 { Err("it isn't on the skeleton of what it lies on".into()) } else { Ok(json!({ "points": done })) }
}

pub fn mirror(skin: &mut Skin, joints: &Joints, from: f32, part: Option<usize>) -> Result<Value, String> {
    let rig = joints.rig;
    let pairs: Vec<(usize, usize)> = (0..rig.nodes.len()).filter(|i| rig.nodes[*i].bone && rig.mirror[*i] > *i).map(|i| (i, rig.mirror[i])).collect();
    if pairs.is_empty() {
        return Err("this character's bones have no left and right to copy between".into());
    }
    let normal = rig.left.as_vec3() * from;
    let middle = pairs.iter().map(|(a, b)| (joints.at(*a) + joints.at(*b)).dot(normal) * 0.5).sum::<f32>() / pairs.len() as f32;
    let (low, high) = skin.rest.iter().fold((Vec3::MAX, Vec3::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
    let size = (high - low).max_element();
    let (band, reach) = (size * 0.002, size * 0.03);
    let side = |v: usize| skin.rest[v].dot(normal) - middle;
    let good = |v: &usize| side(*v) >= -band;
    let every = Near::new(&skin.rest, (0..skin.rest.len()).filter(good));
    let parts: Vec<usize> = part.map_or_else(|| (0..skin.parts.len()).collect(), |p| vec![p]);
    let (mut next, mut alone) = (Vec::new(), 0);
    for p in parts {
        let own = Near::new(&skin.rest, skin.points_of(p).filter(good));
        for v in skin.points_of(p).filter(|v| !good(v)) {
            let to = skin.rest[v] - normal * 2.0 * side(v);
            let mut near = own.find(to, 4, reach);
            if near.is_empty() {
                near = every.find(to, 4, reach);
            }
            let mut mix = Mix::default();
            for (d, n) in near {
                let share = 1.0 / (d / size + 3e-4).powi(2);
                skin.held[n].iter().for_each(|(b, w)| mix.add(if skin.may(v, rig.mirror[b]) { rig.mirror[b] } else { b }, w * share));
            }
            let total = mix.total();
            if total <= 0.0 {
                alone += 1;
                continue;
            }
            mix.0.iter_mut().for_each(|m| m.1 /= total);
            next.push((v, mix));
        }
    }
    let was = skin.held.clone();
    let touched: Vec<usize> = next.iter().map(|n| n.0).collect();
    next.into_iter().for_each(|(v, m)| {
        skin.set(v, m);
    });
    close_seams(skin, touched.iter().copied());
    let changed = touched.iter().filter(|v| !skin.held[**v].like(was[**v])).count();
    if changed == 0 {
        return Err("the two sides are the same already".into());
    }
    let mut out = json!({ "points": changed });
    if alone > 0 {
        out["left"] = json!(alone);
        out["note"] = json!("The points left have nothing opposite them.");
    }
    Ok(out)
}

pub struct Brush {
    pub tool: Tool,
    pub bone: usize,
    pub radius: f32,
    pub strength: f32,
    pub part: Option<usize>,
    pub mirror: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    Add,
    Remove,
    Smooth,
}

/// One dab of the brush. It reaches the points round it that the surface joins to the one under it, so a
/// skirt isn't painted through onto the leg behind. Says which points changed.
pub fn dab(skin: &mut Skin, joints: &Joints, brush: &Brush, at: Vec3) -> Vec<usize> {
    let rig = joints.rig;
    let mut done = dab_one(skin, joints, brush, brush.bone, at);
    if brush.mirror {
        let left = rig.left.as_vec3();
        done.extend(dab_one(skin, joints, brush, rig.mirror[brush.bone], at - left * 2.0 * at.dot(left)));
    }
    done
}

fn dab_one(skin: &mut Skin, joints: &Joints, brush: &Brush, bone: usize, at: Vec3) -> Vec<usize> {
    let from = |v: usize| skin.rest[v].distance_squared(at);
    let Some(start) = (0..skin.rest.len()).filter(|v| brush.part.is_none_or(|p| skin.part_of[*v] as usize == p)).min_by(|a, b| from(*a).total_cmp(&from(*b))) else { return vec![] };
    let reach = brush.radius * brush.radius;
    let share = |v: usize| (1.0 - from(v) / reach).max(0.0).powi(2);
    // The nearest point is touched even when the brush is smaller than a triangle.
    let mut found: Vec<(usize, f32)> = vec![(start, share(start).max(0.05))];
    let mut seen: BTreeSet<usize> = [start].into();
    let mut k = 0;
    while k < found.len() {
        for n in skin.links.of(found[k].0).iter().map(|n| *n as usize) {
            if from(n) <= reach && seen.insert(n) {
                found.push((n, share(n)));
            }
        }
        k += 1;
    }
    // A bone on its own has to leave the point to something: the one above it.
    let heir = |v: usize| std::iter::successors(joints.rig.nodes[bone].up, |i| joints.rig.nodes[*i].up).find(|i| skin.may(v, *i)).unwrap_or(bone);
    let next: Vec<(usize, Mix)> = found
        .iter()
        .filter(|(v, _)| brush.tool == Tool::Smooth || skin.may(*v, bone))
        .map(|&(v, share)| {
            let amount = (brush.strength * share).min(1.0);
            let held = skin.held[v];
            let mut mix = Mix(held.iter().collect());
            if brush.tool == Tool::Smooth {
                let around = skin.links.of(v);
                if !around.is_empty() {
                    mix.0.iter_mut().for_each(|m| m.1 *= 1.0 - amount);
                    around.iter().for_each(|n| mix.add_all(skin.held[*n as usize], amount / around.len() as f32));
                }
                return (v, mix);
            }
            let own = held.by(bone);
            let to = if brush.tool == Tool::Add { own + amount * (1.0 - own) } else { own * (1.0 - amount) };
            let rest = 1.0 - own;
            if rest > 1e-4 {
                mix.0.iter_mut().filter(|m| m.0 != bone).for_each(|m| m.1 *= (1.0 - to) / rest);
                mix.0.retain(|m| m.0 != bone);
                mix.add(bone, to);
            } else {
                mix = Mix(vec![(bone, to)]);
                mix.add(heir(v), 1.0 - to);
            }
            (v, mix)
        })
        .collect();
    let done: Vec<usize> = next.iter().map(|n| n.0).collect();
    next.into_iter().for_each(|(v, m)| {
        skin.set(v, m);
    });
    close_seams(skin, done.iter().copied());
    done
}

/// New weights from the character's shape: for one limb and where it leaves the trunk, or for a whole
/// part (all of them when none is given).
pub fn weigh_from_shape(skin: &mut Skin, joints: &Joints, part: Option<usize>, limb: Option<Region>) -> Result<Value, String> {
    let shape = skin.shaped(joints).ok_or("this body has no arms and legs to tell apart")?;
    let of = |h: &Held| h.iter().filter(|(b, _)| joints.region(joints.main(*b)) == limb).map(|h| h.1).sum::<f32>();
    let new: Vec<(usize, Held, bool)> = (0..skin.held.len())
        .filter(|v| part.is_none_or(|p| skin.part_of[*v] as usize == p))
        .filter(|v| limb.is_none_or(|l| limbs::REGIONS[shape.limb[*v] as usize] == l || of(&shape.held[*v]) > 0.01))
        .map(|v| (v, shape.held[v], shape.limb[v] == 0))
        .collect();
    // Bones of their own on the trunk (a jaw, hair, a skirt's chain) keep what they carry: the shape says
    // nothing of them.
    let rig = joints.rig;
    let own: BTreeSet<usize> = skin
        .bones()
        .into_iter()
        .filter(|b| joints.region(joints.main(*b)) == Some(Region::Trunk) && !is_helper(&rig.nodes[*b].label) && (*b..rig.nodes[*b].end).all(|i| joints.region(i).is_none()))
        .collect();
    let mut done = Vec::new();
    for (v, h, trunk) in new {
        let was = skin.held[v];
        let mut mix = Mix::default();
        let kept: f32 = if trunk { was.iter().filter(|(b, _)| own.contains(b)).map(|h| h.1).sum() } else { 0.0 };
        mix.add_all(h, 1.0 - kept);
        if kept > 0.0 {
            was.iter().filter(|(b, _)| own.contains(b)).for_each(|(b, w)| mix.add(b, w));
        }
        if skin.set(v, mix) && !skin.held[v].like(was) {
            done.push(v);
        }
    }
    if done.is_empty() {
        return Err("that's what the weights are already".into());
    }
    if limb.is_some() {
        // Eased into what stays as it was.
        let inside: BTreeSet<usize> = done.iter().copied().collect();
        let rim: Vec<usize> = done.iter().copied().filter(|v| skin.links.of(*v).iter().any(|n| !inside.contains(&(*n as usize)))).collect();
        let round = spread_from(skin, rim.into_iter(), joints.height * SPREAD);
        smooth(skin, &round, 0.6, joints.height * SPREAD);
    }
    close_seams(skin, done.iter().copied());
    Ok(json!({ "points": done.len() }))
}

pub fn weigh_again(skin: &mut Skin, joints: &Joints, part: Option<usize>) -> Result<Value, String> {
    let parts: Vec<usize> = part.map_or_else(|| (0..skin.parts.len()).collect(), |p| vec![p]);
    let was = skin.held.clone();
    refine::refine(skin, joints, &parts)?;
    let changed = skin.held.iter().zip(&was).filter(|(a, b)| !a.like(**b)).count();
    if changed == 0 { Err("that's what the weights are already".into()) } else { Ok(json!({ "points": changed })) }
}

/// Mends by itself: for each trouble it tries what usually helps, measures every try in all the poses,
/// and keeps the best one, if it's better than nothing. Says what it did.
pub fn fix(skin: &mut Skin, joints: &Joints, stances: &[Stance], first: &Check, only: Option<&Trouble>, part: Option<usize>, most: usize) -> (Value, Check) {
    let mut now = first.clone();
    let mut done: Vec<Value> = Vec::new();
    // Troubles that nothing helped, by where they are: their numbers change with every mend.
    let mut given_up: Vec<(Kind, Vec3)> = Vec::new();
    let near = |t: &Trouble, k: Kind, at: Vec3| t.kind == k && t.centre.distance(at) < 0.06 * joints.height;
    let mut wanted = only.map(|t| (t.kind, t.centre));
    while done.len() < most && given_up.len() < 12 {
        let next = now.troubles.iter().find(|t| match wanted {
            Some((k, at)) => near(t, k, at),
            // What can't be seen isn't worth a change.
            None => (t.bad || t.wrong.is_some()) && part.is_none_or(|p| t.part == p) && !given_up.iter().any(|g| near(t, g.0, g.1)),
        });
        let Some(t) = next.cloned() else { break };
        let at = Where { trouble: Some(t.clone()), ..Where::default() };
        let before = skin.held.clone();
        let mut best: Option<(&str, Check, Vec<Held>)> = None;
        let tried = |skin: &mut Skin, best: &mut Option<(&str, Check, Vec<Held>)>, how: &'static str, act: &dyn Fn(&mut Skin) -> Result<Value, String>| {
            if act(skin).is_ok() {
                let after = check(skin, joints, stances);
                if after.score() < best.as_ref().map_or(now.score() - t.severity * 0.2, |b| b.1.score()) {
                    *best = Some((how, after, skin.held.clone()));
                }
            }
            skin.held.clone_from(&before);
        };
        match t.kind {
            Kind::ComesAway => tried(skin, &mut best, "goes with what it lies on", &|s| follow(s, joints, &t)),
            Kind::StaysBehind => {
                tried(skin, &mut best, "goes with the limb it's round", &|s| follow(s, joints, &t));
                let limb = t.between.and_then(|b| joints.region(b.0));
                tried(skin, &mut best, "the limb weighted again from the body's shape", &|s| weigh_from_shape(s, joints, Some(t.part), limb));
            }
            _ => {}
        }
        if let Some(wrong) = t.wrong {
            tried(skin, &mut best, "bones taken off", &|s| take_off(s, joints, &at, None));
            // A lone trunk joint against a limb: the limb may be the stranger's neighbour.
            if joints.region(wrong) == Some(Region::Trunk) {
                tried(skin, &mut best, "bones taken off", &|s| take_off(s, joints, &at, Some(vec![wrong])));
            }
        }
        for spread in [SPREAD, 0.06] {
            tried(skin, &mut best, "evened out", &|s| even(s, joints, &at, 0.6, spread * joints.height));
        }
        // The last resort: the whole part again, when little else was good there.
        let solved = best.as_ref().is_some_and(|b| b.1.score() < now.score() - t.severity * 0.7);
        if !solved && t.bad {
            tried(skin, &mut best, "the part weighted again", &|s| weigh_again(s, joints, Some(t.part)));
            tried(skin, &mut best, "the part weighted again from the body's shape", &|s| weigh_from_shape(s, joints, Some(t.part), None));
        }
        match best {
            Some((how, after, held)) => {
                done.push(json!({ "trouble": t.say(joints), "part": skin.parts[t.part].name, "did": how, "score": [tidy(now.score()), tidy(after.score())] }));
                skin.held = held;
                now = after;
            }
            None => given_up.push((t.kind, t.centre)),
        }
        if wanted.take().is_some() {
            break;
        }
    }
    let mut out = json!({ "mended": done });
    // Small mends keep what was good. When starting over would do far better, that's for whoever asked to choose.
    if only.is_none() && now.score() * 1e3 > AGAIN {
        let mended = skin.held.clone();
        let parts: BTreeSet<usize> = now.troubles.iter().map(|t| t.part).filter(|p| part.is_none_or(|k| k == *p)).collect();
        let better: Vec<Value> = parts
            .into_iter()
            .filter_map(|p| {
                let score = weigh_from_shape(skin, joints, Some(p), None).is_ok().then(|| check(skin, joints, stances).score());
                skin.held.clone_from(&mended);
                score.filter(|s| *s < now.score() * 0.6).map(|s| json!({ "op": "weights-again", "part": skin.parts[p].name, "score": tidy(s) }))
            })
            .collect();
        if !better.is_empty() {
            out["starting_over_scores"] = json!(better);
        }
    }
    if !given_up.is_empty() {
        out["not_mended"] = json!(now.troubles.iter().filter(|t| given_up.iter().any(|g| near(t, g.0, g.1))).map(|t| format!("{}: {}", skin.parts[t.part].name, t.say(joints))).collect::<Vec<_>>());
    }
    (out, now)
}

/// The score as people see it: 0 is clean, 1 is just about visible.
pub fn tidy(score: f32) -> f64 {
    (score as f64 * 1e4).round() / 10.0
}
