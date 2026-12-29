//! Which limb every point belongs to, read off the character's shape, and weights worked out from that.
//! For a dressed body that's all one mesh, whose sleeves and boots are no parts of their own: weights
//! can't say where weights are wrong, but the shape and the skeleton can.
//!
//! Every bone is cut into slices, and the surface nearest to it says how thick the limb is there, sleeve
//! and all. A point is then measured in thicknesses, so the side of the chest is the chest's though a
//! forearm hangs nearer to it. A patch no limb goes through (a holster beside the hand) goes with what
//! it's joined to or lies on, and what hangs beside a leg (a coat's tail) with the trunk.
//!
//! From Zetta 3D's own limb map and limb weights. All sizes are shares of the body's height.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::Vec3;

use super::joints::{Joints, Region};
use super::names::{Part, Side, is_helper};
use super::refine::fill;
use super::skin::{Held, Mix, Skin};

const LIMBS: usize = 5;
pub const REGIONS: [Region; LIMBS] = [Region::Trunk, Region::LeftArm, Region::RightArm, Region::LeftLeg, Region::RightLeg];

const SECTORS: usize = 12;
/// Farther than this many thicknesses is simply far.
const FAR: f32 = 50.0;
const SLICE: f32 = 0.02;
const SPACING: f32 = 0.008;
/// A limb is between these many times its usual thickness.
const THINNEST: f32 = 0.7;
const THICKEST: f32 = 2.1;
/// How far along the surface distances are evened out: past a fold, well short of a hand.
const EVEN_AWAY: f32 = 0.012;
/// A loose piece no longer than this goes with one limb, whole.
const PIECE: f32 = 0.16;
/// Surface more than this many thicknesses from its leg, over at least this length, hangs.
const HANGS: f32 = 1.7;
const HANGING: f32 = 0.2;
/// Two surfaces this near lie on each other.
const TOUCH: f32 = 0.01;
/// A limb goes through a patch whose middle is no farther to one side of it than this.
const ONE_SIDE: f32 = 0.55;

/// The fall-off between a limb's bones: a bone twice as far gets a thirty-second of the share.
const POWER: i32 = 5;
/// The handing over at a shoulder or a hip, in thicknesses either side, and how far down the limb.
const HAND_OVER: f32 = 0.9;
const ROOT: f32 = 0.6;
/// Evened out over this, and over more where two limbs share the surface.
const EVEN: f32 = 0.011;
const MEETING: f32 = 0.045;
const MEETING_WIDE: f32 = 0.1;
const MOST_ROUNDS: usize = 60;
/// A loose piece up to this long is one hard thing: a buckle doesn't bend.
const HARD: f32 = 0.075;

/// A stretch of the skeleton with skin round it.
struct Line {
    limb: usize,
    bone: usize,
    a: Vec3,
    dir: Vec3,
    length: f32,
    usual: f32,
    radius: Vec<f32>,
}

impl Line {
    /// How far a point is from it, beside which slice, and how far along (below 0 and past 1 off its ends).
    fn beside(&self, p: Vec3) -> (f32, usize, f32) {
        let along = (p - self.a).dot(self.dir);
        let t = along.clamp(0.0, self.length);
        let slice = ((t / self.length * self.radius.len() as f32) as usize).min(self.radius.len() - 1);
        (p.distance(self.a + self.dir * t), slice, along / self.length)
    }
}

/// The surface with the two sides of every seam as one: a node for every spot.
struct Surface {
    at: Vec<Vec3>,
    start: Vec<u32>,
    list: Vec<u32>,
    /// How far apart neighbours are, on the whole.
    step: f32,
}

impl Surface {
    fn of(&self, n: usize) -> &[u32] {
        &self.list[self.start[n] as usize..self.start[n + 1] as usize]
    }

