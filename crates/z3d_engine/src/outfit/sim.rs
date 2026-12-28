//! Zetta's cloth solver, ported from the platform's `cloth-sim.ts` (the solids) and `cloth-xpbd.ts`
//! (the motion, 2026-12-17 to 12-18) number for number: plain numbers in flat arrays, no allocation
//! while it runs, so a garment moves the same here as in Zetta's Studio.
//!
//! EXTENDED POSITION-BASED DYNAMICS on a garment's handles (`rig.rs`): every handle is a small mass
//! that falls, swings and is held by the cloth around it, several small steps a frame:
//!
//!  - STRETCH: each pair of neighbours keeps its length (it may come closer: cloth buckles).
//!  - BEND: each pair two apart keeps its length both ways, softly.
//!  - TETHER: no handle further from the handle that holds it than the cloth between is long.
//!  - ANCHOR: no handle further from where the body's bones would carry it than a reach that grows
//!    with how far down the cloth it is; a painted freedom takes that reach down and draws it back.
//!  - SOLIDS LAST: no handle inside a limb or the trunk (a handle the garment was made inside a solid
//!    may stay as deep as it was made), out by the side it came in by, with a little friction.
//!  - ARMS (`arms.rs`, 2026-12-22) round the solids: cloth near a hand stays on the body's side of it.
//!  - THE SKIN (`skin.rs`, 2026-12-27) after them: the body's real surface, which the solids are only
//!    round. A handle that has skin under it is held by that, and by the solids only when it has gone
//!    right into one.

use super::arms::{PROBE, UnderArms};
use super::rig::ClothRig;
use super::skin::{ClothTies, PLANE, TIES};

/// How a cloth behaves: the config's fabric (each 0–1), in the scene's measure.
#[derive(Clone, Debug)]
pub struct ClothFeel {
    /// Scene units in a metre.
    pub metre: f64,
    pub stiffness: f64,
    pub bending: f64,
    pub damping: f64,
    pub friction: f64,
    pub gravity: f64,
    /// Metres per second squared.
    pub g: f64,
    /// How far (scene units) any handle may swing from where it hangs at rest; 0 for no limit but the
    /// cloth's own.
    pub max_distance: f64,
}

/// A solid's shape, in its own space (a bone's): flat sides facing `directions` (unit vectors, three
/// numbers each), each `reach` out from the origin; and the ball it's all inside.
#[derive(Clone, Debug)]
pub struct Solid {
    pub directions: Vec<f32>,
    pub reach: Vec<f32>,
    pub centre: [f64; 3],
    pub radius: f64,
}

/// Directions spread evenly over a sphere: the sides a solid's shape is cut with.
pub fn solid_directions(count: usize) -> Vec<f32> {
    let mut out = vec![0f32; count * 3];
    let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    for i in 0..count {
        let y = 1.0 - (2.0 * (i as f64 + 0.5)) / count as f64;
        let r = (1.0 - y * y).sqrt();
        out[i * 3] = ((golden * i as f64).cos() * r) as f32;
        out[i * 3 + 1] = y as f32;
        out[i * 3 + 2] = ((golden * i as f64).sin() * r) as f32;
    }
    out
}

/// A solid from points on its surface (three numbers each, its own space).
pub fn solid_from_points(points: &[f64], directions: &[f32], grow: f64) -> Solid {
    let sides = directions.len() / 3;
    let mut reach = vec![f32::NEG_INFINITY; sides];
    let (mut cx, mut cy, mut cz) = (0.0, 0.0, 0.0);
    let count = points.len() / 3;
    for i in 0..count {
        cx += points[i * 3];
        cy += points[i * 3 + 1];
        cz += points[i * 3 + 2];
        for s in 0..sides {
            let value = points[i * 3] * directions[s * 3] as f64 + points[i * 3 + 1] * directions[s * 3 + 1] as f64 + points[i * 3 + 2] * directions[s * 3 + 2] as f64;
            if value > reach[s] as f64 {
                reach[s] = value as f32;
            }
        }
    }
    let n = count.max(1) as f64;
    cx /= n;
    cy /= n;
    cz /= n;
    let mut radius = 0.0f64;
    for i in 0..count {
        radius = radius.max(((points[i * 3] - cx).powi(2) + (points[i * 3 + 1] - cy).powi(2) + (points[i * 3 + 2] - cz).powi(2)).sqrt());
    }
    for r in &mut reach {
        *r = (*r as f64 + grow) as f32;
    }
    Solid { directions: directions.to_vec(), reach, centre: [cx, cy, cz], radius: radius + grow }
}

/// A solid grown to hold more points (its own space): what a garment worn under the cloth adds.
pub fn solid_with(solid: &Solid, points: &[f64]) -> Solid {
    let sides = solid.directions.len() / 3;
    let mut reach = solid.reach.clone();
    let mut radius = solid.radius;
    let d = &solid.directions;
    let c = solid.centre;
    for p in points.chunks_exact(3) {
        for s in 0..sides {
            let value = p[0] * d[s * 3] as f64 + p[1] * d[s * 3 + 1] as f64 + p[2] * d[s * 3 + 2] as f64;
            if value > reach[s] as f64 {
                reach[s] = value as f32;
            }
        }
        radius = radius.max(((p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2)).sqrt());
    }
    Solid { directions: solid.directions.clone(), reach, centre: c, radius }
}

/// A capsule as a solid: what's behind flat sides round its two ends.
pub fn solid_from_capsule(start: [f64; 3], end: [f64; 3], radius: f64, directions: &[f32]) -> Solid {
    let sides = directions.len() / 3;
    let mut reach = vec![0f32; sides];
    for s in 0..sides {
        let d = [directions[s * 3] as f64, directions[s * 3 + 1] as f64, directions[s * 3 + 2] as f64];
        let a = start[0] * d[0] + start[1] * d[1] + start[2] * d[2];
        let b = end[0] * d[0] + end[1] * d[1] + end[2] * d[2];
        reach[s] = (a.max(b) + radius) as f32;
    }
    Solid {
        directions: directions.to_vec(),
        reach,
        centre: [(start[0] + end[0]) / 2.0, (start[1] + end[1]) / 2.0, (start[2] + end[2]) / 2.0],
        radius: ((end[0] - start[0]).powi(2) + (end[1] - start[1]).powi(2) + (end[2] - start[2]).powi(2)).sqrt() / 2.0 + radius,
    }
}

/// Seconds a step, and the most steps a frame.
const STEP: f64 = 1.0 / 240.0;
const STEPS_MOST: usize = 8;
/// A frame longer than this is simulated as this long.
const LONGEST_FRAME: f64 = 0.1;
/// Stretch and bend compliance (XPBD α) at stiffness / bending 0 and 1.
const STRETCH_SOFT: f64 = 4e-6;
const STRETCH_STIFF: f64 = 0.0;
const BEND_SOFT: f64 = 4e-4;
const BEND_STIFF: f64 = 2e-6;
/// How much shorter than it was made a neighbour pair may come before it pushes back.
const BUCKLE: f64 = 0.8;
/// A tether may be this much longer than the cloth between.
const TETHER: f64 = 1.0;
/// The reach from where the bones carry a handle, per length of cloth between it and where it's held.
const FREE: f64 = 0.9;
/// Damping against the body's motion, per second, at damping 0 and 1; and the air's.
const DRAG_LEAST: f64 = 0.6;
const DRAG_MOST: f64 = 9.0;
const AIR: f64 = 0.15;
/// How far outside a solid cloth stays (metres), and how much sliding a touch takes at friction 1.
const CLEAR: f64 = 0.012;
const GRIP: f64 = 0.6;
/// Cloth further out of the body than an arm by this much (metres) isn't what lies over it: with a hand
/// on a crossed knee, "out" there points at the other hip.
const ARM_BEYOND: f64 = 0.15;
/// The most an arm moves cloth in one small step (metres): cloth it takes hold of comes under it over a
/// frame or two, never in a jump.
const ARM_PUSH: f64 = 0.01;
/// A hand may press cloth this far (metres) into a solid: a hull is fuller than the body in its hollows.
const ARM_GIVE: f64 = 0.02;
/// How far off the real skin cloth stays (metres), less where it was made nearer: no less than the
/// second. Closer than off a solid: the skin has no hollows a hull would bridge.
const SKIN_CLEAR: f64 = 0.008;
const SKIN_LEAST: f64 = 0.002;
/// The most the skin moves cloth that is under it in one small step (metres).
const SKIN_PUSH: f64 = 0.02;
/// Skin whose nearest place is this many spacings aside of a handle is under it all the same; from there
/// to the second, less and less.
const SKIN_ASIDE: f64 = 1.5;
const SKIN_BESIDE: f64 = 4.0;
/// The same for what lies over the garment: cloth beside a belt stands out past it, as it should.
const OVER_ASIDE: f64 = 0.8;
const OVER_BESIDE: f64 = 2.0;
/// How far into a solid (metres) a handle may be that some skin is known under: the skin says where it
/// lies, and the solid, which is rounder than the limb, only what has gone right into it. Without that
/// much between them the two pushed by turns, and slow cloth trembled.
const SOLID_SPARE: f64 = 0.008;
/// A frame in which the body jumps further than this (metres) starts the cloth again.
const JUMP: f64 = 0.75;
/// Passes finding each handle's turn from its neighbours.
const TURN_PASSES: usize = 3;
/// At or below this freedom a point is held (`cloth-freedom.ts › FREEDOM_HELD`).
pub const FREEDOM_HELD: f64 = 0.02;
/// Painted freedom goes no higher than this (`FREEDOM_FULL`).
pub const FREEDOM_FULL: f64 = 0.995;
/// Per second, at freedom ½ (`cloth-freedom.ts › PULL_RATE`).
const PULL_RATE: f64 = 6.0;

