//! THE REAL SKIN UNDER A GARMENT, AS THE CLOTH MEETS IT: a port of the platform's `cloth-skin.ts`
//! (2026-12-27), number for number.
//!
//! A bone's solid is the hull of the skin it carries: rigid, so it misses the skin where a joint bends
//! it, and fuller than the body in every hollow. Here the body itself is what cloth meets: a light copy
//! of its surface, one point (with its normal) for about every centimetre and a half of skin, moved by
//! the body's own bones each frame as the skin is drawn.
//!
//! WHICH SIDE IS OUT IS REMEMBERED, NOT GUESSED. A point deep in a thigh is as near its back as its
//! front, and asked "which skin is nearest" cloth in front of a leg would end up behind it. So every
//! handle keeps the skin point it was made over, and from frame to frame only WALKS from there to a
//! nearer one beside it: it slides round a leg as cloth does. While it's inside, the walk is made from
//! the place it'll be put out at, so it never comes out by the other side. It keeps one such place for
//! each of the two limbs nearest it: a skirt's middle has both legs to stay out of.
//!
//! WHAT LIES OVER the garment (a belt, a cape: `layers.rs`) is a surface of its own the same way, turned
//! inside out: "out" of it is in towards the body, and that's the side the garment stays on.

use std::collections::{HashMap, HashSet};

use super::cells::{CellTable, apart, corner, corners};

/// Surface points each one is beside, at most.
const BESIDE: usize = 12;
/// Two points are beside each other within this many spacings, facing alike by this much (a cosine).
const BESIDE_WITHIN: f64 = 1.9;
const FACING: f64 = 0.25;
/// Skin shut in on nearly every side within this many spacings (the leg inside a boot) can meet no
/// cloth.
const SHUT_IN: f64 = 4.0;
/// How far round a handle nearer skin is looked for each frame, and how near its face the handle must
/// come, in spacings.
const SEEK: f64 = 4.0;
const TOUCH: f64 = 1.0;

/// The places a handle keeps on the surface: one for each of the two limbs nearest it.
pub const TIES: usize = 2;
/// Numbers a plane is: a place on the skin (3) and the way out there (3), then how much each moves over
/// the frame (6), and how high the skin round there stands out of it (1): a cuff, a fold of the
/// trousers.
pub const PLANE: usize = 13;

/// One mesh the surface is made of: as it was bound, in one space with the garment.
pub struct SkinSource<'a> {
    pub points: &'a [f32],
    pub normals: &'a [f32],
    pub index: Option<&'a [u32]>,
    /// 1 for a point left out.
    pub skip: Option<&'a [u8]>,
    /// The limb each point is part of: 0 for the trunk.
    pub limb: &'a [u16],
    /// The bones that move its points and each one's share, four each; `None` for a garment that is
    /// cloth itself, which is where it was last drawn.
    pub carried: Option<(&'a [u16], &'a [f32])>,
}

/// Where a source's points are now.
pub enum Carrier<'a> {
    /// Its bones' matrices, sixteen numbers each.
    Bones(&'a [f32]),
    /// Every point and normal as last drawn, in the scene.
    Drawn { at: &'a [f32], normal: Option<&'a [f32]> },
}

/// The corners of one source that the surface's points are put between.
struct Mover {
    corners: Vec<u32>,
    points: Vec<f32>,
    bones: Vec<u16>,
    shares: Vec<f32>,
    from: usize,
}

pub struct ClothSkin {
    pub count: usize,
    /// How far apart its points are, about, in the garment's own units.
    pub spacing: f64,
    /// Each point and its normal as bound (the garment's space).
    rest: Vec<f32>,
    rest_normal: Vec<f32>,
    /// Now, in the scene; and as they were the frame before.
    pub at: Vec<f32>,
    pub normal: Vec<f32>,
    at_before: Vec<f32>,
    normal_before: Vec<f32>,
    /// The points beside point i: `beside[start[i]..start[i + 1]]`.
    start: Vec<u32>,
    beside: Vec<u32>,
    /// The limb each is part of: 0 for the trunk.
    limb: Vec<u16>,
    /// The points where they are now, filled as they're looked for.
    table: CellTable,
    /// 1, or -1 for a surface turned inside out.
    way: f64,
    movers: Vec<Mover>,
    posed: Vec<f32>,
    from_posed: Vec<u32>,
    from_share: Vec<f32>,
    /// The points whose first corner is this one, by corner: which normals its bones turn.
    turn_start: Vec<u32>,
    turned: Vec<u32>,
}