    /// Every node joined to `from` through nodes that `takes` lets in. Marks them seen.
    fn flood(&self, from: usize, seen: &mut [bool], takes: impl Fn(usize) -> bool) -> Vec<usize> {
        let mut found = vec![from];
        seen[from] = true;
        let mut k = 0;
        while k < found.len() {
            for n in self.of(found[k]).iter().map(|n| *n as usize) {
                if !seen[n] && takes(n) {
                    seen[n] = true;
                    found.push(n);
                }
            }
            k += 1;
        }
        found
    }

    fn extent(&self, nodes: &[usize]) -> f32 {
        let (low, high) = nodes.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(l, h), n| (l.min(self.at[*n]), h.max(self.at[*n])));
        low.distance(high)
    }

    fn rounds(&self, reach: f32) -> f32 {
        (reach / self.step.max(1e-9)).powi(2).ceil()
    }
}

/// What the shape says: each point's limb (a number of [`REGIONS`]), and the weights that follow from it.
pub struct Shape {
    pub limb: Vec<u8>,
    pub held: Vec<Held>,
}

/// Reads the shape. None for a creature or a machine, with no trunk and limbs to tell apart.
pub fn read(skin: &Skin, joints: &Joints) -> Option<Shape> {
    let height = joints.height;
    let mut lines = lines(joints);
    if !lines.iter().any(|l| l.limb == 0) || !lines.iter().any(|l| l.limb > 0) {
        return None;
    }
    let mut samples = fill(skin, &skin.faces, SPACING * height);
    samples.extend(&skin.rest);
    measure(&mut lines, &samples);
    measure(&mut lines, &samples);

    let mut node = vec![0u32; skin.rest.len()];
    let mut at = Vec::new();
    for v in 0..skin.rest.len() {
        // The first point on a spot comes before the others.
        let first = skin.twin[v] as usize;
        node[v] = if first == v { at.push(skin.rest[v]); at.len() as u32 - 1 } else { node[first] };
    }
    let mut joined: Vec<Vec<u32>> = vec![vec![]; at.len()];
    for f in &skin.faces {
        let n = f.map(|v| node[v as usize]);
        for (p, q) in [(n[0], n[1]), (n[1], n[2]), (n[2], n[0])] {
            if p != q {
                joined[p as usize].push(q);
                joined[q as usize].push(p);
            }
        }
    }
    let (mut start, mut list, mut long) = (vec![0u32], Vec::new(), 0.0f64);
    for (n, own) in joined.iter_mut().enumerate() {
        own.sort_unstable();
        own.dedup();
        long += own.iter().map(|m| at[n].distance(at[*m as usize]) as f64).sum::<f64>();
        list.extend_from_slice(own);
        start.push(list.len() as u32);
    }
    let step = (long / list.len().max(1) as f64) as f32;
    let surface = Surface { at, start, list, step };

    let mut away: Vec<[f32; LIMBS]> = surface
        .at
        .iter()
        .map(|p| {
            let mut own = [FAR; LIMBS];
            for l in &lines {
                let (d, slice, _) = l.beside(*p);
                own[l.limb] = own[l.limb].min(d / l.radius[slice]);
            }
            own
        })
        .collect();
    // Evened out along the surface, so a fold or a rivet doesn't change limb by itself.
    for _ in 0..surface.rounds(EVEN_AWAY * height).min(24.0) as usize {
        away = (0..away.len())
            .map(|n| {
                let around = surface.of(n);
                if around.is_empty() {
                    return away[n];
                }
                std::array::from_fn(|l| 0.5 * away[n][l] + 0.5 * around.iter().map(|m| away[*m as usize][l]).sum::<f32>() / around.len() as f32)
            })
            .collect();
    }
    let limb = settle(&surface, &lines, &away, height);
    let held = weigh(skin, joints, &surface, &lines, &limb, &away);
    Some(Shape { limb: node.iter().map(|n| limb[*n as usize]).collect(), held: node.iter().map(|n| held[*n as usize]).collect() })
}

