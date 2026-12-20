//! z3d's own cloth solver: Jolt's cloth (the constraints its
//! `SoftBodySharedSettings::CreateConstraints` makes and the update in its
//! `SoftBodyMotionProperties`; Jolt 5.7.0, MIT, by Jorrit Rouwe), written again in Rust.
//!
//! It simulates cloth where Jolt isn't the game's physics engine, and it is what the GPU
//! solver (`solver.wesl`) is checked against: the shader runs the passes of [`Solver::run`]
//! in the same order on the same data, so what changes here changes there too.
//!
//! A step, as Jolt does it: every free particle gets the plane of the nearest collider, once.
//! Then the step is cut into `iterations` small steps. Each moves the particles by their
//! velocities, runs every constraint once (folds, joints, edges, tethers), takes each
//! particle's new velocity from how far it got, and pushes it off its plane.
//!
//! One thing here Jolt's cloth doesn't have: a cloth can keep off itself ([`Job::self_distance`]).
//! A step starts by listing, for each free particle, the others near it (found through a
//! grid of cells), leaving out those that are nearer than that distance at rest: those are
//! its neighbours along the cloth, which its edges keep apart. Each small step then ends by
//! moving apart listed particles that are nearer each other than the distance. As with
//! shapes, the move adds no velocity, and what the two had towards each other is taken away.
//!
//! What differs from Jolt:
//! - Constraints run colour by colour: no two of a colour move the same particle, so a GPU
//!   runs a whole colour at once. (Jolt orders them by how far they are from held particles,
//!   within patches of 64 particles; here that is the order within a colour and the order
//!   colours are handed out in. Under a heavy load, wind several times the cloth's weight
//!   pressing it on a shape, this leaves the cloth a few percent more stretched than Jolt's
//!   order does. One sweep over the whole cloth in Jolt's order was tried and stretches far
//!   more there.)
//! - It collides with the shapes it is given (a cloth's own colliders), not with the physics
//!   world, and pushes nothing back.
//! - Particles are kept against an origin that follows the cloth, so it is as exact far from
//!   the middle of the world as in it.
//! - Bouncing off shapes is left out (cloth files have no setting for it).

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use bevy::math::{Affine3A, Mat4, Quat, Vec3, Vec4};

use super::colliders::Shape;
use super::model::ClothModel;
use super::wind::{FacePush, SETTLE_SPEED, Wind};

/// No particle.
pub const NONE: u32 = u32::MAX;
/// No limit on a distance.
pub const FREE: f32 = f32::MAX;
/// Metres the cloth's root may get from the origin before the origin moves to it.
const RECENTRE: f32 = 16.0;

/// How a cloth resists bending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bend {
    None,
    /// An edge between the far corners of each two triangles that share a side.
    Distance,
    /// The angle between each two triangles that share a side, kept as it was at rest.
    Dihedral,
}

/// What a tether measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tie {
    None,
    Straight,
    Along,
}

/// What the constraints are made from.
pub struct Setup<'a> {
    pub rest: &'a [Vec3],
    pub inv_mass: &'a [f32],
    pub faces: &'a [[u32; 3]],
    /// Jolt's compliances (0 is rigid): along edges, across quads, and for bending.
    pub compliance: f32,
    pub shear_compliance: f32,
    /// Negative for no bend constraints.
    pub bend_compliance: f32,
    pub bend: Bend,
    pub tether: Tie,
    /// A tether's length against the distance at rest.
    pub tether_stretch: f32,
}

/// Two particles kept a length apart.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub a: u32,
    pub b: u32,
    pub rest: f32,
    pub compliance: f32,
}

/// Two triangles kept at an angle: `v[0]` and `v[1]` are the side they share, `v[2]` and
/// `v[3]` their far corners.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fold {
    pub v: [u32; 4],
    pub angle: f32,
    pub compliance: f32,
    pub pad: [f32; 2],
}

/// A free particle kept within a length of a held one (`anchor` is [`NONE`] for no tether).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tether {
    pub anchor: u32,
    pub length: f32,
}

/// A cloth's constraints, in the order they run.
#[derive(Debug, Clone, Default)]
pub struct Constraints {
    pub edges: Vec<Edge>,
    /// Where each colour of `edges` ends.
    pub edge_colors: Vec<u32>,
    pub folds: Vec<Fold>,
    pub fold_colors: Vec<u32>,
    /// One for each particle.
    pub tethers: Vec<Tether>,
    /// The faces at each particle: `face_list[face_start[i]..face_start[i + 1]]`.
    pub face_start: Vec<u32>,
    pub face_list: Vec<u32>,
}

/// Which colours each particle's constraints have used so far.
struct Used(Vec<Vec<u64>>);

impl Used {
    fn new(count: usize) -> Used {
        Used(vec![Vec::new(); count])
    }

    fn has(&self, particle: u32, color: usize) -> bool {
        self.0[particle as usize].get(color / 64).is_some_and(|word| word & (1 << (color % 64)) != 0)
    }

    fn set(&mut self, particle: u32, color: usize) {
        let words = &mut self.0[particle as usize];
        if words.len() <= color / 64 {
            words.resize(color / 64 + 1, 0);
        }
        words[color / 64] |= 1 << (color % 64);
    }

    /// The first colour none of these particles has used, marked as used by all of them.
    fn take(&mut self, particles: &[u32]) -> usize {
        let mut color = 0;
        while particles.iter().any(|&p| self.has(p, color)) {
            color += 1;
        }
        for &p in particles {
            self.set(p, color);
        }
        color
    }
}

/// Puts `items` in colour order (keeping their order within a colour) and returns where each
/// colour ends. `moved` lists the particles an item moves.
fn by_color<T: Copy>(items: &mut Vec<T>, count: usize, moved: impl Fn(&T) -> Vec<u32>) -> Vec<u32> {
    let mut used = Used::new(count);
    let colors: Vec<usize> = items.iter().map(|item| used.take(&moved(item))).collect();
    let most = colors.iter().max().map_or(0, |c| c + 1);
    let mut sorted = Vec::with_capacity(items.len());
    let mut ends = Vec::with_capacity(most);
    for color in 0..most {
        sorted.extend(items.iter().zip(&colors).filter(|(_, c)| **c == color).map(|(item, _)| *item));
        ends.push(sorted.len() as u32);
    }
    *items = sorted;
    ends
}