/// How hard a partly held point is pulled back to the body: the share of the way back over `dt`.
pub fn freedom_pull(freedom: f64, dt: f64) -> f64 {
    if freedom >= 1.0 {
        return 0.0;
    }
    if freedom <= FREEDOM_HELD {
        return 1.0;
    }
    let rate = (PULL_RATE * (1.0 - freedom)) / freedom;
    1.0 - (-rate * dt).exp()
}

/// Whether a point is held: painted to hold, or not painted and held by the garment's rule.
pub fn held_point(value: Option<f32>, rule: bool) -> bool {
    match value {
        Some(v) if v < 1.0 => v as f64 <= FREEDOM_HELD,
        _ => rule,
    }
}

/// Each handle's freedom: the mean of its own points'. `None` when nothing is held back.
pub fn handle_freedom(rig: &ClothRig, freedom: Option<&[f32]>) -> Option<Vec<f32>> {
    let freedom = freedom?;
    if rig.count == 0 || !freedom.iter().any(|f| (*f as f64) < FREEDOM_FULL - 1e-4) {
        return None;
    }
    let mut sum = vec![0f32; rig.count];
    let mut members = vec![0u32; rig.count];
    for i in 0..rig.own.len().min(freedom.len()) {
        let n = rig.own[i] as usize;
        sum[n] += if freedom[i] as f64 >= FREEDOM_FULL { 1.0 } else { freedom[i] };
        members[n] += 1;
    }
    for n in 0..rig.count {
        sum[n] = if members[n] > 0 { sum[n] / members[n] as f32 } else { 1.0 };
    }
    Some(sum)
}

fn clamp01(value: f64) -> f64 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}

/// The one scale of the turn-and-scale matrix at `m` in `solids`.
pub fn scale_of(m: &[f32]) -> f64 {
    let e = |i: usize| m[i] as f64;
    (e(0) * (e(5) * e(10) - e(6) * e(9)) - e(4) * (e(1) * e(10) - e(2) * e(9)) + e(8) * (e(1) * e(6) - e(2) * e(5))).abs().cbrt()
}

/// Moves the point at `i` in `at` to within `most` of (x, y, z).
fn clamp_within(at: &mut [f32], i: usize, x: f64, y: f64, z: f64, most: f64) {
    let dx = at[i] as f64 - x;
    let dy = at[i + 1] as f64 - y;
    let dz = at[i + 2] as f64 - z;
    let long = (dx * dx + dy * dy + dz * dz).sqrt();
    if long <= most || long < 1e-12 {
        return;
    }
    let k = most / long;
    at[i] = (x + dx * k) as f32;
    at[i + 1] = (y + dy * k) as f32;
    at[i + 2] = (z + dz * k) as f32;
}

/// Which side of a solid a point (its own space) is furthest outside, and by how much.
fn outside_of(solid: &Solid, x: f64, y: f64, z: f64) -> (f64, usize) {
    let (d, r) = (&solid.directions, &solid.reach);
    let mut most = f64::NEG_INFINITY;
    let mut which = 0;
    for s in 0..r.len() {
        let value = x * d[s * 3] as f64 + y * d[s * 3 + 1] as f64 + z * d[s * 3 + 2] as f64 - r[s] as f64;
        if value > most {
            most = value;
            which = s;
        }
    }
    (most, which)
}

/// The face by which the path from a to b (the solid's own space) came into it, standing `least` off
/// it; `None` when it didn't, or started inside. A path that ends outside counts only if it went right
/// through, out by a face turned away from the one it came in by.
#[allow(clippy::too_many_arguments)]
fn entry_face(solid: &Solid, a: [f64; 3], b: [f64; 3], least: f64, through: bool) -> Option<usize> {
    let (d, r) = (&solid.directions, &solid.reach);
    let mut enter = f64::NEG_INFINITY;
    let mut leave = f64::INFINITY;
    let mut in_face: Option<usize> = None;
    let mut out_face: Option<usize> = None;
    for f in 0..r.len() {
        let (fx, fy, fz) = (d[f * 3] as f64, d[f * 3 + 1] as f64, d[f * 3 + 2] as f64);
        let va = a[0] * fx + a[1] * fy + a[2] * fz - r[f] as f64 - least;
        let vb = b[0] * fx + b[1] * fy + b[2] * fz - r[f] as f64 - least;
        if va >= 0.0 {
            if vb >= 0.0 {
                return None;
            }
            let t = va / (va - vb);
            if t > enter {
                enter = t;
                in_face = Some(f);
            }
        } else if vb >= 0.0 {
            let t = va / (va - vb);
            if t < leave {
                leave = t;
                out_face = Some(f);
            }
        }
    }
    let in_face = in_face?;
    if enter > leave {
        return None;
    }
    if through {
        let out_face = out_face?;
        let (i, o) = (in_face * 3, out_face * 3);
        if d[i] * d[o] + d[i + 1] * d[o + 1] + d[i + 2] * d[o + 2] >= 0.0 {
            return None;
        }
    }
    Some(in_face)
}

/// A surface the cloth stays on the outside of, as its handles know it.
struct Hug {
    ties: ClothTies,
    /// How far out of it each handle is kept, in the garment's own units.
    least: Vec<f32>,
    /// The skin under each handle, as a plane that moves with it over the frame.
    planes: Vec<f32>,
    /// How much the skin is under the handle, not beside it, 0–1; negative before the first look.
    over: Vec<f32>,
}

/// One garment's cloth.
pub struct XpbdSim {
    count: usize,
    metre: f64,
    /// Where each handle is (scene space, three each).
    pub at: Vec<f32>,
    /// How each handle has turned from where the body carries it: a quaternion each (x, y, z, w).
    pub turn: Vec<f32>,
    prev: Vec<f32>,
    speed: Vec<f32>,
    base_before: Vec<f32>,
    base_now: Vec<f32>,
    base_step_before: Vec<f32>,
    touched: Vec<u8>,
    moved: Vec<f32>,
    started: bool,
    held: Vec<u8>,
    edges: Vec<u32>,
    edge_rest: Vec<f32>,
    bends: Vec<u32>,
    bend_rest: Vec<f32>,
    neighbour_start: Vec<u32>,
    neighbour_list: Vec<u32>,
    along: Vec<f32>,
    anchor: Vec<i32>,
    stretch_alpha: f64,
    bend_alpha: f64,
    drag: f64,
    grip: f64,
    fall: f64,
    max_distance: f64,
    shapes: Vec<Solid>,
    solids_before: Vec<f32>,
    solids_step: Vec<f32>,
    solids_step_before: Vec<f32>,
    made_outside: Vec<f32>,
    solid_scene: Vec<f32>,
    unit: f64,
    scale: f64,
    freedom: Option<Vec<f32>>,
    spacing: f64,
    depth: Vec<f32>,
    /// The arms, their probes at the frame's start and in this small step, and the free handles they
    /// stay outside of.
    arms: Option<UnderArms>,
    arms_before: Vec<f32>,
    arms_step: Vec<f32>,
    under_arms: Vec<u32>,
    /// 1 for each handle an arm or a hand pressed in the last step.
    pub pressed: Vec<u8>,
    /// The surfaces the cloth stays on the outside of, the one with the last word last (the body's).
    hugs: Vec<Hug>,
    /// 1 for a handle some skin is known under: the solids are only its backstop (`SOLID_SPARE`).
    on_skin: Vec<u8>,
}