fn lines(joints: &Joints) -> Vec<Line> {
    let (rig, height) = (joints.rig, joints.height);
    let mut out = Vec::new();
    let mut add = |limb: usize, bone: usize, a: Vec3, b: Vec3, usual: f32| {
        let length = a.distance(b);
        if length > 1e-5 * height {
            let slices = (length / (SLICE * height)).round().max(1.0) as usize;
            out.push(Line { limb, bone, a, dir: (b - a) / length, length, usual: usual * height, radius: vec![usual * height; slices] });
        }
    };
    let at = |i: usize| joints.at(i);
    let (neck, head) = (rig.slot(Side::Center, Part::Neck), rig.slot(Side::Center, Part::Head));
    let spine: Vec<usize> = rig.hips().into_iter().chain(rig.spine()).chain(neck).chain(head).collect();
    for (k, &bone) in spine.iter().enumerate() {
        let usual = if Some(bone) == head { 0.06 } else if Some(bone) == neck { 0.04 } else { 0.08 };
        add(0, bone, at(bone), spine.get(k + 1).map_or(at(bone) + Vec3::Y * 0.09 * height, |n| at(*n)), usual);
    }
    for (s, side) in [Side::Left, Side::Right].into_iter().enumerate() {
        let slot = |p: Part| rig.slot(side, p);
        if let (Some(a), Some(b)) = (slot(Part::Shoulder), slot(Part::UpperArm)) {
            add(0, a, at(a), at(b), 0.045);
        }
        if let (Some(a), Some(b)) = (rig.hips(), slot(Part::UpperLeg)) {
            add(0, a, at(a), at(b), 0.08);
        }
        let arm = [(Part::UpperArm, 0.032), (Part::LowerArm, 0.026), (Part::Hand, 0.022)];
        let leg = [(Part::UpperLeg, 0.055), (Part::LowerLeg, 0.038), (Part::Foot, 0.032), (Part::Toes, 0.026)];
        for (limb, chain) in [(1 + s, &arm[..]), (3 + s, &leg[..])] {
            let bones: Vec<(usize, f32)> = chain.iter().filter_map(|(p, usual)| Some((slot(*p)?, *usual))).collect();
            for (k, &(bone, usual)) in bones.iter().enumerate() {
                if let Some(next) = bones.get(k + 1) {
                    add(limb, bone, at(bone), at(next.0), usual);
                    continue;
                }
                // A hand's own bones, each finger with it; without any, on along the limb.
                let own: Vec<(usize, usize)> = rig.bones().filter(|i| *i > bone && *i < rig.nodes[bone].end).filter_map(|i| Some((rig.nodes[i].up?, i))).collect();
                own.iter().for_each(|(from, to)| add(limb, bone, at(*from), at(*to), usual * 0.8));
                if own.is_empty() && k > 0 {
                    add(limb, bone, at(bone), at(bone) + (at(bone) - at(bones[k - 1].0)).normalize_or_zero() * 0.05 * height, usual);
                }
            }
        }
    }
    out
}