/// For each particle, the nearest held one along `edges` and how far that is (`NONE` and
/// `FREE` where no held particle can be reached).
fn nearest_held(rest: &[Vec3], inv_mass: &[f32], edges: &[Edge]) -> (Vec<u32>, Vec<f32>) {
    #[derive(PartialEq)]
    struct Open(f32, u32);
    impl Eq for Open {}
    impl PartialOrd for Open {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Open {
        // The nearest first.
        fn cmp(&self, other: &Self) -> Ordering {
            other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
        }
    }
    let mut around: Vec<Vec<u32>> = vec![Vec::new(); rest.len()];
    for edge in edges {
        around[edge.a as usize].push(edge.b);
        around[edge.b as usize].push(edge.a);
    }
    let mut nearest = vec![NONE; rest.len()];
    let mut distance = vec![FREE; rest.len()];
    let mut open = BinaryHeap::new();
    for (i, weight) in inv_mass.iter().enumerate() {
        if *weight == 0.0 {
            nearest[i] = i as u32;
            distance[i] = 0.0;
            open.push(Open(0.0, i as u32));
        }
    }
    while let Some(Open(so_far, at)) = open.pop() {
        if so_far > distance[at as usize] {
            continue;
        }
        for &next in &around[at as usize] {
            let reached = so_far + rest[next as usize].distance(rest[at as usize]);
            if reached < distance[next as usize] {
                distance[next as usize] = reached;
                nearest[next as usize] = nearest[at as usize];
                open.push(Open(reached, next));
            }
        }
    }
    (nearest, distance)
}

/// The angle between two triangles on the side `x0`..`x1` with far corners `x2` and `x3`
/// (how Jolt measures it at rest).
fn rest_angle(x0: Vec3, x1: Vec3, x2: Vec3, x3: Vec3) -> f32 {
    let e0 = x1 - x0;
    let n1 = e0.cross(x2 - x0);
    let n2 = (x3 - x0).cross(e0);
    let denom = (n1.length_squared() * n2.length_squared()).sqrt();
    if denom < 1.0e-12 {
        return 0.0;
    }
    let sign = if n2.cross(n1).dot(e0) < 0.0 { -1.0 } else { 1.0 };
    sign * (n1.dot(n2) / denom).clamp(-1.0, 1.0).acos()
}

impl Constraints {
    /// Makes a cloth's constraints from its triangles, as Jolt's `CreateConstraints` does.
    pub fn build(setup: &Setup) -> Constraints {
        let (rest, inv_mass) = (setup.rest, setup.inv_mass);
        let count = rest.len();
        let free = |i: u32| inv_mass[i as usize] > 0.0;
        let bend = if setup.bend_compliance < 0.0 { Bend::None } else { setup.bend };

        // Every side of every face, sides between the same two particles next to each other.
        struct Side {
            a: u32,
            b: u32,
            /// Its face × 3 + which of the face's sides.
            slot: u32,
        }
        let mut sides = Vec::with_capacity(setup.faces.len() * 3);
        for (f, face) in setup.faces.iter().enumerate() {
            for i in 0..3 {
                let (v0, v1) = (face[i], face[(i + 1) % 3]);
                sides.push(Side { a: v0.min(v1), b: v0.max(v1), slot: (f * 3 + i) as u32 });
            }
        }
        sides.sort_by_key(|s| (s.a, s.b, s.slot));

        let mut edges: Vec<Edge> = Vec::with_capacity(sides.len());
        let mut folds: Vec<Fold> = Vec::new();
        // An edge only where one end can move.
        let mut add_edge = |a: u32, b: u32, compliance: f32| {
            if free(a) || free(b) {
                edges.push(Edge { a, b, rest: rest[a as usize].distance(rest[b as usize]), compliance });
            }
        };
        // Two triangles make a quad when they lie in a plane and their far corners are
        // square to each other, within 8 degrees.
        let tolerance = 8.0f32.to_radians();
        let (sq_sin, sq_cos) = (tolerance.sin().powi(2), tolerance.cos().powi(2));
        let at = |i: u32| rest[i as usize];
        let mut i = 0;
        while i < sides.len() {
            let e0 = &sides[i];
            let mut is_shear = false;
            let mut j = i + 1;
            while j < sides.len() && sides[j].a == e0.a && sides[j].b == e0.b {
                let e1 = &sides[j];
                j += 1;
                let f0 = setup.faces[(e0.slot / 3) as usize];
                let f1 = setup.faces[(e1.slot / 3) as usize];
                let far0 = f0[((e0.slot + 2) % 3) as usize];
                let far1 = f1[((e1.slot + 2) % 3) as usize];
                // Two triangles back to back.
                if far0 == far1 {
                    continue;
                }
                let n0 = (at(f0[2]) - at(f0[0])).cross(at(f0[1]) - at(f0[0]));
                let n1 = (at(f1[2]) - at(f1[0])).cross(at(f1[1]) - at(f1[0]));
                let facing = n0.dot(n1);
                if facing > 0.0 && facing * facing > sq_cos * n0.length_squared() * n1.length_squared() {
                    let d0 = at(far0) - at(e0.a);
                    let d1 = at(far1) - at(e0.a);
                    if d0.dot(d1).powi(2) < sq_sin * d0.length_squared() * d1.length_squared() {
                        add_edge(far0, far1, setup.shear_compliance);
                        is_shear = true;
                    }
                }
                match bend {
                    Bend::None => {}
                    Bend::Distance => {
                        if !is_shear {
                            add_edge(far0, far1, setup.bend_compliance);
                        }
                    }
                    Bend::Dihedral => {
                        if free(far0) || free(far1) {
                            let angle = rest_angle(at(e0.a), at(e0.b), at(far0), at(far1));
                            folds.push(Fold { v: [e0.a, e0.b, far0, far1], angle, compliance: setup.bend_compliance, pad: [0.0; 2] });
                        }
                    }
                }
            }
            add_edge(e0.a, e0.b, if is_shear { setup.shear_compliance } else { setup.compliance });
            i = j;
        }

        // Tethers: each free particle stays within its rest distance of the nearest held one.
        let (nearest, distance) = nearest_held(rest, inv_mass, &edges);
        let tethers = (0..count)
            .map(|v| {
                let anchor = nearest[v];
                if setup.tether == Tie::None || !free(v as u32) || anchor == NONE {
                    return Tether { anchor: NONE, length: 0.0 };
                }
                let length = match setup.tether {
                    Tie::Straight => rest[v].distance(rest[anchor as usize]),
                    _ => distance[v],
                };
                Tether { anchor, length: length * setup.tether_stretch }
            })
            .collect();

        // The order they run in: those nearest held particles first, colour by colour.
        let near = |particles: &[u32]| particles.iter().map(|&p| distance[p as usize]).fold(FREE, f32::min);
        let lowest = |particles: &[u32]| particles.iter().copied().min().unwrap_or(0);
        edges.sort_by(|x, y| near(&[x.a, x.b]).total_cmp(&near(&[y.a, y.b])).then(lowest(&[x.a, x.b]).cmp(&lowest(&[y.a, y.b]))));
        folds.sort_by(|x, y| near(&x.v).total_cmp(&near(&y.v)).then(lowest(&x.v).cmp(&lowest(&y.v))));
        let moved = |particles: &[u32]| particles.iter().copied().filter(|&p| free(p)).collect::<Vec<u32>>();
        let edge_colors = by_color(&mut edges, count, |e| moved(&[e.a, e.b]));
        let fold_colors = by_color(&mut folds, count, |f| moved(&f.v));

        // The faces at each particle (the air's push and the backstop's normals go by them).
        let mut face_start = vec![0u32; count + 1];
        for face in setup.faces {
            for &v in face {
                face_start[v as usize + 1] += 1;
            }
        }
        for v in 0..count {
            face_start[v + 1] += face_start[v];
        }
        let mut next = face_start.clone();
        let mut face_list = vec![0u32; setup.faces.len() * 3];
        for (f, face) in setup.faces.iter().enumerate() {
            for &v in face {
                face_list[next[v as usize] as usize] = f as u32;
                next[v as usize] += 1;
            }
        }
        Constraints { edges, edge_colors, folds, fold_colors, tethers, face_start, face_list }
    }

    /// The faces at a particle.
    pub fn faces_at(&self, particle: usize) -> &[u32] {
        &self.face_list[self.face_start[particle] as usize..self.face_start[particle + 1] as usize]
    }
}

/// Where a particle's joints put it for a step.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    /// Where its joints had it at the step before, and have it now (against the origin).
    pub before: Vec3,
    pub particle: u32,
    pub now: Vec3,
    /// Metres it may go from there: 0 holds it, [`FREE`] for anywhere.
    pub max_distance: f32,
    /// The way the cloth faces there (for the backstop).
    pub normal: Vec3,
    /// Metres it may go behind there ([`FREE`] for anywhere).
    pub back_stop: f32,
    /// How fast it is drawn back there, per second (0: not at all).
    pub drive: f32,
}