fn at3(v: &[f32], i: usize) -> [f64; 3] {
    [v[i * 3] as f64, v[i * 3 + 1] as f64, v[i * 3 + 2] as f64]
}

fn put3(v: &mut [f32], i: usize, x: [f64; 3]) {
    v[i * 3] = x[0] as f32;
    v[i * 3 + 1] = x[1] as f32;
    v[i * 3 + 2] = x[2] as f32;
}

fn less(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `a` with `by` of `along` added.
fn more(a: [f64; 3], along: [f64; 3], by: f64) -> [f64; 3] {
    [a[0] + along[0] * by, a[1] + along[1] * by, a[2] + along[2] * by]
}

/// A length to divide by: 1 for nothing.
fn or_one(size: f64) -> f64 {
    if size == 0.0 || size.is_nan() { 1.0 } else { size }
}

/// Whether a place is within `reach` of any of the points: by cells of that size, near enough.
struct Near {
    reach: f64,
    wide: HashSet<i64>,
}

impl Near {
    fn new(points: &[f32], reach: f64) -> Near {
        let mut near = Near { reach, wide: HashSet::new() };
        let cells: HashSet<i64> = (0..points.len() / 3).map(|i| near.key(at3(points, i))).collect();
        for cell in cells {
            for x in -1..=1 {
                for y in -1..=1 {
                    for z in -1..=1 {
                        near.wide.insert(cell + (x * 8192 + y) * 8192 + z);
                    }
                }
            }
        }
        near
    }

    fn key(&self, p: [f64; 3]) -> i64 {
        let c = p.map(|v| (v / self.reach).floor() as i64 + 4096);
        (c[0] * 8192 + c[1]) * 8192 + c[2]
    }

    fn has(&self, p: [f64; 3]) -> bool {
        self.wide.contains(&self.key(p))
    }
}

/// Every place the surface could have a point: between up to three corners of a source.
#[derive(Default)]
struct Places {
    place: Vec<f64>,
    facing: Vec<f64>,
    from: Vec<[u32; 3]>,
    shares: Vec<[f64; 3]>,
    whose: Vec<u32>,
}

impl ClothSkin {
    /// Builds the surface from `sources`, a point about every `spacing`; what is further than `reach`
    /// from every one of `near` (the garment's points) is left out: cloth never gets there. `None` with
    /// nothing left.
    ///
    /// `outer_over`: for what lies over the garment, the surface it lies over (the body's). Only its
    /// outer face is taken, the one that's seen, and turned inside out.
    pub fn new(sources: &[SkinSource], spacing: f64, near: &[f32], reach: f64, outer_over: Option<&ClothSkin>) -> Option<ClothSkin> {
        let way = if outer_over.is_some() { -1.0 } else { 1.0 };

        // EVERY CORNER, and more inside each triangle too large to be known by its corners.
        let mut all = Places::default();
        let close = Near::new(near, reach);
        for (s, source) in sources.iter().enumerate() {
            let SkinSource { points, normals, index, skip, .. } = *source;
            let mut taken = vec![false; points.len() / 3];
            let mut add = |of: [usize; 3], share: [f64; 3]| {
                let mix = |v: &[f32]| -> [f64; 3] { std::array::from_fn(|k| v[of[0] * 3 + k] as f64 * share[0] + v[of[1] * 3 + k] as f64 * share[1] + v[of[2] * 3 + k] as f64 * share[2]) };
                let p = mix(points);
                if !close.has(p) {
                    return;
                }
                let n = mix(normals);
                let long = dot(n, n).sqrt();
                if long.partial_cmp(&1e-6) != Some(std::cmp::Ordering::Greater) {
                    return;
                }
                all.place.extend(p);
                all.facing.extend(n.map(|v| (way * v) / long));
                all.from.push(of.map(|c| c as u32));
                all.shares.push(share);
                all.whose.push(s as u32);
            };
            let mut f = 0;
            while f + 2 < corners(index, points.len() / 3) {
                let of = [corner(index, f), corner(index, f + 1), corner(index, f + 2)];
                f += 3;
                if skip.is_some_and(|skip| of.iter().any(|i| skip[*i] != 0)) {
                    continue;
                }
                for i in of {
                    if !std::mem::replace(&mut taken[i], true) {
                        add([i; 3], [1.0, 0.0, 0.0]);
                    }
                }
                let [a, b, c] = of;
                let longest = apart(points, a, b).max(apart(points, b, c)).max(apart(points, a, c));
                let steps = ((longest / spacing).ceil() as usize).min(48);
                if steps <= 1 {
                    continue;
                }
                for i in 0..steps {
                    for j in 0..=steps - i {
                        let k = steps - i - j;
                        if j == steps || k == steps {
                            continue;
                        }
                        add(of, [i, j, k].map(|v| v as f64 / steps as f64));
                    }
                }
            }
        }
        let many = all.whose.len();
        if many == 0 {
            return None;
        }

        // ONE FOR EACH CELL AND EACH WAY SKIN FACES IN IT: the two faces of a shirt tail are millimetres
        // apart and mustn't become one. The point kept is the one furthest out, so nothing of the cell's
        // skin stands outside the surface; its normal is the cell's.
        let mut groups: HashMap<(i64, i64, i64, u8), usize> = HashMap::new();
        let mut group = vec![0usize; many];
        let mut sum: Vec<[f64; 3]> = Vec::new();
        let place = |i: usize| [all.place[i * 3], all.place[i * 3 + 1], all.place[i * 3 + 2]];
        for i in 0..many {
            let n = [all.facing[i * 3], all.facing[i * 3 + 1], all.facing[i * 3 + 2]];
            let [ax, ay, az] = n.map(f64::abs);
            let (axis, facet) = if ax >= ay && ax >= az { (0, 0) } else if ay >= az { (1, 2) } else { (2, 4) };
            let c = place(i).map(|v| (v / spacing).floor() as i64);
            let g = *groups.entry((c[0], c[1], c[2], facet + u8::from(n[axis] <= 0.0))).or_insert_with(|| {
                sum.push([0.0; 3]);
                sum.len() - 1
            });
            group[i] = g;
            for k in 0..3 {
                sum[g][k] += n[k];
            }
        }
        let mut best = vec![0usize; sum.len()];
        let mut far = vec![f64::NEG_INFINITY; sum.len()];
        for i in 0..many {
            let g = group[i];
            let out = dot(place(i), sum[g]);
            if out > far[g] {
                far[g] = out;
                best[g] = i;
            }
        }
        let mut first = vec![0f32; best.len() * 3];
        let mut first_normal = vec![0f32; best.len() * 3];
        for (g, &i) in best.iter().enumerate() {
            let long = or_one(dot(sum[g], sum[g]).sqrt());
            put3(&mut first, g, place(i));
            put3(&mut first_normal, g, sum[g].map(|v| v / long));
        }
        let open = match outer_over {
            Some(body) => outer_face(&first, &first_normal, body),
            None => open_to_cloth(&first, &first_normal, spacing),
        };
        let kept: Vec<usize> = (0..best.len()).filter(|g| open[*g]).collect();
        let count = kept.len();
        if count == 0 {
            return None;
        }
        let rest: Vec<f32> = kept.iter().flat_map(|g| first[g * 3..g * 3 + 3].iter().copied()).collect();
        let rest_normal: Vec<f32> = kept.iter().flat_map(|g| first_normal[g * 3..g * 3 + 3].iter().copied()).collect();

        // WHAT IS BESIDE WHAT: near, and facing alike, so a walk goes along the skin and never to its
        // other face, or to the other leg.
        let table = CellTable::new(&rest, BESIDE_WITHIN * spacing);
        let mut start = vec![0u32; count + 1];
        let mut beside: Vec<u32> = Vec::new();
        let mut found: Vec<(u32, f64)> = Vec::new();
        for i in 0..count {
            found.clear();
            let n = at3(&rest_normal, i);
            table.round(&rest, at3(&rest, i), BESIDE_WITHIN * spacing, |j, apart| {
                if j != i && dot(n, at3(&rest_normal, j)) > FACING {
                    found.push((j as u32, apart));
                }
            });
            found.sort_by(|a, b| a.1.total_cmp(&b.1));
            beside.extend(found.iter().take(BESIDE).map(|f| f.0));
            start[i + 1] = beside.len() as u32;
        }

        // WHAT MOVES EACH POINT: the corners that are used, posed once each, and the points put between
        // them.
        let mut used: Vec<(HashMap<u32, u32>, Vec<u32>)> = sources.iter().map(|_| Default::default()).collect();
        let mut from_posed = vec![0u32; count * 3];
        let mut from_share = vec![0f32; count * 3];
        let mut limb = vec![0u16; count];
        for (i, &g) in kept.iter().enumerate() {
            let p = best[g];
            let s = all.whose[p] as usize;
            let (seen, order) = &mut used[s];
            for k in 0..3 {
                let corner = all.from[p][k];
                from_posed[i * 3 + k] = *seen.entry(corner).or_insert_with(|| {
                    order.push(corner);
                    order.len() as u32 - 1
                });
                from_share[i * 3 + k] = all.shares[p][k] as f32;
            }
            limb[i] = sources[s].limb[all.from[p][0] as usize];
        }
        let mut total = 0;
        let mut movers = Vec::new();
        for ((_, order), source) in used.into_iter().zip(sources) {
            let from = total;
            total += order.len();
            let (bones, shares) = source.carried.map_or_else(Default::default, |(bones, shares)| {
                let of = |v: u32| v as usize * 4..v as usize * 4 + 4;
                (order.iter().flat_map(|v| bones[of(*v)].iter().copied()).collect(), order.iter().flat_map(|v| shares[of(*v)].iter().copied()).collect())
            });
            let points = order.iter().flat_map(|v| source.points[*v as usize * 3..*v as usize * 3 + 3].iter().copied()).collect();
            movers.push(Mover { corners: order, points, bones, shares, from });
        }
        for (i, &g) in kept.iter().enumerate() {
            let from = movers[all.whose[best[g]] as usize].from as u32;
            for k in 0..3 {
                from_posed[i * 3 + k] += from;
            }
        }
        let mut turns: Vec<Vec<u32>> = vec![Vec::new(); total];
        for i in 0..count {
            turns[from_posed[i * 3] as usize].push(i as u32);
        }
        let mut turn_start = vec![0u32; total + 1];
        for c in 0..total {
            turn_start[c + 1] = turn_start[c] + turns[c].len() as u32;
        }

        let nothing = vec![0f32; count * 3];
        Some(ClothSkin {
            count,
            spacing,
            table: CellTable::new(&nothing, SEEK * spacing),
            at: nothing.clone(),
            normal: nothing.clone(),
            at_before: nothing.clone(),
            normal_before: nothing,
            rest,
            rest_normal,
            start,
            beside,
            limb,
            way,
            movers,
            posed: vec![0.0; total * 3],
            from_posed,
            from_share,
            turn_start,
            turned: turns.into_iter().flatten().collect(),
        })
    }

    /// Puts every point where what carries it is now: `carriers`, one for each source it was built
    /// from, in their order. `anew`: nothing was before.
    pub fn pose(&mut self, carriers: &[Carrier], anew: bool) {
        if !anew {
            self.at_before.copy_from_slice(&self.at);
            self.normal_before.copy_from_slice(&self.normal);
        }
        for (mover, carrier) in self.movers.iter().zip(carriers) {
            for (c, &v) in mover.corners.iter().enumerate() {
                let o = mover.from + c;
                let turns = &self.turned[self.turn_start[o] as usize..self.turn_start[o + 1] as usize];
                match carrier {
                    Carrier::Drawn { at, normal } => {
                        let v = v as usize;
                        self.posed[o * 3..o * 3 + 3].copy_from_slice(&at[v * 3..v * 3 + 3]);
                        for &i in turns {
                            let n = normal.map_or_else(|| at3(&self.rest_normal, i as usize), |normal| at3(normal, v).map(|n| n * self.way));
                            put3(&mut self.normal, i as usize, n);
                        }
                    }
                    Carrier::Bones(e) => {
                        let mut m = [0f64; 12];
                        for k in c * 4..c * 4 + 4 {
                            let w = mover.shares[k] as f64;
                            let b = mover.bones[k] as usize * 16;
                            if w <= 0.0 || b + 16 > e.len() {
                                continue;
                            }
                            for column in 0..4 {
                                for row in 0..3 {
                                    m[column * 3 + row] += w * e[b + column * 4 + row] as f64;
                                }
                            }
                        }
                        let turn = |v: [f64; 3]| -> [f64; 3] { std::array::from_fn(|k| m[k] * v[0] + m[3 + k] * v[1] + m[6 + k] * v[2]) };
                        let p = turn(at3(&mover.points, c));
                        put3(&mut self.posed, o, [p[0] + m[9], p[1] + m[10], p[2] + m[11]]);
                        for &i in turns {
                            let n = turn(at3(&self.rest_normal, i as usize));
                            let size = or_one(dot(n, n).sqrt());
                            put3(&mut self.normal, i as usize, n.map(|v| v / size));
                        }
                    }
                }
            }
        }
        for i in 0..self.count {
            let o = i * 3;
            let a = self.from_posed[o] as usize;
            if self.from_share[o] == 1.0 {
                self.at[o..o + 3].copy_from_slice(&self.posed[a * 3..a * 3 + 3]);
                continue;
            }
            let (a, b, c) = (at3(&self.posed, a), at3(&self.posed, self.from_posed[o + 1] as usize), at3(&self.posed, self.from_posed[o + 2] as usize));
            let [u, v, w] = at3(&self.from_share, i);
            put3(&mut self.at, i, std::array::from_fn(|k| a[k] * u + b[k] * v + c[k] * w));
        }
        if anew {
            self.at_before.copy_from_slice(&self.at);
            self.normal_before.copy_from_slice(&self.normal);
        }
    }

    /// The surface where it is now, to ask of many points.
    pub fn now(&self) -> Surface<'_> {
        Surface { skin: self, at: &self.at, normal: &self.normal }
    }

    /// The surface as it was bound, to ask how a garment was made over it.
    pub fn at_rest(&self) -> Surface<'_> {
        Surface { skin: self, at: &self.rest, normal: &self.rest_normal }
    }

    fn beside(&self, i: usize) -> &[u32] {
        &self.beside[self.start[i] as usize..self.start[i + 1] as usize]
    }

    /// THE SKIN UNDER A POINT, AS A PLANE: from surface point `from`, a walk to the nearest one to `p`
    /// along the trunk and `limb`, `t` of the way from the last frame to this one; then the surface
    /// there, its points blended by how near they are, so cloth sliding over it feels no steps. Written
    /// to `out` ([`PLANE`] numbers): the place, the way out, and what each moves by over the frame.
    /// Returns the point walked to.
    ///
    /// `least`: how far out the cloth is to be. A point nearer than that, or inside, is looked for from
    /// the place it'll be put out at. `scale`: scene units in one of the garment's own.
    #[allow(clippy::too_many_arguments)]
    pub fn under(&self, from: usize, limb: u16, least: f64, p: [f64; 3], t: f64, most: usize, out: &mut [f32], scale: f64) -> usize {
        let u = 1.0 - t;
        let blend = |before: &[f32], now: &[f32], i: usize| -> [f64; 3] { std::array::from_fn(|k| before[i * 3 + k] as f64 * u + now[i * 3 + k] as f64 * t) };
        let place = |i: usize| blend(&self.at_before, &self.at, i);
        let way = |i: usize| blend(&self.normal_before, &self.normal, i);
        let mut here = from;
        let mut q = p;
        for _ in 0..most {
            let (h, n) = (place(here), way(here));
            let lift = (least - dot(less(p, h), n)).max(0.0);
            q = more(p, n, lift);
            let d = less(h, q);
            let mut near = dot(d, d);
            let mut next = None;
            for &to in self.beside(here) {
                let to = to as usize;
                if self.limb[to] != 0 && self.limb[to] != limb {
                    continue;
                }
                let d = less(place(to), q);
                let apart = dot(d, d);
                if apart < near {
                    near = apart;
                    next = Some(to);
                }
            }
            let Some(next) = next else { break };
            here = next;
        }

        // The surface round there: each point's say falls to nothing two spacings off, past the
        // nearest's own distance.
        let reach = 2.0 * self.spacing * scale;
        let far_of = |at: [f64; 3]| {
            let d = less(at, q);
            dot(d, d).sqrt()
        };
        let nearest = far_of(place(here));
        let mut sum = 0.0;
        out[..PLANE].fill(0.0);
        let round = || std::iter::once(here).chain(self.beside(here).iter().map(|j| *j as usize));
        for j in round() {
            let at = place(j);
            let far = (far_of(at) - nearest) / reach;
            if far >= 1.0 {
                continue;
            }
            let w = (1.0 - far.max(0.0)).powi(3);
            sum += w;
            let n = way(j);
            for k in 0..3 {
                let mut add = |o: usize, v: f64| out[o] = (out[o] as f64 + w * v) as f32;
                add(k, at[k]);
                add(3 + k, n[k]);
                add(6 + k, self.at[j * 3 + k] as f64 - self.at_before[j * 3 + k] as f64);
                add(9 + k, self.normal[j * 3 + k] as f64 - self.normal_before[j * 3 + k] as f64);
            }
        }
        let n = at3(out, 1);
        let size = or_one(dot(n, n).sqrt());
        for k in 0..3 {
            out[k] = (out[k] as f64 / sum) as f32;
            out[3 + k] = (out[3 + k] as f64 / size) as f32;
            out[6 + k] = (out[6 + k] as f64 / sum) as f32;
            out[9 + k] = (out[9 + k] as f64 / size) as f32;
        }
        let (at, n) = (at3(out, 0), at3(out, 1));
        let mut rise = 0f64;
        for j in round() {
            let there = place(j);
            let high = dot(less(there, at), n);
            if high > rise {
                rise = rise.max(high * (1.0 - (far_of(there) - nearest).max(0.0) / reach));
            }
        }
        out[12] = rise as f32;
        here
    }
}

