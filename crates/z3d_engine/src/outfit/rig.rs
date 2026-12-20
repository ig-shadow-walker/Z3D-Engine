//! A GARMENT'S HANDLES — what Zetta's cloth is simulated on. A port of the platform's
//! `cloth-rig.ts` (2026-12-15 to 12-17), number for number: plain numbers in and out.
//!
//! The garment itself is never simulated. A few hundred HANDLES are spread evenly over it, a hand's
//! width apart, wherever it has points and whatever its triangles are like. Each handle moves with
//! the body's bones as the cloth round it does, and the solver (`sim.rs`) only ever moves a handle a
//! bounded way from there. Every drawn point follows the handles near it, so layers, pleats and
//! whatever is fused into the cloth move together, and nothing can tear.
//!
//! NEAR IS NOT ONLY NEAR IN SPACE: handles and points count as near when they are near AND carried
//! alike (by the same limb: the trunk is one carrier, each arm or leg one), so a sleeve's handles
//! don't pull the side of the coat with them. And a point follows its handles by where it is on the
//! sheet, not by which layer of it it's in: the way through the cloth's thickness is taken out of
//! each point before its handles are chosen.

use std::collections::HashSet;

/// Handles each drawn point follows.
pub const NEAR: usize = 4;
/// Bones each handle is carried by.
pub const CARRIED: usize = 6;

/// How many of a garment's points the handles are chosen among: more only costs time.
const POOL: usize = 16000;
/// Two things carried by wholly different bones count as this many spacings further apart.
const CARRIED_APART: f64 = 2.2;
/// Two things count as carried alike until their shares differ by this much (the squared distance
/// between them, 2 when they share no carrier).
const CARRIED_ALIKE: f64 = 0.3;
/// A handle's patch is a sheet when its points spread through it under this share of how they spread
/// across it (variances).
const SHEET: f64 = 0.25;
/// Handles each handle is joined to, and how far away (in spacings) one may be.
const JOINED: usize = 8;
const JOINED_WITHIN: f64 = 2.8;
/// A handle is held when this share of the points round it are pinned.
const HELD: f64 = 0.5;
/// How far a handle's own points may be counted to reach off its patch, in spacings.
const DEPTH_MOST: f64 = 0.7;

fn carried_apart_of(differ: f64) -> f64 {
    if differ <= CARRIED_ALIKE { 0.0 } else { ((differ - CARRIED_ALIKE) * 2.0) / (2.0 - CARRIED_ALIKE) }
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code, reason = "kept as Zetta's rig has them: its other drawing reads them")]
pub struct ClothRig {
    pub count: usize,
    /// Where each handle rests, in the space the points were given in (three numbers each).
    pub rest: Vec<f32>,
    /// The bones each handle is carried by (CARRIED each, as the points' own skin indices) and each
    /// one's share.
    pub bones: Vec<u16>,
    pub shares: Vec<f32>,
    /// 1 where a handle is held to the body: it stays where the bones carry it.
    pub held: Vec<u8>,
    /// Pairs of handles joined in the net.
    pub edges: Vec<u32>,
    /// How far along the cloth each handle is from the nearest held one (0 for a held one; infinite
    /// when none is held).
    pub along: Vec<f32>,
    /// That held handle, or -1.
    pub anchor: Vec<i32>,
    /// The handle next to each one on the way to where it's held, or -1.
    pub parent: Vec<i32>,
    /// The handles that have a parent, each after its parent.
    pub order: Vec<u32>,
    /// How far each handle's own points reach off its patch, on either face.
    pub depth: Vec<f32>,
    /// How much of each handle the body's trunk carries, 0–1.
    pub hang: Vec<f32>,
    /// For each drawn point: the handle whose patch it's in.
    pub own: Vec<u32>,
    /// For each drawn point: its NEAR handles and each one's share.
    pub near: Vec<f32>,
    pub weights: Vec<f32>,
    /// How far apart neighbouring handles are.
    pub spacing: f64,
}