/// A collider for a step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub shape: Shape,
    /// Against the origin.
    pub place: Vec3,
    pub turn: Quat,
}

/// The air for a step.
#[derive(Debug, Clone, PartialEq)]
pub struct Air {
    pub wind: Wind,
    pub time: f32,
    pub drag: f32,
    pub lift: f32,
}

/// Everything one step needs.
#[derive(Debug, Clone)]
pub struct Job {
    pub dt: f32,
    pub iterations: u32,
    /// With the cloth file's `gravity` already in it.
    pub gravity: Vec3,
    pub damping: f32,
    pub friction: f32,
    /// Metres a particle keeps from a collider.
    pub thickness: f32,
    pub max_speed: f32,
    pub back_stop_radius: f32,
    /// What positions are kept against, in the world.
    pub origin: Vec3,
    /// Before anything else, every particle moves by `all` (a jump with the wearer, or the
    /// origin moving), stops if `stop`, and free ones then move by `carry`.
    pub all: Affine3A,
    pub stop: bool,
    pub carry: Vec3,
    /// A place for every particle, to start from at rest (empty: where they are).
    pub places: Vec<Vec3>,
    pub targets: Vec<Target>,
    pub colliders: Vec<Pose>,
    pub air: Option<Air>,
    /// Cloth's own friction (see `wind::settle`) against a wearer moving this fast.
    pub settle: f32,
    pub wearer_velocity: Vec3,
    /// Metres the cloth's particles keep from each other (0: it passes through itself).
    pub self_distance: f32,
}

impl Default for Job {
    fn default() -> Self {
        Job {
            dt: 1.0 / 60.0,
            iterations: 6,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            damping: 0.0,
            friction: 0.2,
            thickness: 0.0,
            max_speed: 500.0,
            back_stop_radius: 40.0,
            origin: Vec3::ZERO,
            all: Affine3A::IDENTITY,
            stop: false,
            carry: Vec3::ZERO,
            places: Vec::new(),
            targets: Vec::new(),
            colliders: Vec::new(),
            air: None,
            settle: 0.0,
            wearer_velocity: Vec3::ZERO,
            self_distance: 0.0,
        }
    }
}

/// Turns where a cloth's joints are into each step's [`Job`]: the part of driving a cloth
/// that the CPU does whichever solver runs the step.
#[derive(Debug, Clone)]
pub struct Driver {
    /// What positions are kept against, in the world.
    pub origin: Vec3,
    before: Vec<Vec3>,
    now: Vec<Vec3>,
    normals: Vec<Vec3>,
    /// The particles with a limit: held ones, and those with a reach or a backstop.
    limited: Vec<u32>,
    back_stops: bool,
    /// Whether every particle was placed at the last step (not just the limited ones).
    whole: bool,
    started: bool,
}

impl Driver {
    pub fn new(model: &ClothModel, origin: Vec3) -> Driver {
        let count = model.rest.len();
        let back_stops = model.back_stop.iter().any(|b| *b >= 0.0);
        let limited = (0..count as u32)
            .filter(|&i| model.max_distance[i as usize] >= 0.0 || model.back_stop.get(i as usize).is_some_and(|b| *b >= 0.0) || model.drive.get(i as usize).is_some_and(|d| *d > 0.0))
            .collect();
        Driver { origin, before: vec![Vec3::ZERO; count], now: vec![Vec3::ZERO; count], normals: vec![Vec3::ZERO; count], limited, back_stops, whole: false, started: false }
    }

    /// Starts a step's job. The origin moves to the cloth's root when it has got far from it.
    pub fn begin(&mut self, root: Vec3) -> Job {
        let mut job = Job::default();
        if root.distance(self.origin) > RECENTRE {
            self.move_origin(root, &mut job, Affine3A::IDENTITY, self.origin);
        }
        job.origin = self.origin;
        job
    }

    /// The cloth's wearer jumped from one place and facing to another: the cloth goes along
    /// as it hangs, at rest.
    pub fn jump(&mut self, job: &mut Job, from: (Vec3, Quat), to: (Vec3, Quat)) {
        let turned = to.1 * from.1.inverse();
        // In the world: to + turned × (place − from).
        let world = Affine3A::from_translation(to.0) * Affine3A::from_quat(turned) * Affine3A::from_translation(-from.0);
        let old = self.origin;
        self.move_origin(to.0, job, world, old);
        job.stop = true;
    }

    /// Puts the origin at `to`; `world` is how the particles move in the world meanwhile.
    fn move_origin(&mut self, to: Vec3, job: &mut Job, world: Affine3A, old: Vec3) {
        let all = Affine3A::from_translation(-to) * world * Affine3A::from_translation(old);
        job.all = all * job.all;
        for place in self.before.iter_mut().chain(&mut self.now) {
            *place = all.transform_point3(*place);
        }
        self.origin = to;
        job.origin = to;
    }

    /// Says where the joints are now. `matrices` take the cloth's rest space to the world
    /// (each joint's place × its inverse bind). `hold` keeps every particle on its joints,
    /// `hard` starts every particle there at rest, and `still` says the joints didn't move
    /// here from where they were (they jumped).
    pub fn skin(&mut self, job: &mut Job, model: &ClothModel, constraints: &Constraints, matrices: &[Mat4], hold: bool, hard: bool, still: bool) {
        let count = model.rest.len();
        let whole = hold || hard || self.back_stops;
        let place = |i: usize| {
            let rest = model.rest[i];
            let mut at = Vec3::ZERO;
            for k in 0..4 {
                let weight = model.skin_weights[i][k];
                if weight <= 0.0 {
                    break;
                }
                at += matrices[model.skin_joints[i][k] as usize].transform_point3(rest) * weight;
            }
            at - self.origin
        };
        if whole {
            for i in 0..count {
                self.before[i] = self.now[i];
                self.now[i] = place(i);
            }
        } else {
            for &i in &self.limited {
                self.before[i as usize] = self.now[i as usize];
                self.now[i as usize] = place(i as usize);
            }
        }
        // Where there is no "before" to move on from, the joints were here all along.
        if hard || still || !self.started {
            self.before.copy_from_slice(&self.now);
        } else if whole && !self.whole {
            let mut known = vec![false; count];
            for &i in &self.limited {
                known[i as usize] = true;
            }
            for i in 0..count {
                if !known[i] {
                    self.before[i] = self.now[i];
                }
            }
        }
        self.whole = whole;
        self.started = true;

        // The way the cloth faces at each particle, from the faces around it.
        if self.back_stops {
            for i in 0..count {
                let mut normal = Vec3::ZERO;
                for &f in constraints.faces_at(i) {
                    let [a, b, c] = model.faces[f as usize].map(|v| self.now[v as usize]);
                    normal += (b - a).cross(c - a).normalize_or_zero();
                }
                self.normals[i] = normal.normalize_or_zero();
            }
        }
        let target = |i: u32| {
            let at = i as usize;
            let max_distance = model.max_distance[at];
            Target {
                particle: i,
                before: self.before[at],
                now: self.now[at],
                max_distance: if hold { 0.0 } else if max_distance < 0.0 { FREE } else { max_distance },
                normal: self.normals[at],
                back_stop: model.back_stop.get(at).copied().filter(|b| *b >= 0.0).unwrap_or(FREE),
                drive: model.drive.get(at).copied().unwrap_or(0.0),
            }
        };
        job.targets = if hold { (0..count as u32).map(target).collect() } else { self.limited.iter().map(|&i| target(i)).collect() };
        if hard {
            job.places = self.now.clone();
        }
    }
}