/// A surface where it is, or as it was bound.
#[derive(Clone, Copy)]
pub struct Surface<'a> {
    pub skin: &'a ClothSkin,
    pub at: &'a [f32],
    pub normal: &'a [f32],
}

impl Surface<'_> {
    /// [`ClothSkin::under`] at one time, without what moves: a third of the work, for what is asked of
    /// thousands of points.
    #[allow(clippy::too_many_arguments)]
    pub fn under(&self, from: usize, limb: u16, least: f64, p: [f64; 3], most: usize, out: &mut [f32], scale: f64) -> usize {
        let Surface { skin, at, normal } = *self;
        let mut here = from;
        let mut q;
        let mut step = 0;
        loop {
            let (h, n) = (at3(at, here), at3(normal, here));
            q = more(p, n, (least - dot(less(p, h), n)).max(0.0));
            if step >= most {
                break;
            }
            step += 1;
            let d = less(h, q);
            let mut near = dot(d, d);
            let mut next = None;
            for &to in skin.beside(here) {
                let to = to as usize;
                let d = less(at3(at, to), q);
                let apart = dot(d, d);
                if apart < near && (skin.limb[to] == 0 || skin.limb[to] == limb) {
                    near = apart;
                    next = Some(to);
                }
            }
            let Some(next) = next else { break };
            here = next;
        }
        let reach = 2.0 * skin.spacing * scale;
        let far_of = |at: [f64; 3]| {
            let d = less(at, q);
            dot(d, d).sqrt()
        };
        let first = at3(at, here);
        let nearest = far_of(first);
        let mut sum = 1.0;
        let mut place = first;
        let mut n = at3(normal, here);
        let round = skin.beside(here);
        // Each point beside it: how much of a say it has.
        let mut say = [0f32; BESIDE];
        for (say, &j) in say.iter_mut().zip(round) {
            let there = at3(at, j as usize);
            let near = 1.0 - (far_of(there) - nearest).max(0.0) / reach;
            *say = near as f32;
            if near <= 0.0 {
                continue;
            }
            let w = near * near * near;
            sum += w;
            place = more(place, there, w);
            n = more(n, at3(normal, j as usize), w);
        }
        let place = place.map(|v| v / sum);
        let size = or_one(dot(n, n).sqrt());
        let n = n.map(|v| v / size);
        let mut rise = dot(less(first, place), n).max(0.0);
        for (&say, &j) in say.iter().zip(round) {
            if say > 0.0 {
                rise = rise.max(dot(less(at3(at, j as usize), place), n) * say as f64);
            }
        }
        put3(out, 0, place);
        put3(out, 1, n);
        out[12] = rise as f32;
        here
    }
}