impl XpbdSim {
    /// `arms`: the arms, for a garment they're kept out of. `surfaces`: what the cloth stays on the
    /// outside of, the one with the last word last, posed before each `step` and `reset`; none: the
    /// solids alone.
    pub fn new(rig: &ClothRig, feel: &ClothFeel, shapes: Vec<Solid>, unit: f64, freedom: Option<Vec<f32>>, arms: Option<UnderArms>, surfaces: Vec<ClothTies>) -> XpbdSim {
        let count = rig.count;
        let probes = arms.as_ref().map_or(0, |a| a.count);
        let mut turn = vec![0f32; count * 4];
        for n in 0..count {
            turn[n * 4 + 3] = 1.0;
        }
        let rest_of = |a: usize, b: usize| ((rig.rest[a * 3] as f64 - rig.rest[b * 3] as f64).powi(2) + (rig.rest[a * 3 + 1] as f64 - rig.rest[b * 3 + 1] as f64).powi(2) + (rig.rest[a * 3 + 2] as f64 - rig.rest[b * 3 + 2] as f64).powi(2)).sqrt();
        let edge_count = rig.edges.len() / 2;
        let mut edge_rest = vec![0f32; edge_count];
        let mut linked: Vec<Vec<u32>> = vec![Vec::new(); count];
        for e in 0..edge_count {
            let (a, b) = (rig.edges[e * 2] as usize, rig.edges[e * 2 + 1] as usize);
            edge_rest[e] = rest_of(a, b) as f32;
            linked[a].push(b as u32);
            linked[b].push(a as u32);
        }
        let c64 = count as u64;
        let near: std::collections::HashSet<u64> = (0..edge_count).map(|e| {
            let (a, b) = (rig.edges[e * 2] as u64, rig.edges[e * 2 + 1] as u64);
            a.min(b) * c64 + a.max(b)
        }).collect();
        let mut bends: Vec<u32> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for around in &linked {
            for i in 0..around.len() {
                for j in i + 1..around.len() {
                    let a = around[i].min(around[j]);
                    let c = around[i].max(around[j]);
                    let key = a as u64 * c64 + c as u64;
                    if near.contains(&key) || !seen.insert(key) {
                        continue;
                    }
                    bends.extend([a, c]);
                }
            }
        }
        let bend_rest: Vec<f32> = bends.chunks_exact(2).map(|p| rest_of(p[0] as usize, p[1] as usize) as f32).collect();
        let mut neighbour_start = vec![0u32; count + 1];
        for n in 0..count {
            neighbour_start[n + 1] = neighbour_start[n] + linked[n].len() as u32;
        }
        let neighbour_list: Vec<u32> = linked.into_iter().flatten().collect();
        let solid_count = shapes.len();
        let on_skin = surfaces.last().map_or_else(|| vec![0; count], |ties| (0..count).map(|n| u8::from(ties.made[n * TIES] >= 0)).collect());
        let hugs = surfaces
            .into_iter()
            .map(|ties| {
                let most = (SKIN_CLEAR * feel.metre) / unit;
                let few = (SKIN_LEAST * feel.metre) / unit;
                Hug {
                    least: ties.rise.iter().zip(&ties.off).map(|(rise, off)| (few - *rise as f64).max(most.min(*off as f64)) as f32).collect(),
                    planes: vec![0.0; count * TIES * PLANE],
                    over: vec![-1.0; count * TIES],
                    ties,
                }
            })
            .collect();
        XpbdSim {
            count,
            metre: feel.metre,
            at: vec![0.0; count * 3],
            turn,
            prev: vec![0.0; count * 3],
            speed: vec![0.0; count * 3],
            base_before: vec![0.0; count * 3],
            base_now: vec![0.0; count * 3],
            base_step_before: vec![0.0; count * 3],
            touched: vec![0; count],
            moved: vec![0.0; count],
            started: false,
            held: rig.held.clone(),
            edges: rig.edges.clone(),
            edge_rest,
            bends,
            bend_rest,
            neighbour_start,
            neighbour_list,
            along: rig.along.clone(),
            anchor: rig.anchor.clone(),
            stretch_alpha: STRETCH_SOFT + (STRETCH_STIFF - STRETCH_SOFT) * clamp01(feel.stiffness),
            bend_alpha: BEND_SOFT + (BEND_STIFF - BEND_SOFT) * clamp01(feel.bending),
            drag: DRAG_LEAST + (DRAG_MOST - DRAG_LEAST) * clamp01(feel.damping),
            grip: GRIP * clamp01(feel.friction),
            fall: feel.g * feel.gravity * feel.metre,
            max_distance: feel.max_distance,
            solids_before: vec![0.0; solid_count * 16],
            solids_step: vec![0.0; solid_count * 16],
            solids_step_before: vec![0.0; solid_count * 16],
            made_outside: vec![f32::INFINITY; solid_count * count],
            solid_scene: vec![0.0; solid_count * 4],
            shapes,
            unit,
            scale: unit,
            freedom,
            spacing: rig.spacing,
            depth: rig.depth.clone(),
            arms_before: vec![0.0; probes * PROBE],
            arms_step: vec![0.0; probes * PROBE],
            under_arms: arms.as_ref().map_or_else(Vec::new, |a| (0..count as u32).filter(|n| a.under[*n as usize] == 1 && rig.held[*n as usize] == 0).collect()),
            arms,
            pressed: vec![0; count],
            hugs,
            on_skin,
        }
    }

    /// The surfaces it's kept out of, to pose them and to ask them.
    pub fn surfaces(&self) -> impl Iterator<Item = &ClothTies> {
        self.hugs.iter().map(|hug| &hug.ties)
    }

    pub fn surfaces_mut(&mut self) -> impl Iterator<Item = &mut ClothTies> {
        self.hugs.iter_mut().map(|hug| &mut hug.ties)
    }

    /// Tells the solver where each handle was fitted against solid `solid`: `places` are the handles
    /// in that solid's own space, as the garment was made (three numbers each).
    pub fn fit(&mut self, solid: usize, places: &[f32]) {
        let Some(shape) = self.shapes.get(solid) else { return };
        for n in 0..self.count {
            self.made_outside[solid * self.count + n] = outside_of(shape, places[n * 3] as f64, places[n * 3 + 1] as f64, places[n * 3 + 2] as f64).0 as f32;
        }
    }

    fn scale_now(&self, base: &[f32]) -> f64 {
        let (mut made, mut now) = (0.0, 0.0);
        let mut e = 0;
        while e < self.edge_rest.len() {
            let a = self.edges[e * 2] as usize * 3;
            let b = self.edges[e * 2 + 1] as usize * 3;
            made += self.edge_rest[e] as f64;
            now += ((base[a] as f64 - base[b] as f64).powi(2) + (base[a + 1] as f64 - base[b + 1] as f64).powi(2) + (base[a + 2] as f64 - base[b + 2] as f64).powi(2)).sqrt();
            e += 4;
        }
        if made > 1e-12 { now / made } else { self.unit }
    }

