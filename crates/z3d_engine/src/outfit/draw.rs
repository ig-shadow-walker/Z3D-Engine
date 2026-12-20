//! SMOOTH CLOTH DRAWING, ported from the platform's `cloth-draw.ts` (2026-12-17): how Unreal's Chaos
//! Cloth draws a garment from a coarser simulation ("mesh-to-mesh skinning"). Each point of the
//! garment is tied to the TRIANGLES of handles under it (where in the triangle it lies, and how far
//! off it along its normal) and is put back there each frame from where those handles are. A point
//! with no triangle near (a strap the net is only a line along) keeps the handles' skin.

use std::collections::HashSet;

use super::rig::{ClothRig, NEAR};

/// Triangles a point is drawn from, at most.
const TRIANGLES: usize = 3;
/// A triangle of the net with a corner sharper than this (degrees) isn't used.
const SHARPEST: f64 = 18.0;
/// A triangle is near a point within this many spacings of its edge.
const NEAR_WITHIN: f64 = 0.75;

/// Triangles of the net: three handles each joined to the other two, well shaped.
fn net_triangles(rig: &ClothRig) -> Vec<u32> {
    // Each handle's links in the order they were made (the source's Sets keep insertion order).
    let mut linked: Vec<Vec<u32>> = vec![Vec::new(); rig.count];
    let mut sets: Vec<HashSet<u32>> = vec![HashSet::new(); rig.count];
    for e in rig.edges.chunks_exact(2) {
        let (a, b) = (e[0] as usize, e[1] as usize);
        if sets[a].insert(e[1]) {
            linked[a].push(e[1]);
        }
        if sets[b].insert(e[0]) {
            linked[b].push(e[0]);
        }
    }
    let r = &rig.rest;
    let cos_sharpest = (SHARPEST * std::f64::consts::PI / 180.0).cos();
    let corner = |a: usize, b: usize, c: usize| {
        let u = [r[b * 3] as f64 - r[a * 3] as f64, r[b * 3 + 1] as f64 - r[a * 3 + 1] as f64, r[b * 3 + 2] as f64 - r[a * 3 + 2] as f64];
        let v = [r[c * 3] as f64 - r[a * 3] as f64, r[c * 3 + 1] as f64 - r[a * 3 + 1] as f64, r[c * 3 + 2] as f64 - r[a * 3 + 2] as f64];
        let lu = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
        let lv = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if lu > 1e-12 && lv > 1e-12 { (u[0] * v[0] + u[1] * v[1] + u[2] * v[2]) / (lu * lv) } else { 1.0 }
    };
    let mut out = Vec::new();
    for a in 0..rig.count {
        for &b in &linked[a] {
            let b = b as usize;
            if b <= a {
                continue;
            }
            for &c in &linked[b] {
                let c = c as usize;
                if c <= b || !sets[a].contains(&(c as u32)) {
                    continue;
                }
                if corner(a, b, c) > cos_sharpest || corner(b, c, a) > cos_sharpest || corner(c, a, b) > cos_sharpest {
                    continue;
                }
                out.extend([a as u32, b as u32, c as u32]);
            }
        }
    }
    out
}