/// How far a place is out of a plane, off what stands highest round there.
pub fn height_over(plane: &[f32], p: [f64; 3]) -> f64 {
    dot(less(p, at3(plane, 0)), at3(plane, 1)) - plane[12] as f64
}

/// Whether cloth could come to each point. The leg inside a boot, the wall inside a body where a part
/// was cut out: looking out from there, straight and to four sides, other skin is met at once. A thigh
/// beside the other one still sees out to the front and the back.
fn open_to_cloth(points: &[f32], normals: &[f32], spacing: f64) -> Vec<bool> {
    let table = CellTable::new(points, spacing);
    let within = 0.75 * spacing;
    (0..points.len() / 3)
        .map(|i| {
            let (p, n) = (at3(points, i), at3(normals, i));
            // Two ways across the normal.
            let a = if n[0].abs() < 0.8 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let a = more(a, n, -(a[0] * n[0] + a[1] * n[1]));
            let long = or_one(dot(a, a).sqrt());
            let a = a.map(|v| v / long);
            let b = [n[1] * a[2] - n[2] * a[1], n[2] * a[0] - n[0] * a[2], n[0] * a[1] - n[1] * a[0]];
            let mut shut = 0;
            for (way, (u, v)) in [(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)].into_iter().enumerate() {
                let (c, s) = if way == 0 { (1.0, 0.0) } else { (0.64, 0.77) };
                let d: [f64; 3] = std::array::from_fn(|k| c * n[k] + s * (u * a[k] + v * b[k]));
                let mut met = false;
                let mut far = 1.5 * spacing;
                while far <= SHUT_IN * spacing && !met {
                    table.round(points, more(p, d, far), within, |j, _| met |= dot(at3(normals, j), d) < -0.1);
                    far += 0.75 * spacing;
                }
                shut += usize::from(met);
                // Straight out and one side open already: it sees out.
                if way > shut {
                    break;
                }
            }
            shut < 4
        })
        .collect()
}