    /// Out of every solid, by the side it came in by; and above the ground. `first`: handles with skin
    /// under them are asked once a step, and the skin has the say from there.
    fn push_out_of_solids(&mut self, which: Solids, ground: Option<f64>, first: bool) {
        let count = self.count;
        let came_any = !matches!(which, Solids::Reset);
        if came_any {
            for n in 0..count {
                let i = n * 3;
                self.moved[n] = ((self.at[i] as f64 - self.prev[i] as f64).powi(2) + (self.at[i + 1] as f64 - self.prev[i + 1] as f64).powi(2) + (self.at[i + 2] as f64 - self.prev[i + 2] as f64).powi(2)).sqrt() as f32;
            }
        }
        let spare = SOLID_SPARE * self.metre;
        for c in 0..self.shapes.len() {
            let m = c * 16;
            let (solids, before): (&[f32], Option<&[f32]>) = match which {
                Solids::Reset => (&self.solids_before, None),
                Solids::Step => (&self.solids_step, Some(&self.solids_step_before)),
            };
            let s = scale_of(&solids[m..m + 16]);
            if s.partial_cmp(&1e-12) != Some(std::cmp::Ordering::Greater) {
                continue;
            }
            let sb = before.map_or(0.0, |b| scale_of(&b[m..m + 16]));
            let from = before.unwrap_or(solids);
            let came = before.is_some() && sb > 1e-12;
            let inv_before = if came { 1.0 / (sb * sb) } else { 0.0 };
            let shape = &self.shapes[c];
            let [cx, cy, cz] = shape.centre;
            let e = |i: usize| solids[m + i] as f64;
            let f = |i: usize| from[m + i] as f64;
            let scene = [e(0) * cx + e(4) * cy + e(8) * cz + e(12), e(1) * cx + e(5) * cy + e(9) * cz + e(13), e(2) * cx + e(6) * cy + e(10) * cz + e(14)];
            for a in 0..3 {
                self.solid_scene[c * 4 + a] = scene[a] as f32;
            }
            let scene = [self.solid_scene[c * 4] as f64, self.solid_scene[c * 4 + 1] as f64, self.solid_scene[c * 4 + 2] as f64];
            let clear = (CLEAR * self.metre) / s;
            let ball = (shape.radius + clear) * s;
            let inv = 1.0 / (s * s);
            // An arm's own solid: the handles the arms are kept outside of leave it alone.
            let of_arm = self.arms.as_ref().filter(|a| a.solids[c] == 1).map(|a| &a.under);
            for n in 0..count {
                if self.held[n] != 0 || of_arm.is_some_and(|under| under[n] != 0) {
                    continue;
                }
                let spared = self.on_skin[n] != 0;
                if spared && !first {
                    continue;
                }
                let (px, py, pz) = (self.at[n * 3] as f64, self.at[n * 3 + 1] as f64, self.at[n * 3 + 2] as f64);
                let (dx, dy, dz) = (px - scene[0], py - scene[1], pz - scene[2]);
                let far = dx * dx + dy * dy + dz * dz;
                if far > ball * ball {
                    // Not near it now; but a handle that went clean past it this step was near it on the way.
                    if !came || far > (ball + self.moved[n] as f64).powi(2) {
                        continue;
                    }
                    let ex = px - self.prev[n * 3] as f64;
                    let ey = py - self.prev[n * 3 + 1] as f64;
                    let ez = pz - self.prev[n * 3 + 2] as f64;
                    let long = ex * ex + ey * ey + ez * ez;
                    if long < 1e-12 {
                        continue;
                    }
                    let t = (-(dx * ex + dy * ey + dz * ez) / long + 1.0).clamp(0.0, 1.0);
                    let (qx, qy, qz) = (dx - ex * (1.0 - t), dy - ey * (1.0 - t), dz - ez * (1.0 - t));
                    if qx * qx + qy * qy + qz * qz > ball * ball {
                        continue;
                    }
                }
                // Into the solid's own space: its matrix is a turn and one scale.
                let (ox, oy, oz) = (px - e(12), py - e(13), pz - e(14));
                let l = [(e(0) * ox + e(1) * oy + e(2) * oz) * inv, (e(4) * ox + e(5) * oy + e(6) * oz) * inv, (e(8) * ox + e(9) * oy + e(10) * oz) * inv];
                let (value, side) = outside_of(shape, l[0], l[1], l[2]);
                // A handle made inside the solid may stay as deep as it was made.
                let least = clear.min(self.made_outside[c * count + n] as f64 - clear) - if spared { spare / s } else { 0.0 };
                let mut face: Option<usize> = None;
                if came {
                    let (qx, qy, qz) = (self.prev[n * 3] as f64 - f(12), self.prev[n * 3 + 1] as f64 - f(13), self.prev[n * 3 + 2] as f64 - f(14));
                    let start = [(f(0) * qx + f(1) * qy + f(2) * qz) * inv_before, (f(4) * qx + f(5) * qy + f(6) * qz) * inv_before, (f(8) * qx + f(9) * qy + f(10) * qz) * inv_before];
                    face = entry_face(shape, start, l, least, value >= least);
                }
                let face = match face {
                    Some(face) => face,
                    None => {
                        if value >= least {
                            continue;
                        }
                        side
                    }
                };
                let d = face * 3;
                let dir = [shape.directions[d] as f64, shape.directions[d + 1] as f64, shape.directions[d + 2] as f64];
                let push = least - (l[0] * dir[0] + l[1] * dir[1] + l[2] * dir[2] - shape.reach[face] as f64);
                if push.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                    continue;
                }
                let (wx, wy, wz) = (dir[0] * push, dir[1] * push, dir[2] * push);
                self.at[n * 3] = (self.at[n * 3] as f64 + e(0) * wx + e(4) * wy + e(8) * wz) as f32;
                self.at[n * 3 + 1] = (self.at[n * 3 + 1] as f64 + e(1) * wx + e(5) * wy + e(9) * wz) as f32;
                self.at[n * 3 + 2] = (self.at[n * 3 + 2] as f64 + e(2) * wx + e(6) * wy + e(10) * wz) as f32;
                self.touched[n] = 1;
            }
        }
        if let Some(ground) = ground.filter(|g| g.is_finite()) {
            let floor = ground + CLEAR * self.metre;
            for n in 0..count {
                if self.held[n] == 0 && (self.at[n * 3 + 1] as f64) < floor {
                    self.at[n * 3 + 1] = floor as f32;
                    self.touched[n] = 1;
                }
            }
        }
    }

    /// THE ARMS: cloth near a probe is no further out of the body than the probe's inner side. The bound
    /// is a bowl round the way out (lowest at the probe, rising as the square of how far to the side), so
    /// it takes hold of nothing suddenly, and it's as wide as the handles are apart. `push`: the most a
    /// probe moves a handle.
    fn keep_under_arms(&mut self, push: f64) {
        let wide = self.spacing * self.scale;
        let beyond = ARM_BEYOND * self.metre;
        for probe in self.arms_step.chunks_exact(PROBE) {
            let [px, py, pz, dx, dy, dz, radius] = std::array::from_fn(|i| probe[i] as f64);
            let least = radius + CLEAR * self.metre;
            for &n in &self.under_arms {
                let i = n as usize * 3;
                let (vx, vy, vz) = (self.at[i] as f64 - px, self.at[i + 1] as f64 - py, self.at[i + 2] as f64 - pz);
                let out = vx * dx + vy * dy + vz * dz;
                let thick = least + self.depth[n as usize] as f64 * self.scale;
                // Under the bowl's lowest point already, or so far out that it isn't this arm's to press.
                if out <= -thick || out > beyond {
                    continue;
                }
                let aside = vx * vx + vy * vy + vz * vz - out * out;
                let most = aside / (2.0 * thick.max(wide)) - thick;
                if out <= most {
                    continue;
                }
                let back = push.min(out - most);
                self.at[i] = (self.at[i] as f64 - dx * back) as f32;
                self.at[i + 1] = (self.at[i + 1] as f64 - dy * back) as f32;
                self.at[i + 2] = (self.at[i + 2] as f64 - dz * back) as f32;
                self.touched[n as usize] = 1;
                self.pressed[n as usize] = 1;
            }
        }
    }

    /// Finds the skin under every handle, `t` of the way through the frame. `since`: how much of a frame
    /// ago it was last looked for; `None`: never. What's found is met half way from what was known: a
    /// handle at the edge between two folds was over one and the other by turns, and trembled.
    fn find_skin(&mut self, t: f64, most: usize, since: Option<f64>) {
        let count = self.hugs.len();
        for (which, Hug { ties, least, planes, over }) in self.hugs.iter_mut().enumerate() {
            let wide = ties.skin.spacing * self.scale;
            let (all, none) = if which + 1 == count { (SKIN_ASIDE, SKIN_BESIDE) } else { (OVER_ASIDE, OVER_BESIDE) };
            for (o, plane) in planes.chunks_exact_mut(PLANE).enumerate() {
                if ties.now[o] < 0 {
                    continue;
                }
                let i = o / TIES * 3;
                let p = [self.at[i] as f64, self.at[i + 1] as f64, self.at[i + 2] as f64];
                let old = since.filter(|_| over[o] >= 0.0).map(|since| -> [f64; 6] { std::array::from_fn(|c| (plane[c] as f64 + plane[c + 6] as f64 * since) as f32 as f64) });
                ties.now[o] = ties.skin.under(ties.now[o] as usize, ties.limb[o], least[o] as f64 * self.scale, p, t, most, plane, self.scale) as i32;
                let d: [f64; 3] = std::array::from_fn(|c| p[c] - plane[c] as f64);
                let mut way: [f64; 3] = std::array::from_fn(|c| plane[3 + c] as f64);
                let mut high = d[0] * way[0] + d[1] * way[1] + d[2] * way[2];
                let aside = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2] - high * high).max(0.0).sqrt() / wide;
                let share = ((none - aside) / (none - all)).clamp(0.0, 1.0);
                over[o] = if old.is_some() { (over[o] as f64 + share) / 2.0 } else { share } as f32;
                high -= plane[12] as f64;
                if let Some(old) = old {
                    let size = match (old[3] * old[3] + old[4] * old[4] + old[5] * old[5]).sqrt() {
                        0.0 => 1.0,
                        size => size,
                    };
                    let was_way: [f64; 3] = std::array::from_fn(|c| old[3 + c] / size);
                    let was = (p[0] - old[0]) * was_way[0] + (p[1] - old[1]) * was_way[1] + (p[2] - old[2]) * was_way[2];
                    if way[0] * was_way[0] + way[1] * was_way[1] + way[2] * was_way[2] > 0.5 && (was - high).abs() < SKIN_PUSH * self.metre {
                        let sum: [f64; 3] = std::array::from_fn(|c| way[c] + was_way[c]);
                        let both = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
                        way = sum.map(|v| v / both);
                        high = (high + was) / 2.0;
                    }
                }
                // The plane by that way out and that height, as it was at the start of the frame.
                for c in 0..3 {
                    plane[c] = (p[c] - way[c] * high - plane[6 + c] as f64 * t) as f32;
                    plane[3 + c] = (way[c] - plane[9 + c] as f64 * t) as f32;
                }
            }
        }
    }

    /// Puts every handle that's under its skin back outside it, `t` of the way through the frame; `part`
    /// of the frame is this small step. The skin stops what comes at it and carries what it runs into,
    /// and no more: a push that gave the cloth speed of its own had it trembling over skin it should lie
    /// on.
    fn keep_off_skin(&mut self, t: f64, part: f64, most: f64) {
        for Hug { least, planes, over, .. } in &self.hugs {
            for n in 0..self.count {
                if self.held[n] != 0 {
                    continue;
                }
                let i = n * 3;
                for o in n * TIES..n * TIES + TIES {
                    if over[o] <= 0.0 {
                        continue;
                    }
                    let plane = &planes[o * PLANE..o * PLANE + PLANE];
                    let d: [f64; 3] = std::array::from_fn(|c| self.at[i + c] as f64 - plane[c] as f64 - plane[6 + c] as f64 * t);
                    let way: [f64; 3] = std::array::from_fn(|c| plane[3 + c] as f64 + plane[9 + c] as f64 * t);
                    let long = (way[0] * way[0] + way[1] * way[1] + way[2] * way[2]).sqrt();
                    if long < 1e-6 {
                        continue;
                    }
                    let out = (d[0] * way[0] + d[1] * way[1] + d[2] * way[2]) / long;
                    let need = least[o] as f64 * self.scale - out;
                    if need <= 0.0 {
                        continue;
                    }
                    let push = (over[o] as f64 * need.min(most)) / long;
                    // How fast it came at the skin over this step, over what the skin did itself.
                    let came = |c: usize| (self.at[i + c] as f64 - self.prev[i + c] as f64 - plane[6 + c] as f64 * part) * way[c];
                    let into = -(came(0) + came(1) + came(2)) / (long * long);
                    let quiet = push - push.min(into.max(0.0));
                    for c in 0..3 {
                        self.at[i + c] = (self.at[i + c] as f64 + way[c] * push) as f32;
                        self.prev[i + c] = (self.prev[i + c] as f64 + way[c] * quiet) as f32;
                    }
                    self.touched[n] = 1;
                }
            }
        }
    }

    /// One small step, the body moving from `base_step_before` to `base_now` over it: `part` of the
    /// frame, up to `t` of it.
    fn substep(&mut self, h: f64, ground: Option<f64>, t: f64, part: f64) {
        let count = self.count;
        let h2 = h * h;
        let keep_body = (-self.drag * h).exp();
        let keep_air = (-AIR * h).exp();
        for n in 0..count {
            let i = n * 3;
            if self.held[n] != 0 {
                self.prev[i..i + 3].copy_from_slice(&self.at[i..i + 3]);
                self.at[i..i + 3].copy_from_slice(&self.base_now[i..i + 3]);
                continue;
            }
            // Its motion against the body's is damped; the body's own is kept, but for the air.
            let b = |a: usize| (self.base_now[i + a] as f64 - self.base_step_before[i + a] as f64) / h;
            let (bx, by, bz) = (b(0), b(1), b(2));
            let vx = (bx + (self.speed[i] as f64 - bx) * keep_body) * keep_air;
            let vy = (by + (self.speed[i + 1] as f64 - by) * keep_body) * keep_air - self.fall * h;
            let vz = (bz + (self.speed[i + 2] as f64 - bz) * keep_body) * keep_air;
            self.prev[i..i + 3].copy_from_slice(&self.at[i..i + 3]);
            self.at[i] = (self.at[i] as f64 + vx * h) as f32;
            self.at[i + 1] = (self.at[i + 1] as f64 + vy * h) as f32;
            self.at[i + 2] = (self.at[i + 2] as f64 + vz * h) as f32;
        }

        // SOLIDS first too: the cloth's own limits then work from outside the body.
        self.push_out_of_solids(Solids::Step, ground, true);
        self.keep_off_skin(t, part, SKIN_PUSH * self.metre);

        // STRETCH and BEND (XPBD: a compliance each, one pass a step).
        let pair = |at: &mut [f32], held: &[u8], a: usize, b: usize, rest: f64, alpha: f64, buckle: bool| {
            let wa = if held[a] != 0 { 0.0 } else { 1.0 };
            let wb = if held[b] != 0 { 0.0 } else { 1.0 };
            if wa + wb == 0.0 {
                return;
            }
            let (ia, ib) = (a * 3, b * 3);
            let dx = at[ia] as f64 - at[ib] as f64;
            let dy = at[ia + 1] as f64 - at[ib + 1] as f64;
            let dz = at[ia + 2] as f64 - at[ib + 2] as f64;
            let long = (dx * dx + dy * dy + dz * dz).sqrt();
            if long < 1e-12 {
                return;
            }
            let mut c = long - rest;
            if buckle && c < 0.0 {
                c = long - rest * BUCKLE;
                if c >= 0.0 {
                    return;
                }
            }
            let lambda = -c / (wa + wb + alpha / h2);
            let k = lambda / long;
            at[ia] = (at[ia] as f64 + wa * k * dx) as f32;
            at[ia + 1] = (at[ia + 1] as f64 + wa * k * dy) as f32;
            at[ia + 2] = (at[ia + 2] as f64 + wa * k * dz) as f32;
            at[ib] = (at[ib] as f64 - wb * k * dx) as f32;
            at[ib + 1] = (at[ib + 1] as f64 - wb * k * dy) as f32;
            at[ib + 2] = (at[ib + 2] as f64 - wb * k * dz) as f32;
        };
        for e in 0..self.edge_rest.len() {
            pair(&mut self.at, &self.held, self.edges[e * 2] as usize, self.edges[e * 2 + 1] as usize, self.edge_rest[e] as f64 * self.scale, self.stretch_alpha, true);
        }
        for k in 0..self.bend_rest.len() {
            pair(&mut self.at, &self.held, self.bends[k * 2] as usize, self.bends[k * 2 + 1] as usize, self.bend_rest[k] as f64 * self.scale, self.bend_alpha, false);
        }

        // TETHER to the handle that holds it, and ANCHOR near where the bones carry it.
        let cap = if self.max_distance > 0.0 { self.max_distance } else { f64::INFINITY };
        for n in 0..count {
            if self.held[n] != 0 {
                continue;
            }
            let i = n * 3;
            let along = self.along[n] as f64 * self.scale;
            let anchor = self.anchor[n];
            if anchor >= 0 && along.is_finite() {
                let j = anchor as usize * 3;
                let (x, y, z) = (self.at[j] as f64, self.at[j + 1] as f64, self.at[j + 2] as f64);
                clamp_within(&mut self.at, i, x, y, z, along * TETHER);
            }
            let base = [self.base_now[i] as f64, self.base_now[i + 1] as f64, self.base_now[i + 2] as f64];
            let free = self.freedom.as_ref().map_or(1.0, |f| f[n] as f64);
            if free < 1.0 {
                let pull = freedom_pull(free, h);
                for a in 0..3 {
                    self.at[i + a] = (self.at[i + a] as f64 + (base[a] - self.at[i + a] as f64) * pull) as f32;
                }
            }
            let reach = cap.min(if along.is_finite() { along * FREE } else { cap }) * free;
            if reach.is_finite() {
                clamp_within(&mut self.at, i, base[0], base[1], base[2], reach);
            }
        }

        // THE ARMS, then the SOLIDS: cloth pressed by a hand stops at the skin, give or take a hull's
        // hollows.
        self.touched.fill(0);
        self.keep_under_arms(ARM_PUSH * self.metre);
        self.push_out_of_solids(Solids::Step, ground, false);
        self.keep_off_skin(t, part, SKIN_PUSH * self.metre);
        self.keep_under_arms(ARM_GIVE * self.metre);

        // Speeds from where each went; a touch takes some of its sliding against the body.
        for n in 0..count {
            let i = n * 3;
            for a in 0..3 {
                self.speed[i + a] = ((self.at[i + a] as f64 - self.prev[i + a] as f64) / h) as f32;
            }
            if self.touched[n] != 0 && self.grip > 0.0 {
                for a in 0..3 {
                    let b = (self.base_now[i + a] as f64 - self.base_step_before[i + a] as f64) / h;
                    self.speed[i + a] = (b + (self.speed[i + a] as f64 - b) * (1.0 - self.grip)) as f32;
                }
            }
        }
    }

    /// Each handle's turn from where the bones carry it: the rotation that best takes its neighbours
    /// there to where they are (Müller et al. 2016, warm-started from the last frame's).
    fn turn_all(&mut self, base: &[f32]) {
        for n in 0..self.count {
            let q = n * 4;
            if self.held[n] != 0 {
                self.turn[q..q + 4].copy_from_slice(&[0.0, 0.0, 0.0, 1.0]);
                continue;
            }
            let mut a = [0f64; 9]; // a[row * 3 + col]
            let i = n * 3;
            for k in self.neighbour_start[n]..self.neighbour_start[n + 1] {
                let j = self.neighbour_list[k as usize] as usize * 3;
                let c = [self.at[j] as f64 - self.at[i] as f64, self.at[j + 1] as f64 - self.at[i + 1] as f64, self.at[j + 2] as f64 - self.at[i + 2] as f64];
                let b = [base[j] as f64 - base[i] as f64, base[j + 1] as f64 - base[i + 1] as f64, base[j + 2] as f64 - base[i + 2] as f64];
                for row in 0..3 {
                    for col in 0..3 {
                        a[row * 3 + col] += c[row] * b[col];
                    }
                }
            }
            let [a00, a01, a02, a10, a11, a12, a20, a21, a22] = a;
            let (mut x, mut y, mut z, mut w) = (self.turn[q] as f64, self.turn[q + 1] as f64, self.turn[q + 2] as f64, self.turn[q + 3] as f64);
            for _ in 0..TURN_PASSES {
                let r00 = 1.0 - 2.0 * (y * y + z * z);
                let r10 = 2.0 * (x * y + w * z);
                let r20 = 2.0 * (x * z - w * y);
                let r01 = 2.0 * (x * y - w * z);
                let r11 = 1.0 - 2.0 * (x * x + z * z);
                let r21 = 2.0 * (y * z + w * x);
                let r02 = 2.0 * (x * z + w * y);
                let r12 = 2.0 * (y * z - w * x);
                let r22 = 1.0 - 2.0 * (x * x + y * y);
                let ox = r10 * a20 - r20 * a10 + (r11 * a21 - r21 * a11) + (r12 * a22 - r22 * a12);
                let oy = r20 * a00 - r00 * a20 + (r21 * a01 - r01 * a21) + (r22 * a02 - r02 * a22);
                let oz = r00 * a10 - r10 * a00 + (r01 * a11 - r11 * a01) + (r02 * a12 - r12 * a02);
                let dot = (r00 * a00 + r10 * a10 + r20 * a20 + r01 * a01 + r11 * a11 + r21 * a21 + r02 * a02 + r12 * a12 + r22 * a22).abs();
                let (wx, wy, wz) = (ox / (dot + 1e-20), oy / (dot + 1e-20), oz / (dot + 1e-20));
                let angle = (wx * wx + wy * wy + wz * wz).sqrt();
                if angle < 1e-7 {
                    break;
                }
                let half = angle.min(std::f64::consts::FRAC_PI_2) / 2.0;
                let s = half.sin() / angle;
                let (dx, dy, dz, dw) = (wx * s, wy * s, wz * s, half.cos());
                let nx = dw * x + dx * w + dy * z - dz * y;
                let ny = dw * y + dy * w + dz * x - dx * z;
                let nz = dw * z + dz * w + dx * y - dy * x;
                let nw = dw * w - dx * x - dy * y - dz * z;
                let mut size = (nx * nx + ny * ny + nz * nz + nw * nw).sqrt();
                if size == 0.0 {
                    size = 1.0;
                }
                x = nx / size;
                y = ny / size;
                z = nz / size;
                w = nw / size;
            }
            self.turn[q] = x as f32;
            self.turn[q + 1] = y as f32;
            self.turn[q + 2] = z as f32;
            self.turn[q + 3] = w as f32;
        }
    }

    /// Puts the cloth on the body, hanging and still. `arms`: as [`XpbdSim::step`].
    pub fn reset(&mut self, base: &[f32], solids: &[f32], ground: Option<f64>, arms: Option<&[f32]>) {
        self.scale = self.scale_now(base);
        self.at.copy_from_slice(base);
        self.prev.copy_from_slice(base);
        self.speed.fill(0.0);
        self.base_before.copy_from_slice(base);
        let n = self.solids_before.len();
        self.solids_before.copy_from_slice(&solids[..n]);
        for q in self.turn.chunks_exact_mut(4) {
            q.copy_from_slice(&[0.0, 0.0, 0.0, 1.0]);
        }
        self.pressed.fill(0);
        let arms = arms.filter(|_| !self.arms_step.is_empty());
        if let Some(arms) = arms {
            self.arms_before.copy_from_slice(arms);
            self.arms_step.copy_from_slice(arms);
            self.keep_under_arms(f64::INFINITY);
        }
        self.push_out_of_solids(Solids::Reset, ground, true);
        // Over the skin it was made over, wherever that is in this pose.
        for Hug { ties, .. } in &mut self.hugs {
            ties.now.copy_from_slice(&ties.made);
        }
        if !self.hugs.is_empty() {
            for _ in 0..3 {
                self.find_skin(1.0, 24, None);
                self.keep_off_skin(1.0, 0.0, f64::INFINITY);
            }
        }
        if arms.is_some() {
            self.keep_under_arms(ARM_GIVE * self.metre);
        }
        // Where it's put is where it starts: no speed from being put there.
        if arms.is_some() || !self.hugs.is_empty() {
            self.prev.copy_from_slice(&self.at);
        }
        self.started = true;
    }

    /// Advances the cloth `dt` seconds to a new pose. `base`: where the bones carry each handle now;
    /// `solids`: each solid's own-space-to-scene matrix now (sixteen each, column-major); `ground`:
    /// how high the ground is, if anywhere; `arms`: the arms' probes now (`ClothArms::read`), where the
    /// cloth was made with them.
    pub fn step(&mut self, dt: f64, base: &[f32], solids: &[f32], ground: Option<f64>, arms: Option<&[f32]>) {
        if !self.started {
            self.reset(base, solids, ground, arms);
            return;
        }
        if dt.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return;
        }
        let mut jumped = 0.0f64;
        for i in (0..self.count * 3).step_by(3) {
            jumped = jumped.max((base[i] as f64 - self.base_before[i] as f64).powi(2) + (base[i + 1] as f64 - self.base_before[i + 1] as f64).powi(2) + (base[i + 2] as f64 - self.base_before[i + 2] as f64).powi(2));
        }
        if jumped.sqrt() > JUMP * self.metre {
            self.reset(base, solids, ground, arms);
            return;
        }
        self.scale = self.scale_now(base);
        let span = dt.min(LONGEST_FRAME);
        let steps = ((span / STEP - 1e-6).ceil() as usize).clamp(1, STEPS_MOST);
        let h = span / steps as f64;
        let solid_len = self.solids_before.len();
        self.pressed.fill(0);
        for Hug { ties, .. } in &mut self.hugs {
            let before = &self.base_before;
            ties.seek(&self.at, |n| std::array::from_fn(|c| base[n * 3 + c] as f64 - before[n * 3 + c] as f64), self.scale);
        }
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            if k == 1 {
                self.base_step_before.copy_from_slice(&self.base_before);
            } else {
                self.base_step_before.copy_from_slice(&self.base_now);
            }
            for i in 0..self.count * 3 {
                self.base_now[i] = (self.base_before[i] as f64 + (base[i] as f64 - self.base_before[i] as f64) * t) as f32;
            }
            if k == 1 {
                self.solids_step_before.copy_from_slice(&self.solids_before);
            } else {
                self.solids_step_before.copy_from_slice(&self.solids_step);
            }
            for i in 0..solid_len {
                self.solids_step[i] = (self.solids_before[i] as f64 + (solids[i] as f64 - self.solids_before[i] as f64) * t) as f32;
            }
            if let Some(arms) = arms {
                for (step, (before, now)) in self.arms_step.iter_mut().zip(self.arms_before.iter().zip(arms)) {
                    *step = (*before as f64 + (*now as f64 - *before as f64) * t) as f32;
                }
            }
            // The skin under each handle: at the start of the frame, and again half way through a long one.
            if !self.hugs.is_empty() && (k == 1 || (steps >= 6 && k == (steps >> 1) + 1)) {
                let from = (k - 1) as f64 / steps as f64;
                self.find_skin(from, 8, Some(if k == 1 { 1.0 } else { from }));
            }
            self.substep(h, ground, t, 1.0 / steps as f64);
        }
        self.base_before.copy_from_slice(base);
        self.solids_before.copy_from_slice(&solids[..solid_len]);
        if let Some(arms) = arms.filter(|_| !self.arms_before.is_empty()) {
            self.arms_before.copy_from_slice(arms);
        }
        self.turn_all(base);
    }
}