/// Unit vector along the direction a symmetric 3×3 matrix (its six numbers) squashes most.
#[allow(clippy::many_single_char_names)]
fn thinnest(xx: f64, yy: f64, zz: f64, xy: f64, xz: f64, yz: f64, out: &mut [f64; 3]) -> bool {
    let off = xy * xy + xz * xz + yz * yz;
    let q = (xx + yy + zz) / 3.0;
    let p2 = (xx - q).powi(2) + (yy - q).powi(2) + (zz - q).powi(2) + 2.0 * off;
    if p2 < 1e-18 {
        return false;
    }
    let p = (p2 / 6.0).sqrt();
    let a = (xx - q) / p;
    let b = (yy - q) / p;
    let c = (zz - q) / p;
    let d = xy / p;
    let e = xz / p;
    let f = yz / p;
    let half = ((a * (b * c - f * f) - d * (d * c - f * e) + e * (d * f - b * e)) / 2.0).clamp(-1.0, 1.0);
    let least = q + 2.0 * p * (half.acos() / 3.0 + (2.0 * std::f64::consts::PI) / 3.0).cos();
    let r0 = [xx - least, xy, xz];
    let r1 = [xy, yy - least, yz];
    let r2 = [xz, yz, zz - least];
    let mut best = 0.0;
    for (u, v) in [(r0, r1), (r0, r2), (r1, r2)] {
        let x = u[1] * v[2] - u[2] * v[1];
        let y = u[2] * v[0] - u[0] * v[2];
        let z = u[0] * v[1] - u[1] * v[0];
        let size = x * x + y * y + z * z;
        if size <= best {
            continue;
        }
        best = size;
        *out = [x, y, z];
    }
    if best < 1e-24 {
        return false;
    }
    let size = best.sqrt();
    out[0] /= size;
    out[1] /= size;
    out[2] /= size;
    true
}

/// What `build` is given besides the points.
pub struct RigInput<'a> {
    /// The points at rest (three each).
    pub points: &'a [f32],
    /// The bones carrying each point and their shares, four each.
    pub skin_index: &'a [u16],
    pub skin_weight: &'a [f32],
    /// 1 for each point held to the body.
    pub pinned: &'a [u8],
    /// How far apart handles are wanted, in the points' measure.
    pub spacing: f64,
    /// How many at most.
    pub most: usize,
    /// 1 for each bone of the body's trunk.
    pub trunk: Option<&'a [u8]>,
    /// For each bone, what it's part of: 0 the trunk, then a number for each limb.
    pub carrier: Option<&'a [u16]>,
}

/// The grid of handles that finds those near a place, and how differently each is carried.
struct Near<'a> {
    lo: [f64; 3],
    cell: f64,
    n: [usize; 3],
    starts: Vec<u32>,
    listed: Vec<u32>,
    found: [i32; JOINED + 1],
    found_sq: [f64; JOINED + 1],
    carried_apart: f64,
    kin: &'a [u16],
    kin_shares: &'a [f32],
    sizes: &'a [f32],
}