/// Whether each point (its normal turned inside out) is on the outer face of what lies over `body`: the
/// skin under it faces the same way.
fn outer_face(points: &[f32], inward: &[f32], body: &ClothSkin) -> Vec<bool> {
    let tables = [3.0, 12.0].map(|step| (step * body.spacing, CellTable::new(&body.rest, step * body.spacing)));
    (0..points.len() / 3)
        .map(|i| {
            let mut under = None;
            for (step, table) in &tables {
                let mut best = f64::INFINITY;
                table.round(&body.rest, at3(points, i), *step, |j, apart| {
                    if apart < best {
                        best = apart;
                        under = Some(j);
                    }
                });
                if under.is_some() {
                    break;
                }
            }
            under.is_some_and(|u| dot(at3(inward, i), at3(&body.rest_normal, u)) < -0.2)
        })
        .collect()
}

/// Where each handle of a garment is over a surface.
pub struct ClothTies {
    pub skin: ClothSkin,
    /// The surface point under each handle, [`TIES`] each, as it was made: -1 for none.
    pub made: Vec<i32>,
    /// The one under it now.
    pub now: Vec<i32>,
    /// The limb each may walk along, with the trunk.
    pub limb: Vec<u16>,
    /// How far out of the skin each was made (negative: inside it), in the garment's own units, off what
    /// stands highest round there.
    pub off: Vec<f32>,
    /// And how high that stood: made lower than it, but over the skin itself, a handle is let be.
    pub rise: Vec<f32>,
}