/// How thick each line's own surface is, slice by slice, gathered on every side of it: the middle of what's
/// found, so a sleeve counts and not the rods in it. On a leg the nearest of it: a robe goes round both.
fn measure(lines: &mut [Line], samples: &[Vec3]) {
    let mut found: Vec<Vec<Vec<f32>>> = lines.iter().map(|l| vec![vec![]; l.radius.len() * SECTORS]).collect();
    for p in samples {
        let near = lines.iter().map(|l| (l, l.beside(*p))).map(|(l, b)| (b.0 / l.radius[b.1], b)).enumerate().min_by(|a, b| a.1.0.total_cmp(&b.1.0));
        if let Some((l, (away, (d, slice, t)))) = near
            && away <= 3.0
            && (0.0..=1.0).contains(&t)
        {
            found[l][slice * SECTORS + sector(&lines[l], *p)].push(d);
        }
    }
    let at = |list: &mut Vec<f32>, share: f32| {
        list.sort_by(f32::total_cmp);
        list[((list.len() - 1) as f32 * share) as usize]
    };
    for (line, own) in lines.iter_mut().zip(&mut found) {
        let slices: Vec<Option<f32>> = own
            .chunks_mut(SECTORS)
            .map(|sectors| {
                let mut each: Vec<f32> = sectors.iter_mut().filter(|s| s.len() > 1).map(|s| at(s, if line.limb > 2 { 0.15 } else { 0.5 })).collect();
                (each.len() >= SECTORS / 2).then(|| at(&mut each, 0.5))
            })
            .collect();
        for s in 0..slices.len() {
            let mut near: Vec<f32> = slices[s.saturating_sub(1)..(s + 2).min(slices.len())].iter().flatten().copied().collect();
            let r = if near.is_empty() { line.usual } else { at(&mut near, 0.5) };
            line.radius[s] = r.clamp(THINNEST * line.usual, THICKEST * line.usual);
        }
    }
}

/// On which side of a line a point is.
fn sector(line: &Line, p: Vec3) -> usize {
    let side = line.dir.any_orthonormal_vector();
    let off = p - line.a;
    let turn = off.dot(line.dir.cross(side)).atan2(off.dot(side)) / std::f32::consts::TAU + 0.5;
    ((turn * SECTORS as f32) as usize).min(SECTORS - 1)
}

fn least(away: &[f32; LIMBS]) -> usize {
    (0..LIMBS).min_by(|a, b| away[*a].total_cmp(&away[*b])).unwrap()
}

struct Patch {
    nodes: Vec<usize>,
    limb: usize,
    /// All of a small loose piece.
    loose: bool,
    /// The patches it meets along the surface or lies on, and how much.
    meets: BTreeMap<usize, f32>,
}