/// A cloth simulated here.
#[derive(Debug, Clone)]
pub struct Solver {
    pub constraints: Constraints,
    faces: Vec<[u32; 3]>,
    inv_mass: Vec<f32>,
    /// Against `origin`.
    pub positions: Vec<Vec3>,
    pub velocities: Vec<Vec3>,
    /// What the positions are kept against, in the world.
    pub origin: Vec3,
    previous: Vec<Vec3>,
    /// Each free particle's collider plane for the step (a normal of nothing: none).
    planes: Vec<Vec4>,
    /// How far inside its colliders each may be (`ClothModel::slack`).
    slack: Vec<f32>,
    scratch: Vec<Vec3>,
    /// Where the particles are at rest (two that are near each other there stay so).
    rest: Vec<Vec3>,
    /// The grid a cloth keeps off itself by: the first particle in each cell, then for each
    /// particle the next one in its cell.
    grid: Vec<u32>,
    /// The cell each particle is in.
    cell: Vec<[i32; 3]>,
    /// The particles near each one for this step, [`NEAR_MOST`] apiece ([`NONE`] ends a list).
    near: Vec<u32>,
}

/// The cells in the grid of a cloth of `particles`: a power of two, at least twice as many.
pub fn grid_cells(particles: usize) -> u32 {
    (particles.max(8) * 2).next_power_of_two() as u32
}

/// Particles looked at in one cell of the grid (more than that in one cell go unseen).
pub const CELL_MOST: u32 = 64;
/// Particles listed as near one for a step (more than that near it go unseen).
pub const NEAR_MOST: usize = 24;
/// How far around a particle others are listed for a step, in the distances the cloth keeps
/// off itself by: two that start a step further apart than this don't meet in it.
pub const NEAR_REACH: f32 = 1.5;

/// The cell a place is in, for cells of `size`.
fn cell_of(place: Vec3, size: f32) -> [i32; 3] {
    (place / size).floor().to_array().map(|v| v as i32)
}

/// Where a cell is in a grid of `cells` (a power of two).
fn slot_of(cell: [i32; 3], cells: u32) -> usize {
    let [x, y, z] = cell.map(|v| v as u32);
    ((x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663) ^ z.wrapping_mul(83492791)) & (cells - 1)) as usize
}

/// A collider's plane nearest a point in its own space: how deep the point is in it
/// (negative outside), a point on the plane and its normal.
fn plane_of(shape: Shape, local: Vec3) -> (f32, Vec3, Vec3) {
    match shape {
        Shape::Sphere { radius } => {
            let distance = local.length();
            let normal = if distance > 0.0 { local / distance } else { Vec3::Y };
            (radius - distance, normal * radius, normal)
        }
        Shape::Capsule { radius, half_length } => {
            if local.y.abs() <= half_length {
                let flat = Vec3::new(local.x, 0.0, local.z);
                let distance = flat.length();
                let normal = if distance > 0.0 { flat / distance } else { Vec3::X };
                (radius - distance, normal * radius, normal)
            } else {
                let centre = Vec3::new(0.0, half_length.copysign(local.y), 0.0);
                let delta = local - centre;
                let distance = delta.length();
                let normal = delta / distance;
                (radius - distance, centre + normal * radius, normal)
            }
        }
        Shape::Box { half } => {
            let clamped = local.clamp(-half, half);
            if clamped == local {
                let delta = half - local.abs();
                let index = if delta.x <= delta.y && delta.x <= delta.z {
                    0
                } else if delta.y <= delta.z {
                    1
                } else {
                    2
                };
                let mut normal = Vec3::ZERO;
                normal[index] = 1.0f32.copysign(local[index]);
                (delta[index], normal * half, normal)
            } else {
                let out = local - clamped;
                let distance = out.length();
                (-distance, clamped, out / distance)
            }
        }
    }
}

impl Solver {
    /// A cloth at rest where `places` say (against `origin`).
    pub fn new(constraints: Constraints, model: &ClothModel, places: &[Vec3], origin: Vec3) -> Solver {
        let count = model.rest.len();
        Solver {
            constraints,
            faces: model.faces.clone(),
            inv_mass: model.inv_mass.clone(),
            positions: places.to_vec(),
            velocities: vec![Vec3::ZERO; count],
            origin,
            previous: places.to_vec(),
            planes: vec![Vec4::ZERO; count],
            slack: if model.slack.is_empty() { vec![0.0; count] } else { model.slack.clone() },
            scratch: vec![Vec3::ZERO; count],
            rest: model.rest.clone(),
            grid: Vec::new(),
            cell: Vec::new(),
            near: Vec::new(),
        }
    }

    /// Runs one step.
    pub fn run(&mut self, job: &Job) {
        self.start(job);
        self.air(job);
        self.planes(job);
        if job.self_distance > 0.0 {
            self.neighbours(job.self_distance);
        }
        let iterations = job.iterations.max(1);
        let dt = job.dt / iterations as f32;
        for iteration in 1..=iterations {
            self.integrate(job, dt);
            self.folds(dt);
            self.targets(job, iteration as f32 / iterations as f32, dt);
            self.edges(dt);
            self.finish(job, dt);
            if iteration == iterations {
                let most = job.max_speed * job.max_speed;
                for velocity in &mut self.velocities {
                    let speed = velocity.length_squared();
                    if speed > most {
                        *velocity *= (most / speed).sqrt();
                    }
                }
            }
            if job.self_distance > 0.0 {
                self.repel(job, dt);
            }
        }
    }

    /// Jumps, the origin moving, being carried along, and starting over.
    fn start(&mut self, job: &Job) {
        self.origin = job.origin;
        let moves = job.all != Affine3A::IDENTITY;
        for i in 0..self.positions.len() {
            if moves {
                self.positions[i] = job.all.transform_point3(self.positions[i]);
            }
            if job.stop {
                self.velocities[i] = Vec3::ZERO;
            }
            if self.inv_mass[i] > 0.0 {
                self.positions[i] += job.carry;
            }
            if let Some(place) = job.places.get(i) {
                self.positions[i] = *place;
                self.velocities[i] = Vec3::ZERO;
            }
        }
    }