/// The nearest found, and how far (squared).
#[derive(Clone, Copy)]
struct Found {
    point: Option<usize>,
    apart: f64,
}

const NOTHING: Found = Found { point: None, apart: f64::INFINITY };

impl ClothTies {
    /// WHERE EACH HANDLE WAS MADE OVER THE SURFACE. `points`: three numbers each, in the surface's
    /// space. None further than `within` from it. `barred`: a limb a point isn't kept out of (an arm,
    /// for a robe).
    ///
    /// The nearest that FACES the point, not the nearest: cloth lying on a thin sleeve is as near its
    /// inner face, and tied to that one it would belong inside the arm.
    pub fn new(skin: ClothSkin, points: &[f32], within: f64, barred: &dyn Fn(usize, u16) -> bool) -> ClothTies {
        let count = points.len() / 3;
        let mut made = vec![-1i32; count * TIES];
        let mut limb = vec![0u16; count * TIES];
        let mut off = vec![0f32; count * TIES];
        let mut rise = vec![0f32; count * TIES];
        let mut plane = [0f32; PLANE];
        let steps = [2.0 * skin.spacing, within.min(7.0 * skin.spacing), within];
        let tables: Vec<(f64, CellTable)> = (0..3).filter(|i| *i == 0 || steps[*i] > steps[*i - 1]).map(|i| (steps[i], CellTable::new(&skin.rest, steps[i]))).collect();
        let limbs = skin.limb.iter().copied().max().unwrap_or(0) as usize + 1;
        // For each limb: the nearest that faces the point, and the nearest of any.
        let mut facing = vec![NOTHING; limbs];
        let mut any = vec![NOTHING; limbs];
        for i in 0..count {
            let p = at3(points, i);
            facing.fill(NOTHING);
            any.fill(NOTHING);
            for (step, table) in &tables {
                table.round(&skin.rest, p, *step, |j, apart| {
                    let l = skin.limb[j] as usize;
                    if (apart >= facing[l].apart && apart >= any[l].apart) || (l > 0 && barred(i, l as u16)) {
                        return;
                    }
                    let here = Found { point: Some(j), apart };
                    if apart < any[l].apart {
                        any[l] = here;
                    }
                    let out = dot(less(p, at3(&skin.rest, j)), at3(&skin.rest_normal, j));
                    // Straight out of it, more or less: not one it only stands beside.
                    if out > 0.0 && out * out >= 0.25 * apart && apart < facing[l].apart {
                        facing[l] = here;
                    }
                });
                // Two limbs known, or this was the furthest look: enough.
                if facing[1..].iter().filter(|f| f.point.is_some()).count() >= TIES {
                    break;
                }
            }
            // The place on the trunk or limb `l`, whichever is nearer.
            let mut place = |l: usize, slot: usize| {
                let f = if l > 0 && facing[l].apart < facing[0].apart { facing[l] } else { facing[0] };
                let a = if l > 0 && any[l].apart < any[0].apart { any[l] } else { any[0] };
                // Skin it lies just inside of, much nearer than any that faces it: there it was made.
                let point = if a.point.is_some() && (f.point.is_none() || a.apart * 9.0 < f.apart) { a.point } else { f.point };
                let Some(j) = point else { return };
                let o = i * TIES + slot;
                made[o] = j as i32;
                limb[o] = l as u16;
                skin.at_rest().under(j, l as u16, 0.0, p, 0, &mut plane, 1.0);
                rise[o] = plane[12];
                off[o] = height_over(&plane, p) as f32;
            };
            let mut first = 0;
            for slot in 0..TIES {
                let mut next = 0;
                for l in 1..limbs {
                    if l != first && any[l].point.is_some() && (next == 0 || any[l].apart < any[next].apart) {
                        next = l;
                    }
                }
                if next == 0 {
                    if slot == 0 {
                        place(0, 0);
                    }
                    break;
                }
                place(next, slot);
                first = next;
            }
        }
        ClothTies { now: made.clone(), skin, made, limb, off, rise }
    }