/// Every node's limb: the nearest, but a patch no limb goes through goes with what it's on.
fn settle(surface: &Surface, lines: &[Line], away: &[[f32; LIMBS]], height: f32) -> Vec<u8> {
    let count = away.len();
    let mut limb: Vec<usize> = away.iter().map(least).collect();
    let mut seen = vec![false; count];
    let hangs: Vec<bool> = (0..count).map(|n| limb[n] > 2 && away[n][limb[n]] > HANGS).collect();
    for n in 0..count {
        if !seen[n] && hangs[n] {
            let cloth = surface.flood(n, &mut seen, |m| hangs[m]);
            if surface.extent(&cloth) > HANGING * height {
                cloth.iter().for_each(|m| limb[*m] = 0);
            }
        }
    }
    let mut small = vec![false; count];
    seen.fill(false);
    for n in 0..count {
        if seen[n] {
            continue;
        }
        let piece = surface.flood(n, &mut seen, |_| true);
        if surface.extent(&piece) <= PIECE * height {
            let mut sum = [0.0; LIMBS];
            piece.iter().for_each(|m| (0..LIMBS).for_each(|l| sum[l] += away[*m][l]));
            let best = least(&sum);
            for m in piece {
                (limb[m], small[m]) = (best, true);
            }
        }
    }
    let mut patches: Vec<Patch> = Vec::new();
    let mut own = vec![0usize; count];
    seen.fill(false);
    for n in 0..count {
        if !seen[n] {
            let nodes = surface.flood(n, &mut seen, |m| limb[m] == limb[n]);
            nodes.iter().for_each(|m| own[*m] = patches.len());
            patches.push(Patch { nodes, limb: limb[n], loose: small[n], meets: BTreeMap::new() });
        }
    }
    for n in 0..count {
        for m in surface.of(n).iter().filter(|m| own[**m as usize] != own[n]) {
            *patches[own[n]].meets.entry(own[*m as usize]).or_default() += 1.0;
        }
    }
    // What the loose pieces lie on.
    let cell = TOUCH * height;
    let key = |p: Vec3| (p / cell).floor().to_array().map(|x| x as i32);
    let mut boxes: HashMap<[i32; 3], HashSet<usize>> = HashMap::new();
    (0..count).for_each(|n| {
        boxes.entry(key(surface.at[n])).or_default().insert(own[n]);
    });
    for (k, patch) in patches.iter_mut().enumerate().filter(|p| p.1.loose) {
        for n in patch.nodes.iter().step_by((patch.nodes.len() / 300).max(1)) {
            let b = key(surface.at[*n]);
            let met: HashSet<usize> = (0..27).filter_map(|i| boxes.get(&[b[0] + i % 3 - 1, b[1] + i / 3 % 3 - 1, b[2] + i / 9 - 1])).flatten().copied().filter(|o| *o != k).collect();
            met.into_iter().for_each(|o| *patch.meets.entry(o).or_default() += 1.0);
        }
    }
    // The smallest first, so a rivet goes to its strap before the strap goes to its limb.
    let mut order: Vec<usize> = (0..patches.len()).collect();
    order.sort_by_key(|k| patches[*k].nodes.len());
    for k in order {
        let patch = &patches[k];
        if patch.meets.is_empty() || through(surface, lines, patch) {
            continue;
        }
        let mut meets = [0.0f32; LIMBS];
        for (o, much) in &patch.meets {
            if patches[*o].nodes.len() > patch.nodes.len() || !patch.loose {
                meets[patches[*o].limb] += much;
            }
        }
        let worth = |l: usize| {
            let far = patch.nodes.iter().map(|n| away[*n][l]).sum::<f32>() / patch.nodes.len() as f32;
            // What it's joined to, unless that's nowhere near it.
            if far > 4.0 { 0.0 } else { meets[l] / far.max(1e-6) }
        };
        let best = (0..LIMBS).max_by(|a, b| worth(*a).total_cmp(&worth(*b)).then(b.cmp(a))).unwrap();
        if worth(best) > 0.0 {
            patches[k].limb = best;
        }
    }
    patches.iter().for_each(|p| p.nodes.iter().for_each(|n| limb[*n] = p.limb));
    limb.into_iter().map(|l| l as u8).collect()
}

/// Whether the limb goes through a patch: its surface lies on all sides of a bone, not to one side.
fn through(surface: &Surface, lines: &[Line], patch: &Patch) -> bool {
    let mine: Vec<&Line> = lines.iter().filter(|l| l.limb == patch.limb).collect();
    let mut sides = vec![(Vec3::ZERO, 0usize); mine.len()];
    for n in &patch.nodes {
        let p = surface.at[*n];
        let Some(best) = (0..mine.len()).min_by(|a, b| mine[*a].beside(p).0.total_cmp(&mine[*b].beside(p).0)) else { return false };
        let off = p - mine[best].a;
        sides[best].0 += (off - mine[best].dir * off.dot(mine[best].dir)).normalize_or_zero();
        sides[best].1 += 1;
    }
    sides.iter().any(|(sum, n)| *n > 12 && *n as f32 > patch.nodes.len() as f32 * 0.15 && sum.length() / (*n as f32) < ONE_SIDE)
}

/// The largest shares only, together 1.
fn top(mut mix: Mix, most: usize) -> Mix {
    let all = mix.total();
    mix.0.retain(|m| m.1 > 1e-3 * all);
    mix.0.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    mix.0.truncate(most);
    let total = mix.total();
    mix.0.iter_mut().for_each(|m| m.1 /= total);
    mix
}