    /// The air's push and the cloth's own friction, on the velocities.
    fn air(&mut self, job: &Job) {
        if let Some(air) = &job.air
            && (air.drag > 0.0 || air.lift > 0.0)
        {
            self.scratch.fill(Vec3::ZERO);
            for face in &self.faces {
                let corners = face.map(|i| self.positions[i as usize] + self.origin);
                let own = face.iter().map(|&i| self.velocities[i as usize]).sum::<Vec3>() / 3.0;
                let Some(pushed) = FacePush::of(&air.wind, air.time, air.drag, air.lift, corners, own) else { continue };
                for &i in face {
                    self.scratch[i as usize] += pushed.on_corner(job.dt, self.inv_mass[i as usize]);
                }
            }
            for (velocity, change) in self.velocities.iter_mut().zip(&self.scratch) {
                *velocity += *change;
            }
        }
        if job.settle > 0.0 {
            for (velocity, weight) in self.velocities.iter_mut().zip(&self.inv_mass) {
                if *weight <= 0.0 {
                    continue;
                }
                let against = *velocity - job.wearer_velocity;
                let speed = against.length();
                if speed < SETTLE_SPEED {
                    let keep = (1.0 - job.settle * job.dt * (1.0 - speed / SETTLE_SPEED)).max(0.0);
                    *velocity = job.wearer_velocity + against * keep;
                }
            }
        }
    }

    /// Each free particle's plane: that of the collider it is deepest in, or nearest to.
    fn planes(&mut self, job: &Job) {
        for (i, plane) in self.planes.iter_mut().enumerate() {
            *plane = Vec4::ZERO;
            if self.inv_mass[i] <= 0.0 {
                continue;
            }
            let mut deepest = f32::MIN;
            for collider in &job.colliders {
                let local = collider.turn.inverse() * (self.positions[i] - collider.place);
                let (depth, point, normal) = plane_of(collider.shape, local);
                if depth > deepest {
                    deepest = depth;
                    let normal = collider.turn * normal;
                    let point = collider.place + collider.turn * point;
                    *plane = normal.extend(-normal.dot(point) + self.slack[i]);
                }
            }
        }
    }

    fn integrate(&mut self, job: &Job, dt: f32) {
        let keep = (1.0 - job.damping * dt).max(0.0);
        for i in 0..self.positions.len() {
            if self.inv_mass[i] > 0.0 {
                self.velocities[i] = (self.velocities[i] + job.gravity * dt) * keep;
            }
            self.previous[i] = self.positions[i];
            self.positions[i] += self.velocities[i] * dt;
        }
    }

    fn folds(&mut self, dt: f32) {
        let inv_dt_sq = 1.0 / (dt * dt);
        let pi = std::f32::consts::PI;
        for fold in &self.constraints.folds {
            let [i0, i1, i2, i3] = fold.v.map(|v| v as usize);
            let (x0, x1, x2, x3) = (self.positions[i0], self.positions[i1], self.positions[i2], self.positions[i3]);
            let e = x1 - x0;
            let e_len = e.length();
            if e_len < 1.0e-6 {
                continue;
            }
            let x1x2 = x2 - x1;
            let x1x3 = x3 - x1;
            let mut n1 = (x2 - x0).cross(x1x2);
            let mut n2 = x1x3.cross(x3 - x0);
            let (n1_sq, n2_sq) = (n1.length_squared(), n2.length_squared());
            if n1_sq * n2_sq < 1.0e-24 {
                continue;
            }
            let sign = if n2.cross(n1).dot(e) < 0.0 { -1.0 } else { 1.0 };
            let d = (n1.dot(n2) / (n1_sq * n2_sq).sqrt()).clamp(-1.0, 1.0);
            let mut c = sign * d.acos() - fold.angle;
            if c > pi {
                c -= 2.0 * pi;
            } else if c < -pi {
                c += 2.0 * pi;
            }
            n1 /= n1_sq;
            n2 /= n2_sq;
            let d0 = (n1 * x1x2.dot(e) + n2 * x1x3.dot(e)) / e_len;
            let d2 = n1 * e_len;
            let d3 = n2 * e_len;
            let d1 = -d0 - d2 - d3;
            let (w0, w1, w2, w3) = (self.inv_mass[i0], self.inv_mass[i1], self.inv_mass[i2], self.inv_mass[i3]);
            let denom = w0 * d0.length_squared() + w1 * d1.length_squared() + w2 * d2.length_squared() + w3 * d3.length_squared() + fold.compliance * inv_dt_sq;
            if denom < 1.0e-12 {
                continue;
            }
            let lambda = c / denom;
            self.positions[i0] = x0 - d0 * (lambda * w0);
            self.positions[i1] = x1 - d1 * (lambda * w1);
            self.positions[i2] = x2 - d2 * (lambda * w2);
            self.positions[i3] = x3 - d3 * (lambda * w3);
        }
    }

    /// Keeps particles by where their joints put them. `along` is how far through the step
    /// this is: the joints' places go from where they were to where they are over it.
    fn targets(&mut self, job: &Job, along: f32, dt: f32) {
        for target in &job.targets {
            let place = &mut self.positions[target.particle as usize];
            let skin = target.before * (1.0 - along) + target.now * along;
            if target.max_distance <= 0.0 {
                *place = skin;
                continue;
            }
            if target.drive > 0.0 {
                *place = place.lerp(skin, 1.0 - (-target.drive * dt).exp());
            }
            if target.back_stop < target.max_distance {
                let centre = skin - target.normal * (target.back_stop + job.back_stop_radius);
                let delta = *place - centre;
                let distance_sq = delta.length_squared();
                if distance_sq < job.back_stop_radius * job.back_stop_radius {
                    let distance = distance_sq.sqrt();
                    *place = if distance > 0.0 { centre + delta * (job.back_stop_radius / distance) } else { centre + target.normal * job.back_stop_radius };
                }
            }
            if target.max_distance < FREE {
                let delta = *place - skin;
                let distance_sq = delta.length_squared();
                let most = target.max_distance * target.max_distance;
                if distance_sq > most {
                    *place = skin + delta * (most / distance_sq).sqrt();
                }
            }
        }
    }

    fn edges(&mut self, dt: f32) {
        let inv_dt_sq = 1.0 / (dt * dt);
        for edge in &self.constraints.edges {
            let (a, b) = (edge.a as usize, edge.b as usize);
            let (x0, x1) = (self.positions[a], self.positions[b]);
            let (w0, w1) = (self.inv_mass[a], self.inv_mass[b]);
            let delta = x1 - x0;
            let length = delta.length();
            let denom = length * (w0 + w1 + edge.compliance * inv_dt_sq);
            if denom < 1.0e-12 {
                continue;
            }
            let correction = delta * ((length - edge.rest) / denom);
            self.positions[a] = x0 + correction * w0;
            self.positions[b] = x1 - correction * w1;
        }
    }