    /// SKIN THAT COMES TO THE CLOTH FROM ELSEWHERE. A walk along the skin follows cloth that slides over
    /// it, and stays where it is when a leg folds: the calf that swings up under a robe is a hand's
    /// breadth away and half a metre along the skin. So once a frame each handle looks round itself for
    /// skin that's nearer at the END of the frame than what it's tied to, and that it was on the outside
    /// of at the START: what passed it in between is met, and the far side of a limb is never taken.
    ///
    /// Only skin that's about to touch it and is plainly nearer is taken: between two folds as near as
    /// each other a handle stays with the one it knows.
    ///
    /// After [`ClothSkin::pose`], before the frame's steps. `at`: the handles; `by`: how far the body
    /// carries each over the frame. `scale`: scene units in one of the garment's own.
    pub fn seek(&mut self, at: &[f32], by: impl Fn(usize) -> [f64; 3], scale: f64) {
        let ClothTies { skin, now, limb, .. } = self;
        skin.table.fill(&skin.at, scale);
        let furthest = SEEK * skin.spacing * scale;
        let touch = TOUCH * skin.spacing * scale;
        for (o, tied) in now.iter_mut().enumerate() {
            if *tied < 0 {
                continue;
            }
            let p = at3(at, o / TIES);
            let h = *tied as usize;
            // Under the skin it's tied to: it's on its way out there, and nothing else is asked.
            if dot(less(p, at3(&skin.at_before, h)), at3(&skin.normal_before, h)) < 0.0 {
                continue;
            }
            let e = more(p, by(o / TIES), 1.0);
            let d = less(e, at3(&skin.at, h));
            let mut best = 0.5 * dot(d, d);
            let own = limb[o];
            skin.table.round(&skin.at, e, furthest.min(best.sqrt()), |j, apart| {
                if apart >= best || (skin.limb[j] != 0 && skin.limb[j] != own) || dot(less(e, at3(&skin.at, j)), at3(&skin.normal, j)) > touch {
                    return;
                }
                let d = less(p, at3(&skin.at_before, j));
                let out = dot(d, at3(&skin.normal_before, j));
                if out <= 0.0 || out * out < 0.25 * dot(d, d) {
                    return;
                }
                best = apart;
                *tied = j as i32;
            });
        }
    }
}
