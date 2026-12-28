//! THE LAST WORD ON WHAT IS SEEN: a port of the platform's `cloth-cover.ts` (2026-12-27), number for
//! number.
//!
//! The solver keeps a garment's HANDLES out of the skin, and they're four centimetres and more apart:
//! between them a knee still came through, and what the bones hold (a collar under a hood, a robe under
//! a belt) no handle moves at all. So each point about to be drawn is looked at against the real skin
//! (`skin.rs`), and one that's under it is lifted to just above it; one that has come through a belt or a
//! cape is put back under that. Nothing here is fed back to the solver: it settles millimetres.
//!
//! AND BETWEEN THE POINTS: a garment is flat between them and a knee is round, so the long edges are
//! looked at along their length too, and both ends lifted by what is missing there.
//!
//! A LINING STAYS INSIDE ITS CLOTH: how near the skin a point may come grows with how far from it it was
//! made, and the two faces of thick cloth are lifted by the same, whichever of them had to be
//! (`faces.rs`). A SEAM STAYS SHUT: points at one place are one point here. A LIFT COMES AT ONCE AND
//! GOES GENTLY, or a point right at the skin would tremble there.

use std::collections::{HashMap, HashSet};

use super::cells::{corner, corners, weld};
use super::faces::{Faces, faces_of};
use super::rig::ClothRig;
use super::skin::{ClothTies, PLANE, TIES, height_over};

/// A patch is this wide (metres) or wider, for no more than so many of them; an edge this long is looked
/// at between its ends, once for each such length.
const PATCH: f64 = 0.01;
const EDGE: f64 = 0.025;
/// How far off the skin a drawn point is kept (metres): made right on it, and made well off it.
const ON_SKIN: f64 = 0.0018;
const OFF_SKIN: f64 = 0.007;
/// A point this deep (metres) is lifted whole; twice as deep, not at all. The solver has had its say, and
/// what it leaves is about a centimetre: a point deeper than that is asked about the wrong fold.
const DEEPEST: f64 = 0.012;
/// What is seen from the side of the skin's edge isn't over it: this many spacings aside it still is, and
/// from there to the second less and less.
const ASIDE: f64 = 1.3;
const BESIDE: f64 = 3.0;
/// The same for what lies over the garment: cloth beside a belt stands out past it, as it should.
const ASIDE_OVER: f64 = 0.6;
const BESIDE_OVER: f64 = 1.4;
/// Spacings of the skin's points off it past which a patch of cloth isn't under it anywhere.
const CLEAR_OF: f64 = 2.5;
/// Passes in which a point's neighbours come up with it, so what's lifted is a swell and not a spike.
const SWELL: usize = 2;
/// Seconds a lift takes to come, and to go again: at once, near enough, and gently.
const COMES: f64 = 0.012;
const GOES: f64 = 0.08;

/// How much is looked at: patches of cloth, places along its long edges, and in every how many frames
/// (what was lifted stays lifted in between).
#[derive(Clone, Copy, Debug)]
pub struct Most {
    pub patches: usize,
    pub edges: usize,
    pub every: u32,
}

pub const FULL: Most = Most { patches: 5000, edges: 6000, every: 1 };
/// On a phone.
pub const LIGHT: Most = Most { patches: 1800, edges: 1500, every: 2 };

/// How near the skin a point may come, by how far off it was made; `rise`: what of that is only what
/// stands out round there.
fn nearest(off: f64, rise: f64, metre: f64) -> f64 {
    if off <= 0.0 { off.max(-rise) + ON_SKIN * metre } else { ON_SKIN * metre + OFF_SKIN * metre * (1.0 - (-off / (OFF_SKIN * metre)).exp()) }
}

fn at3(v: &[f32], i: usize) -> [f64; 3] {
    [v[i * 3] as f64, v[i * 3 + 1] as f64, v[i * 3 + 2] as f64]
}