impl Near<'_> {
    fn cell_of(&self, x: f64, y: f64, z: f64) -> usize {
        let c = |v: f64, axis: usize| (((v - self.lo[axis]) / self.cell).floor().max(0.0) as usize).min(self.n[axis] - 1);
        c(x, 0) + self.n[0] * (c(y, 1) + self.n[1] * c(z, 2))
    }

    fn grid(&mut self, rest: &[f32], count: usize) {
        let cells = self.n[0] * self.n[1] * self.n[2];
        self.starts.clear();
        self.starts.resize(cells + 1, 0);
        for n in 0..count {
            let c = self.cell_of(rest[n * 3] as f64, rest[n * 3 + 1] as f64, rest[n * 3 + 2] as f64);
            self.starts[c + 1] += 1;
        }
        for c in 0..cells {
            self.starts[c + 1] += self.starts[c];
        }
        let mut fill = self.starts[..cells].to_vec();
        self.listed.resize(count, 0);
        for n in 0..count {
            let c = self.cell_of(rest[n * 3] as f64, rest[n * 3 + 1] as f64, rest[n * 3 + 2] as f64);
            self.listed[fill[c] as usize] = n as u32;
            fill[c] += 1;
        }
    }

    /// The handles nearest a place carried by `w` (its carriers `b`, `slots` of them from `from`):
    /// fills `found`/`found_sq` (nearest first), returns how many.
    #[allow(clippy::too_many_arguments)]
    fn nearest(&mut self, rest: &[f32], x: f64, y: f64, z: f64, b: &[u16], w: &[f32], from: usize, slots: usize, size: f64, want: usize, skip: i64) -> usize {
        let mut got = 0usize;
        let c = |v: f64, axis: usize| ((((v - self.lo[axis]) / self.cell).floor()).max(0.0) as usize).min(self.n[axis] - 1);
        let (cx, cy, cz) = (c(x, 0), c(y, 1), c(z, 2));
        for gz in cz.saturating_sub(1)..=(cz + 1).min(self.n[2] - 1) {
            for gy in cy.saturating_sub(1)..=(cy + 1).min(self.n[1] - 1) {
                for gx in cx.saturating_sub(1)..=(cx + 1).min(self.n[0] - 1) {
                    let cell = gx + self.n[0] * (gy + self.n[1] * gz);
                    for at in self.starts[cell]..self.starts[cell + 1] {
                        let n = self.listed[at as usize] as usize;
                        if n as i64 == skip {
                            continue;
                        }
                        let dx = rest[n * 3] as f64 - x;
                        let dy = rest[n * 3 + 1] as f64 - y;
                        let dz = rest[n * 3 + 2] as f64 - z;
                        let mut d = dx * dx + dy * dy + dz * dz;
                        if got == want && d >= self.found_sq[want - 1] {
                            continue;
                        }
                        let mut shared = 0.0;
                        for k in 0..slots {
                            let share = w[from + k] as f64;
                            if share <= 0.0 {
                                continue;
                            }
                            let bone = b[from + k];
                            for s in n * CARRIED..n * CARRIED + CARRIED {
                                if self.kin_shares[s] > 0.0 && self.kin[s] == bone {
                                    shared += share * self.kin_shares[s] as f64;
                                }
                            }
                        }
                        d += self.carried_apart * carried_apart_of(size + self.sizes[n] as f64 - 2.0 * shared);
                        if got == want && d >= self.found_sq[want - 1] {
                            continue;
                        }
                        let mut slot = if got < want {
                            got += 1;
                            got - 1
                        } else {
                            want - 1
                        };
                        while slot > 0 && self.found_sq[slot - 1] > d {
                            self.found_sq[slot] = self.found_sq[slot - 1];
                            self.found[slot] = self.found[slot - 1];
                            slot -= 1;
                        }
                        self.found_sq[slot] = d;
                        self.found[slot] = n as i32;
                    }
                }
            }
        }
        got
    }
}

/// Each handle's carriers and its share on each (what a point's kin is), and those shares squared
/// and summed.
fn carried_by(n: usize, bones: &[u16], shares: &[f32], carrier: Option<&[u16]>, kin: &mut [u16], kin_shares: &mut [f32], sizes: &mut [f32]) {
    let from = n * CARRIED;
    kin_shares[from..from + CARRIED].fill(0.0);
    for k in from..from + CARRIED {
        if shares[k].partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            continue;
        }
        let of = carrier.map_or(bones[k], |c| c.get(bones[k] as usize).copied().unwrap_or(0));
        let mut slot = from;
        while kin_shares[slot] > 0.0 && kin[slot] != of {
            slot += 1;
        }
        kin[slot] = of;
        kin_shares[slot] += shares[k];
    }
    sizes[n] = kin_shares[from..from + CARRIED].iter().map(|s| s * s).sum();
}