/// Which matrices the solids are pushed out against.
#[derive(Clone, Copy)]
enum Solids {
    /// Where they are, with no start (a reset): out by the nearest side.
    Reset,
    /// Where they are in this small step, against where they were at its start.
    Step,
}

#[cfg(test)]
mod tests {
    use super::super::rig::{self, RigInput};
    use super::*;

    fn identity() -> [f32; 16] {
        [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]
    }

    fn hanging_sheet() -> (rig::ClothRig, Vec<f32>) {
        let (columns, rows, gap) = (24usize, 30usize, 0.01f64);
        let mut points = Vec::new();
        let mut pinned = Vec::new();
        for row in 0..rows {
            for column in 0..columns {
                points.extend([(column as f64 * gap - 0.12) as f32, (1.0 - row as f64 * gap) as f32, 0.1]);
                pinned.push(u8::from(row as f64 * gap < 0.05));
            }
        }
        let n = pinned.len();
        let mut weights = vec![0f32; n * 4];
        for i in 0..n {
            weights[i * 4] = 1.0;
        }
        let index = vec![0u16; n * 4];
        let rig = rig::build(&RigInput { points: &points, skin_index: &index, skin_weight: &weights, pinned: &pinned, spacing: 0.036, most: 640, trunk: Some(&[1]), carrier: Some(&[0]) });
        assert!(rig.held.contains(&1) && rig.held.contains(&0));
        let base = rig.rest.clone();
        (rig, base)
    }