fn size2(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

/// Adds `by` of `along` to point `i`.
fn push(v: &mut [f32], i: usize, along: [f64; 3], by: f64) {
    for k in 0..3 {
        v[i * 3 + k] = (v[i * 3 + k] as f64 + along[k] * by) as f32;
    }
}

/// The cloth over one surface: how far from it each place was made, and what was found under it last.
struct Layer {
    /// The patches, and the places along edges, that have some of this surface under them, by slot.
    patches_over: [Vec<u32>; TIES],
    edges_over: [Vec<u32>; TIES],
    least: Vec<f32>,
    least_between: Vec<f32>,
    planes: Vec<f32>,
    /// How much each patch is over the skin now (0–1), how high (infinite: not near it), and the skin
    /// each was last over.
    now: Vec<f32>,
    high: Vec<f32>,
    last: Vec<i32>,
    /// Whether the skin was looked for in the frame before: it's only carried along in this one; and
    /// where that skin was then, and which way it faced.
    known: Vec<bool>,
    stood: Vec<f32>,
    /// The same for each place along an edge, and what was found there: the way it was lifted, and how
    /// far.
    felt: Vec<bool>,
    found: Vec<f32>,
}

pub struct ClothCover {
    most: Most,
    metre: f64,
    /// Which place each drawn point is, the first drawn point of each place, and its handle.
    ids: Vec<u32>,
    first: Vec<u32>,
    own: Vec<u32>,
    /// The places of each patch, one patch after another; the patch each is in, and its leader.
    patch_start: Vec<u32>,
    patch_point: Vec<u32>,
    patch: Vec<u32>,
    leaders: Vec<u32>,
    /// Along each long edge, the places looked at: its two ends and how far along.
    ends: Vec<[u32; 2]>,
    along: Vec<f32>,
    layers: Vec<Layer>,
    /// What each place is joined to.
    join_start: Vec<u32>,
    joined_to: Vec<u32>,
    faces: Faces,
    at: Vec<f32>,
    before: Vec<f32>,
    swell: Swell,
    /// What each place was lifted by the last time, in the scene; and whether that still holds.
    lift: Vec<f32>,
    settled: bool,
    /// Seconds, and frames, since it was last worked out.
    waited: f64,
    since: u32,
    /// Which half of the patches and the edges goes by what was found in the last frame.
    turn: usize,
}

/// What each place wants to be lifted by, and the places met while that's passed on.
struct Swell {
    wanted: Vec<f32>,
    by: Vec<f32>,
    met: Vec<bool>,
    meets: Vec<u32>,
}

impl Swell {
    /// The places met get what came to them, by `of` them, where that's more than they had (`larger`) or
    /// whatever it is.
    fn take(&mut self, of: impl Fn(usize) -> f64, larger: bool) {
        for &i in &self.meets {
            let i = i as usize;
            let share = of(i);
            let by = at3(&self.by, i).map(|v| v / share);
            self.met[i] = false;
            self.by[i * 3..i * 3 + 3].fill(0.0);
            if !larger || size2(by) > size2(at3(&self.wanted, i)) {
                for (k, by) in by.iter().enumerate() {
                    self.wanted[i * 3 + k] = *by as f32;
                }
            }
        }
        self.meets.clear();
    }

    /// The places round one that's lifted come up with it.
    fn spread(&mut self, start: &[u32], to: &[u32]) {
        for i in 0..self.met.len() {
            let by = at3(&self.wanted, i);
            // Only round what's lifted: most of a garment isn't.
            if by == [0.0; 3] {
                continue;
            }
            for &j in &to[start[i] as usize..start[i + 1] as usize] {
                if !std::mem::replace(&mut self.met[j as usize], true) {
                    self.meets.push(j);
                }
                push(&mut self.by, j as usize, by, 1.0);
            }
        }
        self.take(|i| (start[i + 1] - start[i]) as f64, true);
    }

    /// Place `i` is lifted by no less than `by`.
    fn at_least(&mut self, i: usize, by: [f64; 3]) {
        if !std::mem::replace(&mut self.met[i], true) {
            self.meets.push(i as u32);
            self.by[i * 3..i * 3 + 3].copy_from_slice(&self.wanted[i * 3..i * 3 + 3]);
        }
        if size2(by) > size2(at3(&self.by, i)) {
            for (k, by) in by.iter().enumerate() {
                self.by[i * 3 + k] = *by as f32;
            }
        }
    }

    /// The two faces of thick cloth by the same: each place at least as the face behind it, and the
    /// corners there at least as the place.
    fn together(&mut self, faces: &Faces) {
        for (q, &i) in faces.backed.iter().enumerate() {
            let i = i as usize;
            let mine = at3(&self.wanted, i);
            let behind: [usize; 3] = std::array::from_fn(|k| faces.behind[q * 3 + k] as usize);
            let share = at3(&faces.share, q);
            let [a, b, c] = behind.map(|i| at3(&self.wanted, i));
            let theirs: [f64; 3] = std::array::from_fn(|k| a[k] * share[0] + b[k] * share[1] + c[k] * share[2]);
            if theirs != [0.0; 3] {
                self.at_least(i, theirs);
            }
            if mine == [0.0; 3] {
                continue;
            }
            for k in 0..3 {
                let of = (3.0 * share[k]).min(1.0);
                if of > 0.0 {
                    self.at_least(behind[k], mine.map(|v| v * of));
                }
            }
        }
        self.take(|_| 1.0, false);
    }
}

impl ClothCover {
    /// `made`: the garment's points as it was made, in the space the handles rest in, and its triangles
    /// (`index`). `surfaces`: what its handles are tied to, the one with the last word last. `metre`: the
    /// garment's own units in a metre.
    pub fn new(rig: &ClothRig, made: &[f32], index: Option<&[u32]>, surfaces: &[&ClothTies], metre: f64, most: Most) -> Option<ClothCover> {
        let drawn = made.len() / 3;
        if surfaces.is_empty() || drawn == 0 {
            return None;
        }

        // ONE POINT FOR EACH PLACE.
        let (ids, total) = weld(made, 1e-5 * metre);
        let mut first: Vec<u32> = Vec::with_capacity(total);
        for (i, &id) in ids.iter().enumerate() {
            if id as usize == first.len() {
                first.push(i as u32);
            }
        }
        let own: Vec<u32> = first.iter().map(|i| rig.own[*i as usize]).collect();
        let points: Vec<f32> = first.iter().flat_map(|i| made[*i as usize * 3..*i as usize * 3 + 3].iter().copied()).collect();

        // THE PATCHES: places close together that are drawn by the same handle.
        let mut leaders: Vec<u32> = Vec::new();
        let mut patch = vec![0u32; total];
        let mut size = PATCH * metre;
        loop {
            let mut cells: HashMap<([i64; 3], u32), u32> = HashMap::new();
            leaders.clear();
            for i in 0..total {
                patch[i] = *cells.entry((at3(&points, i).map(|v| (v / size).floor() as i64), own[i])).or_insert_with(|| {
                    leaders.push(i as u32);
                    leaders.len() as u32 - 1
                });
            }
            if leaders.len() <= most.patches.max(rig.count) {
                break;
            }
            size *= 1.35;
        }
        let count = leaders.len();
        let mut patch_start = vec![0u32; count + 1];
        for p in &patch {
            patch_start[*p as usize + 1] += 1;
        }
        for l in 0..count {
            patch_start[l + 1] += patch_start[l];
        }
        let mut patch_point = vec![0u32; total];
        let mut filled = patch_start.clone();
        for (i, p) in patch.iter().enumerate() {
            patch_point[filled[*p as usize] as usize] = i as u32;
            filled[*p as usize] += 1;
        }

        // THE LONG EDGES, the longest first; and what each place is joined to.
        let mut long: Vec<(u32, u32, f64)> = Vec::new();
        let mut known: HashSet<(u32, u32)> = HashSet::new();
        let mut joined: Vec<Vec<u32>> = vec![Vec::new(); total];
        let mut f = 0;
        while f + 2 < corners(index, drawn) {
            for k in 0..3 {
                let p = ids[corner(index, f + k)];
                let q = ids[corner(index, f + (k + 1) % 3)];
                if p != q {
                    for (a, b) in [(p, q), (q, p)] {
                        if !joined[a as usize].contains(&b) {
                            joined[a as usize].push(b);
                        }
                    }
                }
                let (a, b) = (p.min(q), p.max(q));
                let (pa, pb) = (at3(&points, a as usize), at3(&points, b as usize));
                let size = size2([pa[0] - pb[0], pa[1] - pb[1], pa[2] - pb[2]]).sqrt();
                if size >= EDGE * metre && known.insert((a, b)) {
                    long.push((a, b, size));
                }
            }
            f += 3;
        }
        long.sort_by(|a, b| b.2.total_cmp(&a.2));
        let mut ends: Vec<[u32; 2]> = Vec::new();
        let mut along: Vec<f32> = Vec::new();
        for (a, b, size) in long {
            let times = ((size / (EDGE * metre) + 0.5).floor() - 1.0).clamp(1.0, 3.0) as usize;
            if along.len() + times > most.edges {
                break;
            }
            for k in 1..=times {
                ends.push([a, b]);
                along.push((k as f64 / (times + 1) as f64) as f32);
            }
        }
        let mut join_start = vec![0u32; total + 1];
        for (i, to) in joined.iter().enumerate() {
            join_start[i + 1] = join_start[i] + to.len() as u32;
        }

        // HOW FAR FROM EACH SURFACE EACH PLACE WAS MADE: as the handle it's drawn by knows it.
        let mut plane = [0f32; PLANE];
        let layers = surfaces
            .iter()
            .map(|ties| {
                let at_rest = ties.skin.at_rest();
                let mut over = vec![false; count * TIES];
                let mut least = vec![0f32; total * TIES];
                let mut least_between = vec![0f32; along.len() * TIES];
                let mut planes = vec![0f32; count * TIES * PLANE];
                let mut last = vec![-1i32; count * TIES];
                for slot in 0..TIES {
                    for (l, &i) in leaders.iter().enumerate() {
                        let n = own[i as usize] as usize;
                        let o = n * TIES + slot;
                        // What the bones hold moves with the skin nearest it, and is asked about that alone.
                        if ties.made[o] < 0 || (slot > 0 && rig.held[n] != 0) {
                            continue;
                        }
                        let k = l * TIES + slot;
                        last[k] = at_rest.under(ties.made[o] as usize, ties.limb[o], 0.0, at3(&points, i as usize), 12, &mut planes[k * PLANE..k * PLANE + PLANE], 1.0) as i32;
                        over[k] = true;
                    }
                    for i in 0..total {
                        let k = patch[i] as usize * TIES + slot;
                        if over[k] {
                            let plane = &planes[k * PLANE..k * PLANE + PLANE];
                            least[i * TIES + slot] = nearest(height_over(plane, at3(&points, i)), plane[12] as f64, metre) as f32;
                        }
                    }
                    for (e, [a, b]) in ends.iter().enumerate() {
                        let k = patch[*a as usize] as usize * TIES + slot;
                        if !over[k] {
                            continue;
                        }
                        let (pa, pb) = (at3(&points, *a as usize), at3(&points, *b as usize));
                        let p = std::array::from_fn(|c| pa[c] + (pb[c] - pa[c]) * along[e] as f64);
                        at_rest.under(last[k] as usize, ties.limb[own[*a as usize] as usize * TIES + slot], 0.0, p, 8, &mut plane, 1.0);
                        least_between[e * TIES + slot] = nearest(height_over(&plane, p), plane[12] as f64, metre) as f32;
                    }
                }
                Layer {
                    patches_over: std::array::from_fn(|slot| (0..count as u32).filter(|l| over[*l as usize * TIES + slot]).collect()),
                    edges_over: std::array::from_fn(|slot| (0..ends.len() as u32).filter(|e| ends[*e as usize].iter().any(|i| over[patch[*i as usize] as usize * TIES + slot])).collect()),
                    least,
                    least_between,
                    planes,
                    now: vec![0.0; count * TIES],
                    high: vec![f32::INFINITY; count * TIES],
                    last,
                    known: vec![false; count * TIES],
                    stood: vec![0.0; count * TIES * 6],
                    felt: vec![false; ends.len() * TIES],
                    found: vec![0.0; ends.len() * TIES * 4],
                }
            })
            .collect();

        Some(ClothCover {
            most,
            metre,
            faces: faces_of(&points, &ids, index, metre),
            ids,
            first,
            own,
            patch_start,
            patch_point,
            patch,
            leaders,
            ends,
            along,
            layers,
            join_start,
            joined_to: joined.into_iter().flatten().collect(),
            at: vec![0.0; total * 3],
            before: vec![0.0; total * 3],
            swell: Swell { wanted: vec![0.0; total * 3], by: vec![0.0; total * 3], met: vec![false; total], meets: Vec::new() },
            lift: vec![0.0; total * 3],
            settled: false,
            waited: 0.0,
            since: 0,
            turn: 0,
        })
    }

    /// The cloth starts again: what skin each patch was over no longer holds.
    pub fn forget(&mut self) {
        self.settled = false;
        for layer in &mut self.layers {
            layer.last.fill(-1);
            layer.known.fill(false);
            layer.felt.fill(false);
        }
    }

    fn raise(&self, scene: &mut [f32]) {
        for (point, &id) in scene.chunks_exact_mut(3).zip(&self.ids) {
            for k in 0..3 {
                point[k] += self.lift[id as usize * 3 + k];
            }
        }
    }

    /// Moves the points of `scene` (three numbers each) that are under the skin or through what lies over
    /// them. `surfaces`: those it was made with, posed. `pressed`: the handles a hand presses now: what's
    /// under a hand isn't lifted through it. `scale`: scene units in one of the garment's own. `dt`:
    /// seconds since the last time.
    pub fn settle(&mut self, scene: &mut [f32], surfaces: &[&ClothTies], pressed: &[u8], scale: f64, dt: f64) {
        self.waited += dt;
        self.since += 1;
        if self.settled && self.since < self.most.every {
            self.raise(scene);
            return;
        }
        let dt = std::mem::take(&mut self.waited);
        self.since = 0;
        let deepest = DEEPEST * self.metre * scale;
        for (w, &i) in self.first.iter().enumerate() {
            self.at[w * 3..w * 3 + 3].copy_from_slice(&scene[i as usize * 3..i as usize * 3 + 3]);
        }
        self.before.copy_from_slice(&self.at);
        self.turn = 1 - self.turn;
        let turn = self.turn;
        // How much of what's missing is made up.
        let lifted = |need: f64| {
            if need <= 0.0 || need >= 2.0 * deepest {
                0.0
            } else if need <= deepest {
                need
            } else {
                need * (2.0 - need / deepest)
            }
        };

        let ClothCover { at, own, patch, leaders, patch_start, patch_point, ends, along, layers, .. } = self;
        let count = layers.len();
        for (which, (layer, ties)) in layers.iter_mut().zip(surfaces).enumerate() {
            let Layer { patches_over, edges_over, least, least_between, planes, now, high, last, known, stood, felt, found } = layer;
            let surface = ties.skin.now();
            let wide = ties.skin.spacing * scale;
            let (all, none) = if which + 1 == count { (ASIDE, BESIDE) } else { (ASIDE_OVER, BESIDE_OVER) };
            // How much a place so far aside (squared) is over the skin.
            let under = |aside: f64| ((none - aside.max(0.0).sqrt() / wide) / (none - all)).clamp(0.0, 1.0);
            for slot in 0..TIES {
                // EACH PATCH: the skin under its leader.
                for &l in &patches_over[slot] {
                    let l = l as usize;
                    let k = l * TIES + slot;
                    now[k] = 0.0;
                    high[k] = f32::INFINITY;
                    let i = leaders[l] as usize;
                    let n = own[i] as usize;
                    if pressed[n] != 0 {
                        continue;
                    }
                    let o = n * TIES + slot;
                    let p = at3(at, i);
                    let away = |h: usize| {
                        let h = at3(surface.at, h);
                        [p[0] - h[0], p[1] - h[1], p[2] - h[2]]
                    };
                    let mut from = ties.now[o];
                    let mut d = away(from as usize);
                    if last[k] >= 0 && last[k] != from {
                        let other = away(last[k] as usize);
                        if size2(other) < size2(d) {
                            d = other;
                            from = last[k];
                        }
                    }
                    // Well off the skin: nothing here can be under it.
                    let h = from as usize;
                    let way = at3(surface.normal, h);
                    if d[0] * way[0] + d[1] * way[1] + d[2] * way[2] > CLEAR_OF * wide {
                        last[k] = from;
                        known[k] = false;
                        continue;
                    }
                    let plane = &mut planes[k * PLANE..k * PLANE + PLANE];
                    let stood = &mut stood[k * 6..k * 6 + 6];
                    if known[k] && (l & 1) == turn && last[k] == from {
                        // Looked for in the last frame: what was found then has moved with the skin.
                        for c in 0..3 {
                            plane[c] = (plane[c] as f64 + (surface.at[h * 3 + c] as f64 - stood[c] as f64)) as f32;
                            plane[3 + c] = (plane[3 + c] as f64 + (surface.normal[h * 3 + c] as f64 - stood[3 + c] as f64)) as f32;
                        }
                        known[k] = false;
                    } else {
                        let to = surface.under(h, ties.limb[o], least[i * TIES + slot] as f64 * scale, p, 8, plane, scale);
                        last[k] = to as i32;
                        known[k] = true;
                        stood[..3].copy_from_slice(&surface.at[to * 3..to * 3 + 3]);
                        stood[3..].copy_from_slice(&surface.normal[to * 3..to * 3 + 3]);
                    }
                    let (place, way, rise) = (at3(plane, 0), at3(plane, 1), plane[12] as f64);
                    let d = [p[0] - place[0], p[1] - place[1], p[2] - place[2]];
                    let out = d[0] * way[0] + d[1] * way[1] + d[2] * way[2];
                    let whole = size2(d);
                    high[k] = (out - rise).max(0.0) as f32;
                    now[k] = if out - rise < 2.0 * wide { under(whole - out * out) as f32 } else { 0.0 };
                    if now[k] == 0.0 {
                        high[k] = whole.sqrt() as f32;
                        continue;
                    }
                    // And its places, off that.
                    for &w in &patch_point[patch_start[l] as usize..patch_start[l + 1] as usize] {
                        let w = w as usize;
                        let need = least[w * TIES + slot] as f64 * scale - height_over(plane, at3(at, w));
                        if need > 0.0 {
                            push(at, w, way, now[k] as f64 * lifted(need));
                        }
                    }
                }
                // BETWEEN THE POINTS.
                for &e in &edges_over[slot] {
                    let e = e as usize;
                    let [a, b] = ends[e].map(|i| i as usize);
                    let m = e * TIES + slot;
                    let t = along[e] as f64;
                    if felt[m] && (e & 1) == turn {
                        // Looked at in the last frame: the same again, and looked at anew in the next.
                        felt[m] = false;
                        let more = found[m * 4 + 3] as f64;
                        if more != 0.0 {
                            let way = [found[m * 4] as f64, found[m * 4 + 1] as f64, found[m * 4 + 2] as f64];
                            push(at, a, way, more * (1.0 - t));
                            push(at, b, way, more * t);
                        }
                        continue;
                    }
                    felt[m] = true;
                    found[m * 4 + 3] = 0.0;
                    let (ka, kb) = (patch[a] as usize * TIES + slot, patch[b] as usize * TIES + slot);
                    let (k, near) = if high[ka] <= high[kb] { (ka, a) } else { (kb, b) };
                    if high[k] == f32::INFINITY {
                        continue;
                    }
                    let (pa, pb) = (at3(at, a), at3(at, b));
                    let d = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
                    // The nearer end is further off than half its length: the round of nothing reaches the
                    // middle.
                    if (high[k] as f64).powi(2) > 0.25 * size2(d) {
                        continue;
                    }
                    let p = std::array::from_fn(|c| pa[c] + d[c] * t);
                    let need = least_between[m] as f64 * scale;
                    // Off the plane its nearer end is over, and a limb only falls away from that: nothing to
                    // look for.
                    if height_over(&planes[k * PLANE..k * PLANE + PLANE], p) > need + 0.5 * wide {
                        continue;
                    }
                    let mut plane = [0f32; PLANE];
                    surface.under(last[k] as usize, ties.limb[own[near] as usize * TIES + slot], need, p, 4, &mut plane, scale);
                    let out = height_over(&plane, p);
                    if out >= need {
                        continue;
                    }
                    let (place, way) = (at3(&plane, 0), at3(&plane, 1));
                    let up = out + plane[12] as f64;
                    let more = (under(size2([p[0] - place[0], p[1] - place[1], p[2] - place[2]]) - up * up) * lifted(need - out)) / ((1.0 - t) * (1.0 - t) + t * t);
                    if more == 0.0 {
                        continue;
                    }
                    found[m * 4..m * 4 + 3].copy_from_slice(&plane[3..6]);
                    found[m * 4 + 3] = more as f32;
                    push(at, a, way, more * (1.0 - t));
                    push(at, b, way, more * t);
                }
            }
        }
        let share = |over: f64| if self.settled { 1.0 - (-dt / over).exp() } else { 1.0 };
        let (comes, goes) = (share(COMES), share(GOES));
        self.settled = true;
        for ((wanted, at), before) in self.swell.wanted.iter_mut().zip(&self.at).zip(&self.before) {
            *wanted = (*at as f64 - *before as f64) as f32;
        }
        for _ in 0..SWELL {
            self.swell.spread(&self.join_start, &self.joined_to);
        }
        self.swell.together(&self.faces);
        for w in 0..self.first.len() {
            let (to, from) = (at3(&self.swell.wanted, w), at3(&self.lift, w));
            let share = if size2(to) >= size2(from) { comes } else { goes };
            push(&mut self.lift, w, [to[0] - from[0], to[1] - from[1], to[2] - from[2]], share);
        }
        self.raise(scene);
    }
}