/// The handles for a garment.
pub fn build(input: &RigInput) -> ClothRig {
    let points = input.points;
    let (skin_index, skin_weight, pinned) = (input.skin_index, input.skin_weight, input.pinned);
    let spacing = input.spacing;
    let total = points.len() / 3;
    if total == 0 {
        return ClothRig { spacing, ..Default::default() };
    }
    let p = |i: usize| points[i] as f64;

    // How each point is carried, for asking how alike two are: its bones' carriers with shares.
    let (kin_index, kin_weight): (Vec<u16>, Vec<f32>) = match input.carrier {
        Some(carrier) => {
            let mut index = vec![0u16; total * 4];
            let mut weight = vec![0f32; total * 4];
            for i in 0..total {
                for k in i * 4..i * 4 + 4 {
                    if skin_weight[k].partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                        continue;
                    }
                    let of = carrier.get(skin_index[k] as usize).copied().unwrap_or(0);
                    let mut slot = i * 4;
                    while weight[slot] > 0.0 && index[slot] != of {
                        slot += 1;
                    }
                    index[slot] = of;
                    weight[slot] += skin_weight[k];
                }
            }
            (index, weight)
        }
        None => (skin_index.to_vec(), skin_weight.to_vec()),
    };

    // WHERE THE HANDLES GO: each new one the point furthest from all the handles so far, in space
    // and in how it is carried.
    let stride = total.div_ceil(POOL).max(1);
    let pool = total.div_ceil(stride);
    let mut reach = vec![f32::INFINITY; pool];
    let mut off = vec![f32::INFINITY; pool];
    let mut pool_size = vec![0f32; pool];
    for (q, size) in pool_size.iter_mut().enumerate() {
        for k in 0..4 {
            *size += kin_weight[q * stride * 4 + k].powi(2);
        }
    }
    let carried_seed = (CARRIED_APART * spacing).powi(2) / 2.0;
    let mut seeds: Vec<usize> = Vec::new();
    // The first: the garment's highest point.
    let mut next = 0usize;
    for q in 1..pool {
        if points[q * stride * 3 + 1] > points[next * stride * 3 + 1] {
            next = q;
        }
    }
    let mut gap = f64::INFINITY;
    while seeds.len() < input.most {
        let seed = next * stride;
        seeds.push(seed);
        let (sx, sy, sz) = (p(seed * 3), p(seed * 3 + 1), p(seed * 3 + 2));
        let seed_size = pool_size[next] as f64;
        let mut far = -1.0f64;
        for q in 0..pool {
            let i = q * stride * 3;
            let dx = p(i) - sx;
            let dy = p(i + 1) - sy;
            let dz = p(i + 2) - sz;
            let d = dx * dx + dy * dy + dz * dz;
            if d < reach[q] as f64 {
                let j = q * stride * 4;
                let mut shared = 0.0;
                for k in 0..4 {
                    let share = kin_weight[j + k] as f64;
                    if share <= 0.0 {
                        continue;
                    }
                    let bone = kin_index[j + k];
                    for s in 0..4 {
                        if kin_weight[seed * 4 + s] > 0.0 && kin_index[seed * 4 + s] == bone {
                            shared += share * kin_weight[seed * 4 + s] as f64;
                        }
                    }
                }
                let all = d + carried_seed * carried_apart_of(pool_size[q] as f64 + seed_size - 2.0 * shared);
                if all < reach[q] as f64 {
                    reach[q] = all as f32;
                    off[q] = d as f32;
                }
            }
            if reach[q] as f64 > far {
                far = reach[q] as f64;
                next = q;
            }
        }
        gap = far.max(0.0).sqrt();
        if gap < spacing {
            break;
        }
    }
    let count = seeds.len();
    let widest = off.iter().fold(0.0f64, |w, o| w.max(*o as f64));
    let apart = spacing.max(gap.min(widest.sqrt()));
    let carried_apart = (CARRIED_APART * apart).powi(2) / 2.0;

    let mut bone_count = 0usize;
    for i in 0..total * 4 {
        if skin_weight[i] > 0.0 && skin_index[i] as usize >= bone_count {
            bone_count = skin_index[i] as usize + 1;
        }
    }
    let bone_count = bone_count.max(1);

    let mut rest = vec![0f32; count * 3];
    let mut bones = vec![0u16; count * CARRIED];
    let mut shares = vec![0f32; count * CARRIED];
    let mut kin = vec![0u16; count * CARRIED];
    let mut kin_shares = vec![0f32; count * CARRIED];
    let mut sizes = vec![0f32; count];
    for (n, &seed) in seeds.iter().enumerate() {
        rest[n * 3..n * 3 + 3].copy_from_slice(&points[seed * 3..seed * 3 + 3]);
        for k in 0..4 {
            bones[n * CARRIED + k] = skin_index[seed * 4 + k];
            shares[n * CARRIED + k] = skin_weight[seed * 4 + k];
        }
        carried_by(n, &bones, &shares, input.carrier, &mut kin, &mut kin_shares, &mut sizes);
    }

    // A GRID OF THE HANDLES, to find the ones near a point without asking them all.
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for (i, v) in points.iter().enumerate() {
        let axis = i % 3;
        lo[axis] = lo[axis].min(*v as f64);
        hi[axis] = hi[axis].max(*v as f64);
    }
    let cell = JOINED_WITHIN * apart;
    let dims = [0, 1, 2].map(|a| (((hi[a] - lo[a]) / cell).ceil() as usize + 1).max(1));
    let size_of = |i: usize| (kin_weight[i * 4].powi(2) + kin_weight[i * 4 + 1].powi(2) + kin_weight[i * 4 + 2].powi(2) + kin_weight[i * 4 + 3].powi(2)) as f64;

    // EACH POINT'S HANDLE, and each handle moved to the middle of its points and carried as they are.
    let mut own = vec![0u32; total];
    let mut members = vec![0f32; count];
    let mut middle = vec![0f64; count * 3];
    let mut carried = vec![0f32; count * bone_count];
    let mut votes = vec![0f32; count];
    {
        let mut grid = Near { lo, cell, n: dims, starts: Vec::new(), listed: Vec::new(), found: [0; JOINED + 1], found_sq: [0.0; JOINED + 1], carried_apart, kin: &kin, kin_shares: &kin_shares, sizes: &sizes };
        grid.grid(&rest, count);
        for i in 0..total {
            let got = grid.nearest(&rest, p(i * 3), p(i * 3 + 1), p(i * 3 + 2), &kin_index, &kin_weight, i * 4, 4, size_of(i), 1, -1);
            let mut n = if got > 0 { grid.found[0] } else { -1 };
            if n < 0 {
                let mut best = f64::INFINITY;
                for c in 0..count {
                    let d = (rest[c * 3] as f64 - p(i * 3)).powi(2) + (rest[c * 3 + 1] as f64 - p(i * 3 + 1)).powi(2) + (rest[c * 3 + 2] as f64 - p(i * 3 + 2)).powi(2);
                    if d < best {
                        best = d;
                        n = c as i32;
                    }
                }
            }
            let n = n as usize;
            own[i] = n as u32;
            members[n] += 1.0;
            middle[n * 3] += p(i * 3);
            middle[n * 3 + 1] += p(i * 3 + 1);
            middle[n * 3 + 2] += p(i * 3 + 2);
            votes[n] += if pinned.get(i).copied().unwrap_or(0) != 0 { 1.0 } else { 0.0 };
            for k in 0..4 {
                if skin_weight[i * 4 + k] > 0.0 {
                    carried[n * bone_count + skin_index[i * 4 + k] as usize] += skin_weight[i * 4 + k];
                }
            }
        }
    }
    let mut held = vec![0u8; count];
    for n in 0..count {
        if members[n] == 0.0 {
            continue;
        }
        let m = members[n] as f64;
        rest[n * 3] = (middle[n * 3] / m) as f32;
        rest[n * 3 + 1] = (middle[n * 3 + 1] / m) as f32;
        rest[n * 3 + 2] = (middle[n * 3 + 2] / m) as f32;
        held[n] = u8::from(votes[n] as f64 >= HELD * m);
        // Its strongest bones, made whole.
        let from = n * bone_count;
        let mut sum = 0f32;
        for k in 0..CARRIED {
            let mut best: i64 = -1;
            for b in 0..bone_count {
                if carried[from + b] > 0.0 && (best < 0 || carried[from + b] > carried[from + best as usize]) {
                    best = b as i64;
                }
            }
            bones[n * CARRIED + k] = if best < 0 { 0 } else { best as u16 };
            shares[n * CARRIED + k] = if best < 0 { 0.0 } else { carried[from + best as usize] };
            if best >= 0 {
                sum += carried[from + best as usize];
                carried[from + best as usize] = 0.0;
            }
        }
        for k in n * CARRIED..n * CARRIED + CARRIED {
            shares[k] = if sum > 0.0 {
                shares[k] / sum
            } else if k == n * CARRIED {
                1.0
            } else {
                0.0
            };
        }
        carried_by(n, &bones, &shares, input.carrier, &mut kin, &mut kin_shares, &mut sizes);
    }

    // EACH HANDLE'S PATCH: the way through it, whether it's a sheet, and how far its points reach off it.
    let mut spread = vec![0f64; count * 6];
    for i in 0..total {
        let n = own[i] as usize;
        let x = p(i * 3) - rest[n * 3] as f64;
        let y = p(i * 3 + 1) - rest[n * 3 + 1] as f64;
        let z = p(i * 3 + 2) - rest[n * 3 + 2] as f64;
        let s = &mut spread[n * 6..n * 6 + 6];
        s[0] += x * x;
        s[1] += y * y;
        s[2] += z * z;
        s[3] += x * y;
        s[4] += x * z;
        s[5] += y * z;
    }
    let mut normals = vec![0f32; count * 3];
    let mut flat = vec![false; count];
    let mut sheet = vec![false; count];
    let mut normal = [0f64; 3];
    for n in 0..count {
        if members[n] < 3.0 {
            continue;
        }
        let s = &spread[n * 6..n * 6 + 6];
        if !thinnest(s[0], s[1], s[2], s[3], s[4], s[5], &mut normal) {
            continue;
        }
        for a in 0..3 {
            normals[n * 3 + a] = normal[a] as f32;
        }
        // (Read back as stored, as the source does.)
        let nn = [normals[n * 3] as f64, normals[n * 3 + 1] as f64, normals[n * 3 + 2] as f64];
        flat[n] = true;
        let through = s[0] * nn[0] * nn[0] + s[1] * nn[1] * nn[1] + s[2] * nn[2] * nn[2] + 2.0 * (s[3] * nn[0] * nn[1] + s[4] * nn[0] * nn[2] + s[5] * nn[1] * nn[2]);
        let across = (s[0] + s[1] + s[2] - through) / 2.0;
        if through <= SHEET * across {
            sheet[n] = true;
        }
    }
    let mut depth = vec![0f32; count];
    for i in 0..total {
        let n = own[i] as usize;
        if !flat[n] {
            continue;
        }
        let o = ((p(i * 3) - rest[n * 3] as f64) * normals[n * 3] as f64 + (p(i * 3 + 1) - rest[n * 3 + 1] as f64) * normals[n * 3 + 1] as f64 + (p(i * 3 + 2) - rest[n * 3 + 2] as f64) * normals[n * 3 + 2] as f64).abs();
        if o > depth[n] as f64 {
            depth[n] = o as f32;
        }
    }
    for d in &mut depth {
        *d = (*d as f64).min(DEPTH_MOST * apart) as f32;
    }

    // EACH POINT'S HANDLES: the NEAR nearest to where the point is on the sheet, each with less of a
    // say the further it is, none at the one after.
    let mut near = vec![0f32; total * NEAR];
    let mut weights = vec![0f32; total * NEAR];
    let off_most = DEPTH_MOST * apart;
    let mut grid = Near { lo, cell, n: dims, starts: Vec::new(), listed: Vec::new(), found: [0; JOINED + 1], found_sq: [0.0; JOINED + 1], carried_apart, kin: &kin, kin_shares: &kin_shares, sizes: &sizes };
    grid.grid(&rest, count);
    let edge_of = |grid: &Near, got: usize| if got > NEAR { grid.found_sq[NEAR].sqrt() } else { grid.found_sq[got - 1].sqrt() * 1.5 + 1e-9 };
    for i in 0..total {
        let (mut x, mut y, mut z) = (p(i * 3), p(i * 3 + 1), p(i * 3 + 2));
        let size = size_of(i);
        let mut got = grid.nearest(&rest, x, y, z, &kin_index, &kin_weight, i * 4, 4, size, NEAR + 1, -1);
        if got > 0 {
            let edge = edge_of(&grid, got);
            let mut sum = 0.0;
            let (mut ox, mut oy, mut oz) = (0.0, 0.0, 0.0);
            for k in 0..NEAR.min(got) {
                let share = (1.0 - grid.found_sq[k].sqrt() / edge).max(0.0).powi(2);
                sum += share;
                let n = grid.found[k] as usize;
                if !sheet[n] {
                    continue;
                }
                let o = (x - rest[n * 3] as f64) * normals[n * 3] as f64 + (y - rest[n * 3 + 1] as f64) * normals[n * 3 + 1] as f64 + (z - rest[n * 3 + 2] as f64) * normals[n * 3 + 2] as f64;
                let far = (o.abs() / off_most - 0.5) * 2.0;
                if far >= 1.0 {
                    continue;
                }
                let taken = share * o * if far <= 0.0 { 1.0 } else { 1.0 - far * far * (3.0 - 2.0 * far) };
                ox += taken * normals[n * 3] as f64;
                oy += taken * normals[n * 3 + 1] as f64;
                oz += taken * normals[n * 3 + 2] as f64;
            }
            if sum > 0.0 && (ox != 0.0 || oy != 0.0 || oz != 0.0) {
                x -= ox / sum;
                y -= oy / sum;
                z -= oz / sum;
                got = grid.nearest(&rest, x, y, z, &kin_index, &kin_weight, i * 4, 4, size, NEAR + 1, -1);
            }
        }
        if got == 0 {
            near[i * NEAR] = own[i] as f32;
            weights[i * NEAR] = 1.0;
            continue;
        }
        let kept = NEAR.min(got);
        let edge = edge_of(&grid, got);
        let mut sum = 0f32;
        for k in 0..kept {
            let share = (1.0 - grid.found_sq[k].sqrt() / edge).max(0.0).powi(2) as f32;
            near[i * NEAR + k] = grid.found[k] as f32;
            weights[i * NEAR + k] = share;
            sum += share;
        }
        if sum <= 0.0 {
            weights[i * NEAR] = 1.0;
            sum = 1.0;
        }
        for k in 0..kept {
            weights[i * NEAR + k] /= sum;
        }
    }

    // THE NET: each handle joined to those near it, and every loose piece of it to the rest.
    let mut pairs: Vec<u64> = Vec::new();
    let mut paired: HashSet<u64> = HashSet::new();
    let mut add = |pairs: &mut Vec<u64>, key: u64| {
        if paired.insert(key) {
            pairs.push(key);
        }
    };
    let within = (JOINED_WITHIN * apart).powi(2);
    let c64 = count as u64;
    for n in 0..count {
        let got = grid.nearest(&rest, rest[n * 3] as f64, rest[n * 3 + 1] as f64, rest[n * 3 + 2] as f64, &kin, &kin_shares, n * CARRIED, CARRIED, sizes[n] as f64, JOINED, n as i64);
        for k in 0..got {
            if grid.found_sq[k] > within {
                break;
            }
            let other = grid.found[k] as u64;
            let n = n as u64;
            add(&mut pairs, if n < other { n * c64 + other } else { other * c64 + n });
        }
    }
    let mut group: Vec<usize> = (0..count).collect();
    fn top(group: &mut [usize], mut n: usize) -> usize {
        while group[n] != n {
            group[n] = group[group[n]];
            n = group[n];
        }
        n
    }
    for &pair in &pairs {
        let a = top(&mut group, (pair / c64) as usize);
        let b = top(&mut group, (pair % c64) as usize);
        group[a] = b;
    }
    // A piece joined to nothing: to the handle of another piece nearest it.
    for _ in 0..count {
        let root = top(&mut group, 0);
        let mut first: Option<usize> = None;
        for n in 0..count {
            let t = top(&mut group, n);
            if t != root {
                first = Some(t);
                break;
            }
        }
        let Some(first) = first else { break };
        let mut best = f64::INFINITY;
        let (mut a, mut b) = (usize::MAX, usize::MAX);
        let tops: Vec<usize> = (0..count).map(|n| top(&mut group, n)).collect();
        for n in 0..count {
            if tops[n] != first {
                continue;
            }
            for o in 0..count {
                if tops[o] == first {
                    continue;
                }
                let d = (rest[n * 3] as f64 - rest[o * 3] as f64).powi(2) + (rest[n * 3 + 1] as f64 - rest[o * 3 + 1] as f64).powi(2) + (rest[n * 3 + 2] as f64 - rest[o * 3 + 2] as f64).powi(2);
                if d < best {
                    best = d;
                    a = n;
                    b = o;
                }
            }
        }
        if a == usize::MAX {
            break;
        }
        let (lo_, hi_) = if a < b { (a, b) } else { (b, a) };
        add(&mut pairs, lo_ as u64 * c64 + hi_ as u64);
        let ta = top(&mut group, a);
        let tb = top(&mut group, b);
        group[ta] = tb;
    }
    let mut edges = Vec::with_capacity(pairs.len() * 2);
    for &pair in &pairs {
        edges.push((pair / c64) as u32);
        edges.push((pair % c64) as u32);
    }

    // HOW FAR ALONG THE CLOTH each handle is from one that's held.
    let mut along = vec![f32::INFINITY; count];
    let mut anchor = vec![-1i32; count];
    let mut link_start = vec![0u32; count + 1];
    let mut lengths = vec![0f32; edges.len() / 2];
    for e in 0..edges.len() / 2 {
        let (a, b) = (edges[e * 2] as usize, edges[e * 2 + 1] as usize);
        lengths[e] = ((rest[a * 3] as f64 - rest[b * 3] as f64).powi(2) + (rest[a * 3 + 1] as f64 - rest[b * 3 + 1] as f64).powi(2) + (rest[a * 3 + 2] as f64 - rest[b * 3 + 2] as f64).powi(2)).sqrt() as f32;
        link_start[a + 1] += 1;
        link_start[b + 1] += 1;
    }
    for n in 0..count {
        link_start[n + 1] += link_start[n];
    }
    let mut link_fill = link_start[..count].to_vec();
    let mut link_to = vec![0u32; edges.len()];
    let mut link_length = vec![0f32; edges.len()];
    for e in 0..edges.len() / 2 {
        let (a, b) = (edges[e * 2] as usize, edges[e * 2 + 1] as usize);
        link_length[link_fill[a] as usize] = lengths[e];
        link_to[link_fill[a] as usize] = b as u32;
        link_fill[a] += 1;
        link_length[link_fill[b] as usize] = lengths[e];
        link_to[link_fill[b] as usize] = a as u32;
        link_fill[b] += 1;
    }
    for n in 0..count {
        if held[n] != 0 {
            along[n] = 0.0;
            anchor[n] = n as i32;
        }
    }
    let mut parent = vec![-1i32; count];
    let mut hung: Vec<u32> = Vec::new();
    let mut settled = vec![false; count];
    for _ in 0..count {
        let mut at: Option<usize> = None;
        for n in 0..count {
            if !settled[n] && along[n].is_finite() && at.is_none_or(|a| along[n] < along[a]) {
                at = Some(n);
            }
        }
        let Some(at) = at else { break };
        settled[at] = true;
        if parent[at] >= 0 {
            hung.push(at as u32);
        }
        for l in link_start[at]..link_start[at + 1] {
            let to = link_to[l as usize] as usize;
            let d = along[at] + link_length[l as usize];
            if d < along[to] {
                along[to] = d;
                anchor[to] = anchor[at];
                parent[to] = at as i32;
            }
        }
    }

    let mut hang = vec![0f32; count];
    if let Some(trunk) = input.trunk {
        for n in 0..count {
            for k in n * CARRIED..n * CARRIED + CARRIED {
                if trunk.get(bones[k] as usize).copied().unwrap_or(0) != 0 {
                    hang[n] += shares[k];
                }
            }
            hang[n] = hang[n].min(1.0);
        }
    }

    ClothRig { count, rest, bones, shares, held, edges, along, anchor, parent, order: hung, depth, hang, own, near, weights, spacing: apart }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hanging sheet, `columns` × `rows` points `gap` apart, all on one bone, its top 5 cm pinned
    /// (as Zetta's own tests hang theirs).
    fn sheet(columns: usize, rows: usize, gap: f32) -> (Vec<f32>, Vec<u16>, Vec<f32>, Vec<u8>) {
        let mut points = Vec::new();
        let mut pinned = Vec::new();
        for row in 0..rows {
            for column in 0..columns {
                points.extend([column as f32 * gap, -(row as f32) * gap, 0.0]);
                pinned.push(u8::from((row as f32) * gap < 0.05));
            }
        }
        let n = pinned.len();
        let mut weights = vec![0f32; n * 4];
        for i in 0..n {
            weights[i * 4] = 1.0;
        }
        (points, vec![0u16; n * 4], weights, pinned)
    }

    #[test]
    fn a_sheet_gets_handles_held_at_its_top_and_hanging_below() {
        let (points, index, weight, pinned) = sheet(30, 40, 0.01);
        let rig = build(&RigInput { points: &points, skin_index: &index, skin_weight: &weight, pinned: &pinned, spacing: 0.036, most: 640, trunk: Some(&[1]), carrier: Some(&[0]) });
        assert!(rig.count > 20 && rig.count < 200, "{}", rig.count);
        assert!(rig.held.iter().any(|h| *h == 1) && rig.held.iter().any(|h| *h == 0));
        // Every handle hangs from one that's held, along the net.
        for n in 0..rig.count {
            assert!(rig.along[n].is_finite());
            assert_eq!(rig.held[n] == 1, rig.parent[n] < 0);
        }
        // Each one after its parent.
        let mut seen = vec![false; rig.count];
        for n in 0..rig.count {
            seen[n] = rig.held[n] == 1;
        }
        for &n in &rig.order {
            assert!(seen[rig.parent[n as usize] as usize]);
            seen[n as usize] = true;
        }
        // Weights are whole and the trunk carries it all.
        for i in 0..points.len() / 3 {
            let sum: f32 = rig.weights[i * NEAR..i * NEAR + NEAR].iter().sum();
            assert!((sum - 1.0).abs() < 1e-4);
        }
        assert!(rig.hang.iter().all(|h| (*h - 1.0).abs() < 1e-6));
    }

    #[test]
    fn the_same_garment_always_gets_the_same_handles() {
        let (points, index, weight, pinned) = sheet(20, 20, 0.01);
        let input = RigInput { points: &points, skin_index: &index, skin_weight: &weight, pinned: &pinned, spacing: 0.03, most: 640, trunk: None, carrier: None };
        let (a, b) = (build(&input), build(&input));
        assert_eq!((a.rest, a.edges, a.near), (b.rest, b.edges, b.near));
    }
}