fn ease(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

struct Stretch {
    limb: usize,
    bone: usize,
    a: Vec3,
    line: Vec3,
}

/// The bones that may carry something, each from its joint to the joints it leads to.
fn stretches(skin: &Skin, joints: &Joints) -> Vec<Stretch> {
    let (rig, height) = (joints.rig, joints.height);
    let known: HashSet<usize> = skin.bones().into_iter().collect();
    let mut out: Vec<Stretch> = Vec::new();
    for &bone in &known {
        let Some(limb) = joints.region(joints.main(bone)).and_then(|r| REGIONS.iter().position(|o| *o == r)) else { continue };
        let role = joints.region(bone).is_some();
        // On the trunk only its own line carries: a jaw or a strand of hair is nobody's by nearness.
        if limb == 0 && !role {
            continue;
        }
        let hand = |i: usize| [Side::Left, Side::Right].iter().any(|s| rig.slot(*s, Part::Hand) == Some(i));
        if !role && is_helper(&rig.nodes[bone].label) && !hand(joints.main(bone)) {
            continue;
        }
        let a = joints.at(bone);
        let children = || rig.bones().filter(|c| rig.nodes[*c].up == Some(bone));
        let mut ends: Vec<Vec3> = if hand(bone) { children().map(|c| joints.at(c)).collect() } else { joints.next(bone).into_iter().map(|c| joints.at(c)).collect() };
        ends.retain(|b| a.distance(*b) > 1e-5 * height);
        if ends.is_empty() {
            // An end: on along the bone above it.
            let head = rig.slot(Side::Center, Part::Head) == Some(bone);
            if !role {
                continue;
            }
            let on = if head { Vec3::Y } else { rig.nodes[bone].up.map_or(Vec3::Y, |u| (a - joints.at(u)).normalize_or(Vec3::Y)) };
            ends.push(a + on * if head { 0.1 } else { 0.03 } * height);
        }
        out.extend(ends.into_iter().map(|b| Stretch { limb, bone, a, line: b - a }));
    }
    out.sort_by_key(|s| s.bone);
    out
}

/// Every node held by its own limb's bones, handed over to the trunk's where the limb leaves it.
fn weigh(skin: &Skin, joints: &Joints, surface: &Surface, lines: &[Line], limb: &[u8], away: &[[f32; LIMBS]]) -> Vec<Held> {
    let height = joints.height;
    let stretches = stretches(skin, joints);
    let within = |limb: usize, p: Vec3| {
        let mut best: BTreeMap<usize, f32> = BTreeMap::new();
        for s in stretches.iter().filter(|s| s.limb == limb) {
            let t = ((p - s.a).dot(s.line) / s.line.length_squared()).clamp(0.0, 1.0);
            let pull = ((p.distance(s.a + s.line * t) + 0.004 * height) / height).powi(-POWER);
            best.entry(s.bone).and_modify(|w| *w = w.max(pull)).or_insert(pull);
        }
        top(Mix(best.into_iter().collect()), 4)
    };
    // Where each limb leaves the trunk, and how far from there the two share the surface.
    let roots: Vec<Option<(Vec3, f32)>> = (0..LIMBS)
        .map(|l| {
            let upper = joints.rig.slot(if l % 2 == 1 { Side::Left } else { Side::Right }, if l > 2 { Part::UpperLeg } else { Part::UpperArm })?;
            let line = lines.iter().find(|n| l > 0 && n.limb == l && n.bone == upper)?;
            Some((line.a, (ROOT * line.length).max(2.2 * line.radius[0])))
        })
        .collect();
    let mut held: Vec<Mix> = (0..surface.at.len())
        .map(|n| {
            let (p, own) = (surface.at[n], limb[n] as usize);
            let l = if own == 0 { (1..LIMBS).min_by(|a, b| away[n][*a].total_cmp(&away[n][*b])).unwrap() } else { own };
            let mut share = if own == 0 { 0.0 } else { 1.0 };
            // Handed over by place and not along the surface: a jacket, the shirt in it and a strap over
            // both come to the same weights and stay together.
            let near = roots[l].map_or(0.0, |(at, reach)| 1.0 - ease((p.distance(at) / reach - 0.75) / 0.25));
            if near > 0.0 {
                share += (ease(((away[n][0] - away[n][l]) / HAND_OVER + 1.0) / 2.0) - share) * near;
            }
            let mut mix = Mix::default();
            for (l, share) in [(0, 1.0 - share), (l, share)] {
                if share > 1e-3 {
                    within(l, p).0.iter().for_each(|m| mix.add(m.0, m.1 * share));
                }
            }
            top(mix, 6)
        })
        .collect();
    even(surface, &mut held, EVEN * height, None);
    even(surface, &mut held, MEETING * height, Some(&meetings(surface, limb, MEETING_WIDE * height)));
    let mut seen = vec![false; held.len()];
    for n in 0..held.len() {
        if !seen[n] {
            let piece = surface.flood(n, &mut seen, |_| true);
            if surface.extent(&piece) <= HARD * height {
                let mut sum = Mix::default();
                piece.iter().for_each(|m| held[*m].0.iter().for_each(|h| sum.add(h.0, h.1)));
                let one = top(sum, 4);
                piece.iter().for_each(|m| held[*m] = one.clone());
            }
        }
    }
    let hips = joints.rig.hips().unwrap_or(0) as u16;
    held.into_iter().map(|m| m.settle().unwrap_or(Held { bones: [hips, 0, 0, 0], shares: [1.0, 0.0, 0.0, 0.0] })).collect()
}

/// Draws each node towards its neighbours, over about `reach`; with `share`, only as much as it says.
fn even(surface: &Surface, held: &mut Vec<Mix>, reach: f32, share: Option<&[f32]>) {
    let order: Vec<usize> = (0..held.len()).filter(|n| !surface.of(*n).is_empty() && share.is_none_or(|s| s[*n] > 0.0)).collect();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    for _ in 0..surface.rounds(reach).clamp(2.0, MOST_ROUNDS as f32) as usize {
        let now: &[Mix] = held;
        let next: Vec<Mix> = std::thread::scope(|s| {
            let work: Vec<_> = order
                .chunks(order.len().div_ceil(threads).max(1))
                .map(|some| {
                    s.spawn(move || {
                        some.iter()
                            .map(|&n| {
                                let pull = 0.5 * share.map_or(1.0, |s| s[n]);
                                let around = surface.of(n);
                                let mut mix = Mix(now[n].0.iter().map(|m| (m.0, m.1 * (1.0 - pull))).collect());
                                around.iter().for_each(|m| now[*m as usize].0.iter().for_each(|h| mix.add(h.0, h.1 * pull / around.len() as f32)));
                                top(mix, 6)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            work.into_iter().flat_map(|w| w.join().expect("evening out stopped")).collect()
        });
        order.iter().zip(next).for_each(|(n, m)| held[*n] = m);
    }
}

/// 1 where the surface goes over from one limb to another, easing to 0 at `reach` along it: an arm modelled
/// against its side is often joined to it, and there the pull is spread instead of torn.
fn meetings(surface: &Surface, limb: &[u8], reach: f32) -> Vec<f32> {
    let mut far = vec![f32::INFINITY; limb.len()];
    let mut ring: Vec<usize> = (0..limb.len()).filter(|n| surface.of(*n).iter().any(|m| limb[*m as usize] != limb[*n])).collect();
    ring.iter().for_each(|n| far[*n] = 0.0);
    while !ring.is_empty() {
        let mut next = Vec::new();
        for n in ring {
            for m in surface.of(n).iter().map(|m| *m as usize) {
                let d = far[n] + surface.at[n].distance(surface.at[m]);
                if d < reach && d < far[m] {
                    far[m] = d;
                    next.push(m);
                }
            }
        }
        ring = next;
    }
    far.into_iter().map(|d| if d.is_finite() { ease(1.5 * (1.0 - d / reach)) } else { 0.0 }).collect()
}