    /// Lists the particles near each free one for the step: those within [`NEAR_REACH`]
    /// times `distance` of it now that aren't nearer than `distance` at rest.
    fn neighbours(&mut self, distance: f32) {
        let count = self.positions.len();
        let cells = grid_cells(count);
        let reach = distance * NEAR_REACH;
        self.grid.clear();
        self.grid.resize(cells as usize + count, NONE);
        self.cell.resize(count, [0; 3]);
        for i in 0..count {
            self.cell[i] = cell_of(self.positions[i], reach);
            let slot = slot_of(self.cell[i], cells);
            self.grid[cells as usize + i] = self.grid[slot];
            self.grid[slot] = i as u32;
        }
        self.near.clear();
        self.near.resize(count * NEAR_MOST, NONE);
        let (reach_sq, distance_sq) = (reach * reach, distance * distance);
        for i in 0..count {
            if self.inv_mass[i] <= 0.0 {
                continue;
            }
            let own = self.cell[i];
            let mut found = 0;
            'cells: for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let cell = [own[0].wrapping_add(dx), own[1].wrapping_add(dy), own[2].wrapping_add(dz)];
                        let mut other = self.grid[slot_of(cell, cells)];
                        let mut seen = 0;
                        while other != NONE && seen < CELL_MOST {
                            let j = other as usize;
                            other = self.grid[cells as usize + j];
                            seen += 1;
                            // Other cells land in the same place in the grid: only the
                            // particles really in this one count, so none counts twice.
                            if j == i || self.cell[j] != cell {
                                continue;
                            }
                            if self.positions[i].distance_squared(self.positions[j]) >= reach_sq || self.rest[i].distance_squared(self.rest[j]) < distance_sq {
                                continue;
                            }
                            self.near[i * NEAR_MOST + found] = j as u32;
                            found += 1;
                            if found == NEAR_MOST {
                                break 'cells;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Keeps the cloth off itself, after a small step's velocities are taken: each free
    /// particle moves away from those listed near it that are nearer than the job's
    /// `self_distance`, by the average of what each asks of it, and loses what speed it had
    /// towards them (and, by the cloth's friction, across them). All of them go by where the
    /// others were before any moved.
    fn repel(&mut self, job: &Job, dt: f32) {
        let distance = job.self_distance;
        let distance_sq = distance * distance;
        // The moves go where the places before the small step were (the next one sets those
        // again), the changes of velocity into the scratch list.
        for i in 0..self.positions.len() {
            self.previous[i] = Vec3::ZERO;
            self.scratch[i] = Vec3::ZERO;
            let weight = self.inv_mass[i];
            if weight <= 0.0 {
                continue;
            }
            let place = self.positions[i];
            let mut push = Vec3::ZERO;
            let mut slow = Vec3::ZERO;
            let mut pushes = 0u32;
            for &other in &self.near[i * NEAR_MOST..(i + 1) * NEAR_MOST] {
                if other == NONE {
                    break;
                }
                let j = other as usize;
                let delta = place - self.positions[j];
                let now_sq = delta.length_squared();
                if now_sq >= distance_sq || now_sq < 1.0e-12 {
                    continue;
                }
                let now = now_sq.sqrt();
                let away = delta / now;
                let share = weight / (weight + self.inv_mass[j]);
                let depth = distance - now;
                push += away * (depth * share);
                let against = self.velocities[i] - self.velocities[j];
                let towards = against.dot(away);
                let across = against - away * towards;
                let speed = across.length();
                if speed > 0.0 {
                    slow -= across * (share * (job.friction * depth / (speed * dt)).min(1.0));
                }
                if towards < 0.0 {
                    slow -= away * (towards * share);
                }
                pushes += 1;
            }
            if pushes > 0 {
                self.previous[i] = push / pushes as f32;
                self.scratch[i] = slow / pushes as f32;
            }
        }
        for i in 0..self.positions.len() {
            self.positions[i] += self.previous[i];
            self.velocities[i] += self.scratch[i];
        }
    }

    /// Tethers, each free particle's new velocity, and its collider's plane.
    fn finish(&mut self, job: &Job, dt: f32) {
        for i in 0..self.positions.len() {
            if self.inv_mass[i] <= 0.0 {
                continue;
            }
            let tether = self.constraints.tethers[i];
            if tether.anchor != NONE {
                let anchor = self.positions[tether.anchor as usize];
                let delta = self.positions[i] - anchor;
                let distance_sq = delta.length_squared();
                if distance_sq > tether.length * tether.length {
                    self.positions[i] = anchor + delta * (tether.length / distance_sq.sqrt());
                }
            }
            let mut velocity = (self.positions[i] - self.previous[i]) / dt;
            let plane = self.planes[i];
            let normal = plane.truncate();
            if normal.length_squared() > 0.5 {
                let depth = -(normal.dot(self.positions[i]) + plane.w) + job.thickness;
                if depth > 0.0 {
                    // Out of the shape. The velocity is already taken, so this adds none.
                    self.positions[i] += normal * depth;
                    let across = normal * normal.dot(velocity);
                    let along = velocity - across;
                    let speed = along.length();
                    if speed > 0.0 {
                        velocity -= along * (job.friction * depth / (speed * dt)).min(1.0);
                    }
                    velocity -= across;
                }
            }
            self.velocities[i] = velocity;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::def::ClothDef;
    use super::super::model::{ClothModel, sheet};
    use super::*;

    /// A sheet hanging from its top edge, with a file's settings.
    fn hanging(columns: u32, rows: u32, text: &str) -> (ClothModel, ClothDef) {
        let def = ClothDef::parse(text).unwrap();
        let model = ClothModel::build(&[sheet(columns, rows, 0.1)], Vec3::ONE, &def, &[]).unwrap();
        (model, def)
    }

    fn setup<'a>(model: &'a ClothModel, bend: Bend, tether: Tie) -> Setup<'a> {
        Setup { rest: &model.rest, inv_mass: &model.inv_mass, faces: &model.faces, compliance: 1.0e-4, shear_compliance: 2.0e-4, bend_compliance: 1.0e-2, bend, tether, tether_stretch: 1.01 }
    }

    const TOP: &str = "[pin]\nedge = \"top\"\namount = 0.01\n";

    #[test]
    fn a_sheet_gets_the_edges_jolt_gives_it() {
        // 3 × 3 squares: 16 particles, 18 triangles, the top 4 held.
        let (model, _) = hanging(3, 3, TOP);
        assert_eq!((model.rest.len(), model.faces.len(), model.pinned), (16, 18, 4));
        let made = Constraints::build(&setup(&model, Bend::Distance, Tie::Along));
        // 24 sides of squares less the 3 between held particles, 9 diagonals, 9 other
        // diagonals (shear), and a bend edge over each of the 12 sides two squares share.
        let sides = made.edges.iter().filter(|e| e.compliance == 1.0e-4).count();
        let shear = made.edges.iter().filter(|e| e.compliance == 2.0e-4).count();
        let bend = made.edges.iter().filter(|e| e.compliance == 1.0e-2).count();
        assert_eq!((sides, shear, bend), (21, 18, 12), "{:?}", made.edges);
        for edge in &made.edges {
            assert!((edge.rest - model.rest[edge.a as usize].distance(model.rest[edge.b as usize])).abs() < 1.0e-6);
        }
        // No bending: only the sides and diagonals.
        let plain = Constraints::build(&setup(&model, Bend::None, Tie::None));
        assert_eq!(plain.edges.len(), 39);
        assert!(plain.tethers.iter().all(|t| t.anchor == NONE));
        // Folds instead of bend edges: one for each side two triangles share (21 + 9 − 3
        // on the outside... every inner side), less none (each has a free far corner).
        let folds = Constraints::build(&setup(&model, Bend::Dihedral, Tie::None));
        assert_eq!(folds.edges.len(), 39);
        assert_eq!(folds.folds.len(), 21);
        assert!(folds.folds.iter().all(|f| f.angle.abs() < 1.0e-3), "a flat sheet has no folds at rest");
    }

    #[test]
    fn no_two_constraints_of_a_colour_move_the_same_particle() {
        let (model, _) = hanging(12, 9, TOP);
        let made = Constraints::build(&setup(&model, Bend::Dihedral, Tie::Along));
        let check = |ends: &[u32], particles: &dyn Fn(usize) -> Vec<u32>, total: usize| {
            assert_eq!(ends.last().copied().unwrap_or(0) as usize, total);
            let mut start = 0;
            for &end in ends {
                assert!(end > start, "an empty colour");
                let mut seen = std::collections::HashSet::new();
                for item in start..end {
                    for p in particles(item as usize) {
                        if model.inv_mass[p as usize] > 0.0 {
                            assert!(seen.insert(p), "particle {p} twice in a colour");
                        }
                    }
                }
                start = end;
            }
        };
        check(&made.edge_colors, &|i| vec![made.edges[i].a, made.edges[i].b], made.edges.len());
        check(&made.fold_colors, &|i| made.folds[i].v.to_vec(), made.folds.len());
        assert!(made.edge_colors.len() <= 24, "{} colours", made.edge_colors.len());
    }

    #[test]
    fn tethers_reach_the_nearest_held_particle() {
        let (model, _) = hanging(4, 4, TOP);
        let along = Constraints::build(&setup(&model, Bend::Distance, Tie::Along));
        let straight = Constraints::build(&setup(&model, Bend::Distance, Tie::Straight));
        for (i, weight) in model.inv_mass.iter().enumerate() {
            let (a, s) = (along.tethers[i], straight.tethers[i]);
            if *weight == 0.0 {
                assert_eq!((a.anchor, s.anchor), (NONE, NONE));
                continue;
            }
            assert_eq!(model.inv_mass[a.anchor as usize], 0.0);
            // Straight down from the top row.
            let down = model.max.y - model.rest[i].y;
            assert!((s.length - down * 1.01).abs() < 1.0e-4, "{i}: {} against {down}", s.length);
            assert!(a.length >= s.length - 1.0e-5);
        }
    }

    /// Steps a sheet hanging from its top with nothing around it.
    fn hang(model: &ClothModel, constraints: Constraints, steps: usize, mut change: impl FnMut(usize, &mut Job)) -> Solver {
        let mut driver = Driver::new(model, Vec3::ZERO);
        let mut solver = Solver::new(constraints.clone(), model, &model.rest, Vec3::ZERO);
        for step in 0..steps {
            let mut job = driver.begin(Vec3::ZERO);
            job.damping = 0.5;
            driver.skin(&mut job, model, &constraints, &[Mat4::IDENTITY], false, step == 0, false);
            change(step, &mut job);
            solver.run(&job);
        }
        solver
    }

    #[test]
    fn a_hanging_sheet_stays_up_and_stretches_as_its_compliance_says() {
        let (model, def) = hanging(10, 10, TOP);
        // A metre of it stretches by 2% under its own weight.
        let unit = 1.0 / (def.weight * 9.81);
        let mut setup = setup(&model, Bend::Distance, Tie::None);
        (setup.compliance, setup.shear_compliance, setup.bend_compliance) = (0.02 * unit, 0.02 * unit, 0.01 * unit);
        let solver = hang(&model, Constraints::build(&setup), 600, |_, _| {});
        for (i, weight) in model.inv_mass.iter().enumerate() {
            if *weight == 0.0 {
                assert_eq!(solver.positions[i], model.rest[i]);
            }
        }
        let low = solver.positions.iter().map(|p| p.y).fold(f32::MAX, f32::min);
        let longer = (model.max.y - low) / (model.max.y - model.min.y) - 1.0;
        // The bottom carries nothing and the top the whole sheet: half of 2% over its length
        // (a little less: the diagonals carry some too).
        assert!((0.002..0.012).contains(&longer), "{longer}");
        let fastest = solver.velocities.iter().map(|v| v.length()).fold(0.0, f32::max);
        assert!(fastest < 0.05, "still moving at {fastest}");
    }

    #[test]
    fn it_stays_out_of_shapes_and_tethers_hold_in_a_fall() {
        let (model, _) = hanging(10, 10, TOP);
        let made = Constraints::build(&setup(&model, Bend::Distance, Tie::Along));
        // A ball in the way of the sheet as wind blows it back.
        let ball = Pose { shape: Shape::Sphere { radius: 0.3 }, place: Vec3::new(0.5, -0.6, -0.35), turn: Quat::IDENTITY };
        let wind = Wind { direction: Vec3::NEG_Z, speed: 6.0, gusts: 0.0, turbulence: 0.0, drift: 0.0, ..Default::default() };
        let solver = hang(&model, made.clone(), 300, |step, job| {
            job.colliders.push(ball);
            job.thickness = 0.01;
            job.air = Some(Air { wind: wind.clone(), time: step as f32 / 60.0, drag: 1.0, lift: 0.0 });
        });
        let nearest = solver.positions.iter().map(|p| p.distance(ball.place)).fold(f32::MAX, f32::min);
        assert!(nearest > 0.3, "a particle is {nearest} from the ball's middle");
        assert!(solver.positions.iter().any(|p| p.z < -0.05), "the wind didn't move it");
        // Ten times its weight: no particle gets past its tether.
        let heavy = hang(&model, made.clone(), 120, |_, job| job.gravity = Vec3::new(0.0, -98.1, 0.0));
        for (i, tether) in made.tethers.iter().enumerate() {
            if tether.anchor != NONE {
                let far = heavy.positions[i].distance(heavy.positions[tether.anchor as usize]);
                assert!(far <= tether.length * 1.001, "{i}: {far} past {}", tether.length);
            }
        }
    }

    #[test]
    fn it_follows_its_joints_jumps_with_them_and_holds() {
        let (model, _) = hanging(6, 6, TOP);
        let made = Constraints::build(&setup(&model, Bend::Distance, Tie::Along));
        let mut driver = Driver::new(&model, Vec3::ZERO);
        let mut solver = Solver::new(made.clone(), &model, &model.rest, Vec3::ZERO);
        let held: Vec<usize> = (0..model.rest.len()).filter(|&i| model.inv_mass[i] == 0.0).collect();
        let world = |solver: &Solver, i: usize| solver.positions[i] + solver.origin;
        let mut root = Vec3::ZERO;
        let step = |driver: &mut Driver, solver: &mut Solver, root: Vec3, jump: Option<Vec3>, hold: bool, first: bool| {
            let mut job = driver.begin(root);
            if let Some(from) = jump {
                driver.jump(&mut job, (from, Quat::IDENTITY), (root, Quat::IDENTITY));
            }
            job.damping = 0.5;
            driver.skin(&mut job, &model, &made, &[Mat4::from_translation(root)], hold, first, jump.is_some());
            solver.run(&job);
        };
        // Walking: the held row is exactly on its joints after every step, and the rest
        // trails behind as the walk starts (it walks the way the sheet faces).
        let low = (0..model.rest.len()).min_by(|a, b| model.rest[*a].y.total_cmp(&model.rest[*b].y)).unwrap();
        for n in 0..120 {
            root.z += 0.05;
            step(&mut driver, &mut solver, root, None, false, n == 0);
            for &i in &held {
                assert!(world(&solver, i).distance(model.rest[i] + root) < 1.0e-4);
            }
            if n == 10 {
                assert!(world(&solver, low).z < root.z - 0.1, "it doesn't trail");
            }
        }
        // A jump of a kilometre: every particle keeps its place against the root.
        let before: Vec<Vec3> = (0..model.rest.len()).map(|i| world(&solver, i) - root).collect();
        let from = root;
        root += Vec3::new(1000.0, 5.0, -300.0);
        let mut job = driver.begin(root);
        driver.jump(&mut job, (from, Quat::IDENTITY), (root, Quat::IDENTITY));
        job.gravity = Vec3::ZERO;
        driver.skin(&mut job, &model, &made, &[Mat4::from_translation(root)], false, false, true);
        solver.run(&job);
        assert!(solver.origin.distance(root) < 1.0e-3 && driver.origin == solver.origin);
        for i in 0..model.rest.len() {
            // (Within what its stretched edges pull it back by in the one step.)
            assert!((world(&solver, i) - root).distance(before[i]) < 0.01, "{i}: {} from {}", world(&solver, i) - root, before[i]);
        }
        // Held: every particle is where its joints put it.
        step(&mut driver, &mut solver, root, None, true, false);
        for i in 0..model.rest.len() {
            assert!(world(&solver, i).distance(model.rest[i] + root) < 1.0e-3);
        }
        // Far enough on foot and the origin follows.
        for _ in 0..400 {
            root.x += 0.05;
            step(&mut driver, &mut solver, root, None, false, false);
        }
        assert!(solver.origin.distance(root) <= RECENTRE + 0.1);
        for &i in &held {
            assert!(world(&solver, i).distance(model.rest[i] + root) < 1.0e-3);
        }
    }

    /// The nearest two particles get that are further apart than `apart` at rest.
    fn nearest_pair(model: &ClothModel, positions: &[Vec3], apart: f32) -> f32 {
        let mut nearest = f32::MAX;
        for i in 0..positions.len() {
            for j in 0..i {
                if model.rest[i].distance(model.rest[j]) > apart {
                    nearest = nearest.min(positions[i].distance(positions[j]));
                }
            }
        }
        nearest
    }

    #[test]
    fn it_keeps_off_itself() {
        let (model, _) = hanging(10, 20, TOP);
        let made = Constraints::build(&setup(&model, Bend::None, Tie::Along));
        let apart = model.mean_edge;
        // Folded in half: its lower half up against its upper half, a millimetre behind it.
        let middle = (model.min.y + model.max.y) / 2.0;
        let folded: Vec<Vec3> = model.rest.iter().map(|p| if p.y < middle - 1.0e-4 { Vec3::new(p.x, 2.0 * middle - p.y, p.z - 0.001) } else { *p }).collect();
        assert!(nearest_pair(&model, &folded, apart) < 0.0011);
        let run = |self_distance: f32| {
            let mut driver = Driver::new(&model, Vec3::ZERO);
            let mut solver = Solver::new(made.clone(), &model, &folded, Vec3::ZERO);
            for _ in 0..120 {
                let mut job = driver.begin(Vec3::ZERO);
                job.gravity = Vec3::ZERO;
                job.damping = 2.0;
                job.self_distance = self_distance;
                driver.skin(&mut job, &model, &made, &[Mat4::IDENTITY], false, false, false);
                solver.run(&job);
            }
            nearest_pair(&model, &solver.positions, apart)
        };
        let (through, off) = (run(0.0), run(apart));
        assert!(through < 0.002, "nothing else moves the halves apart: {through}");
        assert!(off > apart * 0.97, "the halves are {off} apart, of {apart}");

        // Lowered onto a floor until half of it lies in a heap (it starts a little out of
        // true, as cloth is: a flat sheet has no way to fold).
        let (model, _) = hanging(6, 40, TOP);
        let made = Constraints::build(&setup(&model, Bend::Distance, Tie::Along));
        let apart = model.mean_edge;
        let floor = Pose { shape: Shape::Box { half: Vec3::new(5.0, 0.5, 5.0) }, place: Vec3::new(0.0, model.min.y - 0.55, 0.0), turn: Quat::IDENTITY };
        let waved: Vec<Vec3> = model.rest.iter().zip(&model.inv_mass).map(|(p, w)| if *w > 0.0 { *p + Vec3::Z * (0.02 * (p.y * 7.0).sin() + 0.01 * (p.x * 13.0).sin()) } else { *p }).collect();
        let heap = |self_distance: f32| {
            let mut driver = Driver::new(&model, Vec3::ZERO);
            let mut solver = Solver::new(made.clone(), &model, &waved, Vec3::ZERO);
            let mut least = f32::MAX;
            for step in 0..480 {
                let down = (step as f32 / 60.0 * 0.6).min(1.8);
                let mut job = driver.begin(Vec3::ZERO);
                job.damping = 0.5;
                job.thickness = 0.01;
                job.settle = 2.0;
                job.self_distance = self_distance;
                job.colliders.push(floor);
                driver.skin(&mut job, &model, &made, &[Mat4::from_translation(Vec3::new(0.0, -down, 0.0))], false, false, false);
                solver.run(&job);
                // From when it's all the way down.
                if step >= 180 && step % 4 == 0 {
                    least = least.min(nearest_pair(&model, &solver.positions, apart));
                }
            }
            let speed = solver.velocities.iter().map(|v| v.length()).sum::<f32>() / solver.velocities.len() as f32;
            (least, speed, model.stretch(&solver.positions).0)
        };
        let (through, off) = (heap(0.0), heap(apart));
        assert!(through.0 < apart * 0.3, "without, the heap's layers lie in each other: {through:?}");
        assert!(off.0 > apart * 0.9, "the heap's layers got as near as {} of {apart}", off.0);
        // It lies still, no more stretched than a heap that passes through itself.
        assert!(off.1 < 0.03, "it moves at {} on average", off.1);
        assert!(off.2 < through.2 + 0.02, "stretched by {} against {}", off.2, through.2);
    }

    #[test]
    fn planes_face_out_of_every_shape() {
        let shapes = [Shape::Sphere { radius: 0.5 }, Shape::Capsule { radius: 0.3, half_length: 0.4 }, Shape::Box { half: Vec3::new(0.3, 0.2, 0.5) }];
        let points = [Vec3::new(0.1, 0.05, 0.02), Vec3::new(0.0, 0.62, 0.05), Vec3::new(0.9, 0.1, -0.2), Vec3::new(-0.2, -1.5, 0.3), Vec3::new(0.29, 0.0, 0.0)];
        for shape in shapes {
            for point in points {
                let (depth, on, normal) = plane_of(shape, point);
                assert!((normal.length() - 1.0).abs() < 1.0e-5);
                // How deep it says the point is: what the shape's own distance says, and
                // what its plane says.
                assert!((depth + shape.distance(point)).abs() < 1.0e-5, "{shape:?} {point}: {depth} against {}", shape.distance(point));
                assert!((normal.dot(point - on) + depth).abs() < 1.0e-5, "{shape:?} {point}");
            }
        }
    }
}