    fn feel() -> ClothFeel {
        ClothFeel { metre: 1.0, stiffness: 0.85, bending: 0.2, damping: 0.15, friction: 0.3, gravity: 1.0, g: 9.81, max_distance: 0.0 }
    }

    #[test]
    fn still_cloth_stays_where_the_body_carries_it() {
        let (rig, base) = hanging_sheet();
        let mut sim = XpbdSim::new(&rig, &feel(), Vec::new(), 1.0, None, None, Vec::new());
        sim.reset(&base, &[], None, None);
        for _ in 0..120 {
            sim.step(1.0 / 60.0, &base, &[], None, None);
        }
        // Gravity pulls, the anchor holds: nothing drifts further than its reach.
        for n in 0..rig.count {
            let d = ((sim.at[n * 3] - base[n * 3]).powi(2) + (sim.at[n * 3 + 1] - base[n * 3 + 1]).powi(2) + (sim.at[n * 3 + 2] - base[n * 3 + 2]).powi(2)).sqrt();
            let reach = if rig.held[n] == 1 { 1e-6 } else { rig.along[n] * 0.9 + 1e-4 };
            assert!(d <= reach, "handle {n} moved {d} past {reach}");
        }
        assert!(sim.at.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn a_solid_keeps_cloth_out() {
        let (rig, base) = hanging_sheet();
        // A ball in front of the sheet's lower half, pushed back through it over a second.
        let directions = solid_directions(64);
        let mut ball = Vec::new();
        for i in 0..200 {
            let d = solid_directions(200);
            ball.extend([d[i * 3] as f64 * 0.06, d[i * 3 + 1] as f64 * 0.06, d[i * 3 + 2] as f64 * 0.06]);
        }
        let shape = solid_from_points(&ball, &directions, 0.0);
        let mut sim = XpbdSim::new(&rig, &feel(), vec![shape.clone()], 1.0, None, None, Vec::new());
        let mut at = identity();
        at[12] = 0.0;
        at[13] = 0.85;
        at[14] = 0.3;
        // Fitted where it starts: well outside.
        let places: Vec<f32> = (0..rig.count).flat_map(|n| [rig.rest[n * 3], rig.rest[n * 3 + 1] - 0.85, rig.rest[n * 3 + 2] - 0.3]).collect();
        sim.fit(0, &places);
        sim.reset(&base, &at, None, None);
        for frame in 0..90 {
            at[14] = 0.3 - 0.4 * (frame as f32 / 60.0).min(1.0);
            sim.step(1.0 / 60.0, &base, &at, None, None);
        }
        // No free handle is inside the ball (its sides, less what it may stand in by).
        for n in 0..rig.count {
            if rig.held[n] == 1 {
                continue;
            }
            let (value, _) = outside_of(&shape, sim.at[n * 3] as f64 - at[12] as f64, sim.at[n * 3 + 1] as f64 - at[13] as f64, sim.at[n * 3 + 2] as f64 - at[14] as f64);
            assert!(value > -0.002, "handle {n} is {value} inside");
        }
    }

    /// Writes the rig and where the cloth ends up for the scene `a_solid_keeps_cloth_out` runs, as
    /// JSON to `Z3D_OUTFIT_DUMP`, for comparing with Zetta's own solver run on the same scene.
    #[test]
    #[ignore = "writes a file to compare with Zetta's solver; run by hand"]
    fn dump_for_comparing_with_zetta() {
        let Ok(path) = std::env::var("Z3D_OUTFIT_DUMP") else { return };
        let (rig, base) = hanging_sheet();
        let directions = solid_directions(64);
        let d200 = solid_directions(200);
        let ball: Vec<f64> = (0..200).flat_map(|i| [d200[i * 3] as f64 * 0.06, d200[i * 3 + 1] as f64 * 0.06, d200[i * 3 + 2] as f64 * 0.06]).collect();
        let shape = solid_from_points(&ball, &directions, 0.0);
        let mut sim = XpbdSim::new(&rig, &feel(), vec![shape], 1.0, None, None, Vec::new());
        let mut at = identity();
        at[13] = 0.85;
        at[14] = 0.3;
        let places: Vec<f32> = (0..rig.count).flat_map(|n| [rig.rest[n * 3], (rig.rest[n * 3 + 1] as f64 - 0.85) as f32, (rig.rest[n * 3 + 2] as f64 - 0.3) as f32]).collect();
        sim.fit(0, &places);
        sim.reset(&base, &at, None, None);
        for frame in 0..90 {
            at[14] = (0.3 - 0.4 * (frame as f64 / 60.0).min(1.0)) as f32;
            sim.step(1.0 / 60.0, &base, &at, None, None);
        }
        let out = serde_json::json!({ "count": rig.count, "held": rig.held, "edges": rig.edges, "along": rig.along, "anchor": rig.anchor, "near": rig.near, "weights": rig.weights, "at": sim.at, "turn": sim.turn });
        std::fs::write(path, out.to_string()).unwrap();
    }

    /// The frontend's sheet: 7 × 7 handles 0.1 apart in the x-y plane, its top row held.
    const SIDE: usize = 7;
    const ALL: usize = SIDE * SIDE;
    const GAP: f64 = 0.1;

    fn sheet() -> ClothRig {
        let mut rig = ClothRig { count: ALL, bones: vec![0; ALL * 4], shares: vec![0.0; ALL * 4], depth: vec![0.0; ALL], hang: vec![0.0; ALL], spacing: GAP, ..ClothRig::default() };
        for n in 0..ALL {
            let (row, col) = (n / SIDE, n % SIDE);
            rig.rest.extend([(col as f64 * GAP) as f32, (1.0 - row as f64 * GAP) as f32, 0.0]);
            rig.held.push(u8::from(row == 0));
            rig.along.push((row as f64 * GAP) as f32);
            rig.anchor.push(if row == 0 { -1 } else { col as i32 });
            rig.parent.push(if row == 0 { -1 } else { (n - SIDE) as i32 });
            if col + 1 < SIDE {
                rig.edges.extend([n as u32, n as u32 + 1]);
            }
            if row + 1 < SIDE {
                rig.edges.extend([n as u32, (n + SIDE) as u32]);
            }
            if row > 0 {
                rig.order.push(n as u32);
            }
        }
        rig
    }

    /// An arm of one probe, out of the body along +z.
    fn probe(x: f64, y: f64, z: f64) -> [f32; 7] {
        [x as f32, y as f32, z as f32, 0.0, 0.0, 1.0, 0.02]
    }

    fn cuboid(half: [f64; 3]) -> Solid {
        let [x, y, z] = half.map(|v| v as f32);
        Solid {
            directions: vec![1., 0., 0., -1., 0., 0., 0., 1., 0., 0., -1., 0., 0., 0., 1., 0., 0., -1.],
            reach: vec![x, x, y, y, z, z],
            centre: [0.0; 3],
            radius: (half[0].powi(2) + half[1].powi(2) + half[2].powi(2)).sqrt(),
        }
    }

    /// Runs the sheet with an arm going from `from` to `arm` over a third of a second; the most any
    /// handle moved in one frame comes back too.
    fn with_arm(arm: [f32; 7], from: [f32; 7], over: usize, frames: usize, solid: Option<(Solid, [f32; 3], u8)>) -> (XpbdSim, ClothRig, f32) {
        let rig = sheet();
        let feel = ClothFeel { stiffness: 0.9, damping: 0.3, friction: 0.5, ..feel() };
        let mut at = Vec::new();
        let mut of_arm = Vec::new();
        let mut shapes = Vec::new();
        if let Some((shape, place, arms)) = solid {
            at.extend(identity());
            at[12..15].copy_from_slice(&place);
            shapes.push(shape);
            of_arm.push(arms);
        }
        let solids = shapes.len();
        let mut sim = XpbdSim::new(&rig, &feel, shapes, 1.0, None, Some(UnderArms { under: vec![1; ALL], solids: of_arm, count: 1 }), Vec::new());
        for c in 0..solids {
            sim.fit(c, &[9.0; ALL * 3]);
        }
        sim.reset(&rig.rest, &at, None, Some(&from));
        let mut most = 0f32;
        for f in 1..=frames {
            let t = (f as f32 / over as f32).min(1.0);
            let now: [f32; 7] = std::array::from_fn(|i| from[i] + (arm[i] - from[i]) * t);
            let before = sim.at.clone();
            sim.step(1.0 / 60.0, &rig.rest, &at, None, Some(&now));
            most = most.max(furthest(&sim.at, &before));
        }
        (sim, rig, most)
    }

    fn furthest(a: &[f32], b: &[f32]) -> f32 {
        a.chunks_exact(3).zip(b.chunks_exact(3)).map(|(a, b)| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()).fold(0.0, f32::max)
    }

    /// How far out the sheet is at a place between four handles: where a finger would come through.
    fn between(at: &[f32], row: usize, col: usize) -> f32 {
        [0, 1, SIDE, SIDE + 1].iter().map(|k| at[(row * SIDE + col + k) * 3 + 2]).sum::<f32>() / 4.0
    }

    #[test]
    fn cloth_stays_on_the_bodys_side_of_a_hand() {
        // A finger that comes in between two handles, and a hand the cloth began over.
        let (sim, ..) = with_arm(probe(0.35, 0.65, -0.08), probe(0.35, 0.65, 0.1), 20, 60, None);
        assert!(between(&sim.at, 3, 3) < -0.08);
        let (sim, ..) = with_arm(probe(0.35, 0.65, -0.06), probe(0.35, 0.65, -0.06), 20, 40, None);
        assert!(between(&sim.at, 3, 3) < -0.06);
    }

    #[test]
    fn an_arm_takes_hold_of_cloth_without_a_jump() {
        // Suddenly behind the sheet: under it within a few frames, none of them a leap.
        let (sim, _, most) = with_arm(probe(0.35, 0.65, -0.08), probe(0.35, 0.65, 1.0), 1, 30, None);
        assert!(between(&sim.at, 3, 3) < -0.08);
        assert!(most < 0.08, "{most}");
    }

    #[test]
    fn an_arm_leaves_far_cloth_and_cloth_beside_it_alone() {
        for arm in [probe(0.3, 0.6, -0.4), probe(0.9, 0.6, -0.05)] {
            let (sim, rig, _) = with_arm(arm, arm, 20, 30, None);
            assert!(furthest(&sim.at, &rig.rest) < 0.02);
        }
    }

    #[test]
    fn an_arm_presses_cloth_only_a_little_way_into_the_body() {
        let body = (cuboid([1.0, 1.0, 0.1]), [0.35, 0.65, -0.13], 0);
        let (sim, ..) = with_arm(probe(0.35, 0.65, -0.2), probe(0.35, 0.65, 0.05), 20, 60, Some(body));
        assert!((SIDE..ALL).all(|n| sim.at[n * 3 + 2] > -0.03 - 0.02 - 1e-4));
    }

    #[test]
    fn an_arms_own_solid_doesnt_push_the_cloth_under_it() {
        // It lies behind the sheet and reaches through it: as a solid it would push the sheet out, over itself.
        let arm = probe(0.35, 0.65, -0.05);
        let (sim, ..) = with_arm(arm, arm, 20, 30, Some((cuboid([0.05, 0.05, 0.08]), [0.35, 0.65, -0.05], 1)));
        assert!(between(&sim.at, 3, 3) < -0.05);
    }

    /// Replays a run recorded from the three.js template's outfit runtime (`run.json` and `run.bin` in the
    /// folder `Z3D_OUTFIT_RUN`: the skeleton and each solver as it was made, then every call's numbers and
    /// what came of it) through this solver and `arms.rs`, and says how far apart the two ever are.
    #[test]
    #[ignore = "needs a recorded run; run by hand"]
    fn replay_a_run_recorded_from_three_js() {
        use super::super::arms::{self, Nodes};
        use serde_json::Value;
        let Ok(folder) = std::env::var("Z3D_OUTFIT_RUN") else { return };
        let run: Value = serde_json::from_slice(&std::fs::read(format!("{folder}/run.json")).unwrap()).unwrap();
        let num = |v: &Value| v.as_f64().unwrap_or(f64::INFINITY);
        let nums = |v: &Value| v.as_array().unwrap().iter().map(num).collect::<Vec<f64>>();
        let floats = |v: &Value| nums(v).into_iter().map(|v| v as f32).collect::<Vec<f32>>();
        let bytes = |v: &Value| nums(v).into_iter().map(|v| v as u8).collect::<Vec<u8>>();
        let node = |v: f64| (v >= 0.0).then_some(v as usize);

        // THE ARMS, found from the names alone.
        let names: Vec<&str> = run["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
        let parents = nums(&run["parents"]).into_iter().map(node).collect();
        let bone = run["bone"].as_array().unwrap().iter().map(|b| b.as_bool().unwrap()).collect();
        let nodes = Nodes::new(names.iter().copied(), parents, bone);
        let joints: Vec<Option<usize>> = nums(&run["joints"]).into_iter().map(node).collect();
        let place = |places: &[f64], n: usize| [places[n * 3], places[n * 3 + 1], places[n * 3 + 2]];
        let built = nums(&run["built"]);
        let first = &run["sims"][0];
        let found = arms::find(&nodes, &joints, &|n| place(&built, n), num(&first["feel"]["metre"])).unwrap();
        let rest_of = |n: usize| {
            let at = joints.iter().position(|j| *j == Some(n))?;
            let m: [f64; 16] = nums(&run["inverses"][at]).try_into().unwrap();
            Some(bevy::math::DMat4::from_cols_array(&m).inverse().w_axis.truncate().to_array())
        };

        let mut sims: Vec<(XpbdSim, usize)> = Vec::new();
        for made in run["sims"].as_array().unwrap() {
            let (r, f) = (&made["rig"], &made["feel"]);
            let ints = |k: &str| nums(&r[k]);
            let rig = ClothRig {
                count: num(&r["count"]) as usize,
                rest: floats(&r["rest"]),
                bones: ints("bones").into_iter().map(|v| v as u16).collect(),
                shares: floats(&r["shares"]),
                held: bytes(&r["held"]),
                edges: ints("edges").into_iter().map(|v| v as u32).collect(),
                along: floats(&r["along"]),
                anchor: ints("anchor").into_iter().map(|v| v as i32).collect(),
                parent: ints("parent").into_iter().map(|v| v as i32).collect(),
                order: ints("order").into_iter().map(|v| v as u32).collect(),
                depth: floats(&r["depth"]),
                hang: floats(&r["hang"]),
                spacing: num(&r["spacing"]),
                ..ClothRig::default()
            };
            let feel = ClothFeel {
                metre: num(&f["metre"]),
                stiffness: num(&f["stiffness"]),
                bending: num(&f["bending"]),
                damping: num(&f["damping"]),
                friction: num(&f["friction"]),
                gravity: num(&f["gravity"]),
                g: num(&f["g"]),
                max_distance: num(&f["maxDistance"]),
            };
            let shapes: Vec<Solid> = made["solids"].as_array().unwrap().iter().map(|s| Solid { directions: floats(&s["directions"]), reach: floats(&s["reach"]), centre: nums(&s["centre"]).try_into().unwrap(), radius: num(&s["radius"]) }).collect();
            let under = found.under(&rig, &joints, &rest_of);
            assert_eq!(under, made["arms"].is_object().then(|| bytes(&made["arms"]["under"])), "the handles under the arms");
            let arms = under.map(|under| UnderArms { under, solids: bytes(&made["arms"]["solids"]), count: found.count });
            assert_eq!(arms.as_ref().map(|a| a.count as u64), made["arms"]["count"].as_u64(), "how many probes");
            let solids = shapes.len();
            let freedom = made["freedom"].is_array().then(|| floats(&made["freedom"]));
            let mut sim = XpbdSim::new(&rig, &feel, shapes, num(&made["unit"]), freedom, arms, Vec::new());
            for (c, places) in made["fits"].as_array().unwrap().iter().enumerate() {
                sim.fit(c, &floats(places));
            }
            sims.push((sim, solids));
        }

        let raw = std::fs::read(format!("{folder}/run.bin")).unwrap();
        let mut raw = raw.chunks_exact(8).map(|b| f64::from_le_bytes(b.try_into().unwrap()));
        let mut take = |n: usize| raw.by_ref().take(n).collect::<Vec<f64>>();
        let single = |v: Vec<f64>| v.into_iter().map(|v| v as f32).collect::<Vec<f32>>();
        let gap = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        let (mut events, mut resets, mut probes_off, mut at_off, mut turn_off) = (0, 0, 0f32, 0f32, 0f32);
        loop {
            let head = take(4);
            let [id, kind, dt, ground] = head[..] else { break };
            let (sim, solids) = &mut sims[id as usize];
            let places = take(names.len() * 3);
            let base = single(take(sim.count * 3));
            let solids_now = single(take(*solids * 16));
            let probes = sim.arms.as_ref().map(|a| a.count * PROBE);
            let theirs = probes.map(|n| single(take(n)));
            let (at, turn) = (single(take(sim.count * 3)), single(take(sim.count * 4)));
            // The probes as `arms.rs` reads them, and the solver run on those.
            let ours = probes.map(|n| {
                let mut now = vec![0f32; n];
                found.read(&nodes, &|n| place(&places, n), &mut now);
                now
            });
            if let (Some(ours), Some(theirs)) = (&ours, &theirs) {
                probes_off = probes_off.max(gap(ours, theirs));
            }
            let ground = ground.is_finite().then_some(ground);
            if kind == 0.0 {
                resets += 1;
                sim.reset(&base, &solids_now, ground, ours.as_deref());
            } else {
                sim.step(dt, &base, &solids_now, ground, ours.as_deref());
            }
            events += 1;
            at_off = at_off.max(gap(&sim.at, &at));
            turn_off = turn_off.max(gap(&sim.turn, &turn));
        }
        println!("{events} calls ({resets} resets): probes {probes_off:e} apart at most, handles {at_off:e} m, turns {turn_off:e}");
        assert!(events > 0 && probes_off < 1e-5 && at_off < 1e-3, "the two solvers have come apart");
    }

    #[test]
    fn freedom_pulls_harder_the_less_free() {
        assert_eq!(freedom_pull(1.0, 0.01), 0.0);
        assert_eq!(freedom_pull(0.01, 0.01), 1.0);
        assert!(freedom_pull(0.3, 0.01) > freedom_pull(0.7, 0.01));
        assert!(held_point(Some(0.01), false) && !held_point(Some(0.5), true) && held_point(Some(1.0), true) && held_point(None, true));
    }
}