/// The frame of a triangle (its first side, the way across, its normal: nine numbers, three columns)
/// and its size (the square root of twice its area), as a tenth.
#[allow(clippy::too_many_arguments)]
fn frame_of(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> [f64; 10] {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let mut n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let twice = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if twice < 1e-20 {
        return [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    }
    for x in &mut n {
        *x /= twice;
    }
    let mut lu = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
    if lu == 0.0 {
        lu = 1.0;
    }
    let t = [u[0] / lu, u[1] / lu, u[2] / lu];
    [t[0], t[1], t[2], n[1] * t[2] - n[2] * t[1], n[2] * t[0] - n[0] * t[2], n[0] * t[1] - n[1] * t[0], n[0], n[1], n[2], twice.sqrt()]
}

/// Where (x, y, z) lies on the triangle a b c of `rest`: its two barycentric coordinates along the
/// sides from a, how far off the face, and how far outside the triangle's edge (0 inside).
fn place_on(p: [f64; 3], rest: &[f32], a: usize, b: usize, c: usize) -> Option<[f64; 4]> {
    let o = [rest[a * 3] as f64, rest[a * 3 + 1] as f64, rest[a * 3 + 2] as f64];
    let u = [rest[b * 3] as f64 - o[0], rest[b * 3 + 1] as f64 - o[1], rest[b * 3 + 2] as f64 - o[2]];
    let v = [rest[c * 3] as f64 - o[0], rest[c * 3 + 1] as f64 - o[1], rest[c * 3 + 2] as f64 - o[2]];
    let mut n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let twice = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if twice < 1e-20 {
        return None;
    }
    for x in &mut n {
        *x /= twice;
    }
    let q = [p[0] - o[0], p[1] - o[1], p[2] - o[2]];
    let off = q[0] * n[0] + q[1] * n[1] + q[2] * n[2];
    let f = [q[0] - off * n[0], q[1] - off * n[1], q[2] - off * n[2]];
    let uu = u[0] * u[0] + u[1] * u[1] + u[2] * u[2];
    let uv = u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let vv = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    let qu = f[0] * u[0] + f[1] * u[1] + f[2] * u[2];
    let qv = f[0] * v[0] + f[1] * v[1] + f[2] * v[2];
    let det = uu * vv - uv * uv;
    if det.abs() < 1e-30 {
        return None;
    }
    let s = (vv * qu - uv * qv) / det;
    let t = (uu * qv - uv * qu) / det;
    let w = 1.0 - s - t;
    let outside = 0f64.max(-s).max(-t).max(-w) * twice.sqrt();
    Some([s, t, off, outside])
}

/// One garment mesh drawn on the triangles of its handles.
pub struct SmoothDraw {
    triangles: Vec<u32>,
    rest_frame: Vec<f64>,
    slots: Vec<i32>,
    across: Vec<f32>,
    shares: Vec<f32>,
    /// How many points were tied to triangles (the rest keep the handles' skin).
    pub tied: usize,
    corner: Vec<f64>,
    sides: Vec<f64>,
    lift: Vec<f64>,
    turn: Vec<f64>,
}

impl SmoothDraw {
    /// `points`: the mesh's points in the rig's space. `None` when the net has no triangles.
    pub fn new(rig: &ClothRig, points: &[f32]) -> Option<SmoothDraw> {
        let triangles = net_triangles(rig);
        let tri_count = triangles.len() / 3;
        if tri_count == 0 {
            return None;
        }
        let total = points.len() / 3;
        let r = &rig.rest;
        let at = |n: usize| [r[n * 3] as f64, r[n * 3 + 1] as f64, r[n * 3 + 2] as f64];
        let mut rest_frame = vec![0f64; tri_count * 9];
        let mut rest_size = vec![0f64; tri_count];
        let mut by_handle: Vec<Vec<u32>> = vec![Vec::new(); rig.count];
        for t in 0..tri_count {
            let (a, b, c) = (triangles[t * 3] as usize, triangles[t * 3 + 1] as usize, triangles[t * 3 + 2] as usize);
            let frame = frame_of(at(a), at(b), at(c));
            rest_frame[t * 9..t * 9 + 9].copy_from_slice(&frame[..9]);
            rest_size[t] = frame[9];
            by_handle[a].push(t as u32);
            by_handle[b].push(t as u32);
            by_handle[c].push(t as u32);
        }
        let mut slots = vec![-1i32; total * TRIANGLES];
        let mut across = vec![0f32; total * TRIANGLES * 3];
        let mut shares = vec![0f32; total * TRIANGLES];
        let near = NEAR_WITHIN * rig.spacing;
        let mut tied = 0;
        let mut seen: HashSet<u32> = HashSet::new();
        let mut best: Vec<(u32, f64, f64, f64, f64)> = Vec::new();
        let mut handles: Vec<usize> = Vec::with_capacity(NEAR + 1);
        for i in 0..total {
            let p = [points[i * 3] as f64, points[i * 3 + 1] as f64, points[i * 3 + 2] as f64];
            seen.clear();
            best.clear();
            handles.clear();
            handles.push(rig.own[i] as usize);
            for k in i * NEAR..i * NEAR + NEAR {
                if rig.weights[k] > 0.0 {
                    handles.push(rig.near[k] as usize);
                }
            }
            for &h in &handles {
                for &t in by_handle.get(h).map_or(&[][..], Vec::as_slice) {
                    if !seen.insert(t) {
                        continue;
                    }
                    let tt = t as usize;
                    let Some([u, v, off, outside]) = place_on(p, r, triangles[tt * 3] as usize, triangles[tt * 3 + 1] as usize, triangles[tt * 3 + 2] as usize) else { continue };
                    if outside > near {
                        continue;
                    }
                    best.push((t, u, v, off, outside + off.abs() * 0.35));
                }
            }
            if best.is_empty() {
                continue;
            }
            best.sort_by(|p, q| p.4.partial_cmp(&q.4).unwrap_or(std::cmp::Ordering::Equal));
            let kept = TRIANGLES.min(best.len());
            let mut sum = 0f32;
            for (k, &(t, u, v, off, score)) in best.iter().take(kept).enumerate() {
                let share = (1.0 / (score + 0.25 * rig.spacing).powi(2)) as f32;
                let slot = i * TRIANGLES + k;
                slots[slot] = t as i32;
                across[slot * 3] = u as f32;
                across[slot * 3 + 1] = v as f32;
                across[slot * 3 + 2] = (off / rest_size[t as usize]) as f32;
                shares[slot] = share;
                sum += share;
            }
            for k in 0..kept {
                shares[i * TRIANGLES + k] /= sum;
            }
            tied += 1;
        }
        Some(SmoothDraw {
            rest_frame,
            slots,
            across,
            shares,
            tied,
            corner: vec![0.0; tri_count * 3],
            sides: vec![0.0; tri_count * 6],
            lift: vec![0.0; tri_count * 3],
            turn: vec![0.0; tri_count * 9],
            triangles,
        })
    }

    /// Works out each triangle of handles where they are now (`at`, three each, in the scene).
    pub fn update(&mut self, at: &[f32]) {
        let p = |n: usize| [at[n * 3] as f64, at[n * 3 + 1] as f64, at[n * 3 + 2] as f64];
        for t in 0..self.triangles.len() / 3 {
            let (a, b, c) = (p(self.triangles[t * 3] as usize), p(self.triangles[t * 3 + 1] as usize), p(self.triangles[t * 3 + 2] as usize));
            self.corner[t * 3..t * 3 + 3].copy_from_slice(&a);
            self.sides[t * 6..t * 6 + 6].copy_from_slice(&[b[0] - a[0], b[1] - a[1], b[2] - a[2], c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
            let frame = frame_of(a, b, c);
            // Its normal, as long as the triangle's size now: an offset grows and shrinks with the cloth.
            self.lift[t * 3..t * 3 + 3].copy_from_slice(&[frame[6] * frame[9], frame[7] * frame[9], frame[8] * frame[9]]);
            // Turn = now · restᵀ, both frames as three columns.
            let q = t * 9;
            for row in 0..3 {
                for col in 0..3 {
                    self.turn[q + col * 3 + row] = frame[row] * self.rest_frame[q + col] + frame[3 + row] * self.rest_frame[q + 3 + col] + frame[6 + row] * self.rest_frame[q + 6 + col];
                }
            }
        }
    }

    /// Where point `i` is now and how a direction on it (its normal, a tangent) has turned, or `None`
    /// when it's tied to no triangle (it keeps the handles' skin).
    pub fn point(&self, i: usize, directions: &mut [[f64; 3]; 2]) -> Option<[f64; 3]> {
        if self.slots[i * TRIANGLES] < 0 {
            return None;
        }
        let mut x = [0f64; 3];
        let turned = *directions;
        *directions = [[0.0; 3]; 2];
        for k in 0..TRIANGLES {
            let slot = i * TRIANGLES + k;
            let t = self.slots[slot];
            if t < 0 {
                break;
            }
            let t = t as usize;
            let w = self.shares[slot] as f64;
            let (u, v, off) = (self.across[slot * 3] as f64, self.across[slot * 3 + 1] as f64, self.across[slot * 3 + 2] as f64);
            for a in 0..3 {
                x[a] += w * (self.corner[t * 3 + a] + u * self.sides[t * 6 + a] + v * self.sides[t * 6 + 3 + a] + off * self.lift[t * 3 + a]);
            }
            let q = t * 9;
            for (d, r) in directions.iter_mut().zip(&turned) {
                for a in 0..3 {
                    d[a] += w * (self.turn[q + a] * r[0] + self.turn[q + 3 + a] * r[1] + self.turn[q + 6 + a] * r[2]);
                }
            }
        }
        Some(x)
    }
}
