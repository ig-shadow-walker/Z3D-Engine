//! THE TWO FACES OF THICK CLOTH, a port of the platform's `cloth-faces.ts`. A garment made as a shell
//! has a lining some millimetres inside it, with points of its own. Moved each by itself, the lining
//! would come out through the cloth, so the last pass moves the two together (`cover.rs`), and here is
//! which goes with which: for each point, the triangle of the other face straight behind it. Cloth
//! that is one sheet has none of these.

use super::cells::{cell_hash, corner, corners};

/// Two faces no further apart than this (metres) are the two sides of one cloth, and how nearly they
/// must face away from each other.
const THICK: f64 = 0.025;
const FACING: f64 = 0.3;
/// So much past a triangle's side is still in it (shares): a lining is often made point behind point,
/// and no line may pass between two.
const LOOSE: f64 = 1e-4;

/// For each point with the cloth's other face behind it (`backed`): the three corners of the triangle
/// there (`behind`), and how much of each (`share`).
#[derive(Default)]
pub struct Faces {
    pub backed: Vec<u32>,
    pub behind: Vec<u32>,
    pub share: Vec<f32>,
}

/// A mesh's triangles by the cells they reach into.
struct Triangles<'a> {
    points: &'a [f32],
    normal: Vec<f64>,
    tri: Vec<usize>,
    facing: Vec<f64>,
    cell: f64,
    thick: f64,
    head: Vec<i32>,
    next: Vec<i32>,
    held: Vec<u32>,
}

impl Triangles<'_> {
    fn point(&self, i: usize) -> [f64; 3] {
        std::array::from_fn(|a| self.points[i * 3 + a] as f64)
    }

    /// The nearest face behind point `i`, `way` along its normal: the triangle, and the shares of its
    /// second and third corner.
    fn look(&self, i: usize, way: f64) -> Option<(usize, f64, f64)> {
        let n = &self.normal[i * 3..i * 3 + 3];
        let long = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if long == 0.0 {
            return None;
        }
        let d: [f64; 3] = std::array::from_fn(|a| n[a] / long * way);
        let p = self.point(i);
        let mut nearest = self.thick;
        let mut found: Option<(usize, f64, f64)> = None;
        let low: [i64; 3] = std::array::from_fn(|a| (p[a].min(p[a] + d[a] * self.thick) / self.cell).floor() as i64);
        let high: [i64; 3] = std::array::from_fn(|a| (p[a].max(p[a] + d[a] * self.thick) / self.cell).floor() as i64);
        let mask = self.head.len() as i32 - 1;
        for cx in low[0]..=high[0] {
            for cy in low[1]..=high[1] {
                for cz in low[2]..=high[2] {
                    let mut e = self.head[(cell_hash(cx, cy, cz) & mask) as usize];
                    while e >= 0 {
                        let f = self.held[e as usize] as usize;
                        e = self.next[e as usize];
                        let t = &self.tri[f * 3..f * 3 + 3];
                        if t.contains(&i) {
                            continue;
                        }
                        let [nx, ny, nz] = [self.facing[f * 3], self.facing[f * 3 + 1], self.facing[f * 3 + 2]];
                        let whole = nx * nx + ny * ny + nz * nz;
                        let all = nx * d[0] + ny * d[1] + nz * d[2];
                        // Come out of, not into: it's the far side of the same cloth.
                        if all * -way <= FACING * whole.sqrt() {
                            continue;
                        }
                        let (a, b, c) = (self.point(t[0]), self.point(t[1]), self.point(t[2]));
                        let [ax, ay, az] = [a[0] - p[0], a[1] - p[1], a[2] - p[2]];
                        let far = (ax * nx + ay * ny + az * nz) / all;
                        if far <= 0.0 || far > nearest || (far == nearest && found.is_none_or(|(was, ..)| f > was)) {
                            continue;
                        }
                        // Where it goes through.
                        let [px, py, pz] = [d[0] * far - ax, d[1] * far - ay, d[2] * far - az];
                        let [ex, ey, ez] = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                        let [gx, gy, gz] = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                        let second = ((py * gz - pz * gy) * nx + (pz * gx - px * gz) * ny + (px * gy - py * gx) * nz) / whole;
                        let third = ((ey * pz - ez * py) * nx + (ez * px - ex * pz) * ny + (ex * py - ey * px) * nz) / whole;
                        if second < -LOOSE || third < -LOOSE || second + third > 1.0 + LOOSE {
                            continue;
                        }
                        nearest = far;
                        found = Some((f, second, third));
                    }
                }
            }
        }
        found
    }
}

/// `points`: one for each place. `ids`: which of them each corner of the mesh is. `metre`: their units
/// in a metre.
pub fn faces_of(points: &[f32], ids: &[u32], index: Option<&[u32]>, metre: f64) -> Faces {
    let thick = THICK * metre;
    let total = points.len() / 3;
    let count = corners(index, ids.len()) / 3;
    let tri: Vec<usize> = (0..count * 3).map(|k| ids[corner(index, k)] as usize).collect();
    let mut facing = vec![0f64; count * 3];
    let mut normal = vec![0f64; total * 3];
    let point = |i: usize| -> [f64; 3] { std::array::from_fn(|a| points[i * 3 + a] as f64) };
    for f in 0..count {
        let (a, b, c) = (point(tri[f * 3]), point(tri[f * 3 + 1]), point(tri[f * 3 + 2]));
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        facing[f * 3..f * 3 + 3].copy_from_slice(&n);
        for k in 0..3 {
            for (x, n) in n.iter().enumerate() {
                normal[tri[f * 3 + k] * 3 + x] += n;
            }
        }
    }

    // THE TRIANGLES BY THE CELLS THEY REACH INTO, a cell as wide as most of them.
    let low = |f: usize, a: usize| (0..3).map(|k| points[tri[f * 3 + k] * 3 + a] as f64).fold(f64::INFINITY, f64::min);
    let high = |f: usize, a: usize| (0..3).map(|k| points[tri[f * 3 + k] * 3 + a] as f64).fold(f64::NEG_INFINITY, f64::max);
    let widths: f64 = (0..count).map(|f| (0..3).map(|a| high(f, a) - low(f, a)).fold(f64::NEG_INFINITY, f64::max)).sum();
    let cell = thick.max(widths / count.max(1) as f64);
    let mut size = 64;
    while size < count * 2 {
        size *= 2;
    }
    let (mut head, mut next, mut held) = (vec![-1i32; size], Vec::new(), Vec::new());
    for f in 0..count {
        let from: [i64; 3] = std::array::from_fn(|a| (low(f, a) / cell).floor() as i64);
        let to: [i64; 3] = std::array::from_fn(|a| (high(f, a) / cell).floor() as i64);
        for x in from[0]..=to[0] {
            for y in from[1]..=to[1] {
                for z in from[2]..=to[2] {
                    let slot = (cell_hash(x, y, z) & (size as i32 - 1)) as usize;
                    next.push(head[slot]);
                    head[slot] = held.len() as i32;
                    held.push(f as u32);
                }
            }
        }
    }
    let triangles = Triangles { points, normal, tri, facing, cell, thick, head, next, held };

    // Which way in is, by where a few hundred of the points find one: a mesh may be wound either way.
    let against: i32 = (0..total).step_by((total / 500).max(1)).map(|i| i32::from(triangles.look(i, -1.0).is_some()) - i32::from(triangles.look(i, 1.0).is_some())).sum();
    let way = if against >= 0 { -1.0 } else { 1.0 };
    let mut out = Faces::default();
    for i in 0..total {
        let Some((f, u, v)) = triangles.look(i, way) else { continue };
        out.backed.push(i as u32);
        out.behind.extend((0..3).map(|k| triangles.tri[f * 3 + k] as u32));
        out.share.extend([(1.0 - u - v) as f32, u as f32, v as f32]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two sheets `gap` apart, the second facing the other way.
    fn shell(gap: f32) -> (Vec<f32>, Vec<u32>) {
        let (mut points, mut index) = (Vec::new(), Vec::new());
        for side in 0..2u32 {
            for i in 0..16 {
                points.extend([(i % 4) as f32 * 0.02, (i / 4) as f32 * 0.02, -gap * side as f32]);
            }
            for i in (0..11u32).filter(|i| i % 4 < 3) {
                let [a, b, c, d] = [i, i + 1, i + 4, i + 5].map(|k| k + side * 16);
                index.extend(if side == 0 { [a, b, c, b, d, c] } else { [a, c, b, b, c, d] });
            }
        }
        (points, index)
    }

    #[test]
    fn a_lining_goes_with_its_cloth_and_a_sheet_with_nothing() {
        let (points, index) = shell(0.004);
        let ids: Vec<u32> = (0..32).collect();
        let faces = faces_of(&points, &ids, Some(&index), 1.0);
        assert_eq!(faces.backed.len(), 32);
        for (q, i) in faces.backed.iter().enumerate() {
            assert!(faces.behind[q * 3..q * 3 + 3].iter().all(|b| (*b < 16) != (*i < 16)));
        }
        assert!(faces_of(&points[..48], &ids[..16], Some(&index[..index.len() / 2]), 1.0).backed.is_empty());
        // Further apart than cloth is thick: two garments, not two faces.
        let (points, index) = shell(0.05);
        assert!(faces_of(&points, &ids, Some(&index), 1.0).backed.is_empty());
    }
}
