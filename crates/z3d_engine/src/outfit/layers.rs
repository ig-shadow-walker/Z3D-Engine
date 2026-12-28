//! WHAT OF THE BODY LIES OVER A GARMENT, piece by piece: belts and their buckles, pouches, buttons, a
//! cape. That is what the garment is kept under, where the rest is what it's kept out of. A port of the
//! platform's `cloth-layers.ts`, number for number.
//!
//! BOTH WAYS ARE LOOKED: from a point in to its bone's line, and as far out the other way. Skin and
//! what is worn under a garment have the garment outside them. What lies over it has it inside, and
//! nothing of it outside. Points with both, or neither, say nothing. Then each PIECE of the mesh (what
//! its triangles join) is as most of its points say, whole: half a belt isn't under what the other
//! half is over.

use super::cells::{CellTable, corner, corners, fill_triangles, weld};

/// Numbers of metres: how far in and out a garment is looked for, and how near the line it must be.
const INWARD: f64 = 0.12;
const OUTWARD: f64 = 0.3;
const BESIDE_LINE: f64 = 0.009;
/// About this many points of the body are asked.
const ASKED: usize = 7000;
/// With fewer of a piece's votes one way than this share, the piece is that of the others; between,
/// each point is as those near it.
const CLEAR_CUT: f64 = 0.8;

pub struct LayerMesh<'a> {
    pub points: &'a [f32],
    pub index: Option<&'a [u32]>,
    /// Each point's bone (the one that carries most of it), as the skeleton numbers them, and its limb.
    pub bone: Vec<u16>,
    pub limb: Vec<u16>,
}

/// The garment as points close enough together that no line passes between them.
struct Cloth {
    points: Vec<f64>,
    table: CellTable,
}

/// For each of `body`'s meshes, 1 for each point that lies over `garment`; `None` for one with none.
/// `lines`: each bone's line, six numbers (from its joint to the next one's). `is_arm`: whether a limb
/// is an arm: a sleeve says nothing of what lies on the hips beside it. `metre`: units in a metre.
pub fn lying_over(body: &[LayerMesh], garment: &LayerMesh, lines: &[f32], is_arm: &dyn Fn(u16) -> bool, metre: f64) -> Vec<Option<Vec<u8>>> {
    let total: usize = body.iter().map(|mesh| mesh.points.len() / 3).sum();
    if total == 0 {
        return vec![None; body.len()];
    }

    // THE GARMENT, its sleeves apart from the rest.
    let spacing = 0.009 * metre;
    let (more, from) = fill_triangles(garment.points, garment.index, spacing);
    let mut every = garment.points.to_vec();
    every.extend(more.iter().map(|v| *v as f32));
    let (ids, _) = weld(&every, 0.6 * spacing);
    let mut cloth: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
    let own = garment.points.len() / 3;
    let mut kept = 0;
    for i in 0..every.len() / 3 {
        if ids[i] != kept {
            continue;
        }
        kept += 1;
        let point = if i < own { i } else { from[i - own] as usize };
        cloth[usize::from(is_arm(garment.limb[point]))].extend(every[i * 3..i * 3 + 3].iter().map(|v| *v as f64));
    }
    let step = 0.02 * metre;
    let cloth = cloth.map(|points| Cloth { table: CellTable::new(&points, step), points });

    // Votes: 1 over, -1 under, 0 nothing to say.
    let ask = |mesh: &LayerMesh, i: usize| -> i32 {
        let p: [f64; 3] = std::array::from_fn(|a| mesh.points[i * 3 + a] as f64);
        let b = mesh.bone[i] as usize * 6;
        let line = |k: usize| lines[b + k] as f64;
        let e = [line(3) - line(0), line(4) - line(1), line(5) - line(2)];
        let long = e[0] * e[0] + e[1] * e[1] + e[2] * e[2];
        let t = if long > 1e-18 { (((p[0] - line(0)) * e[0] + (p[1] - line(1)) * e[1] + (p[2] - line(2)) * e[2]) / long).clamp(0.0, 1.0) } else { 0.0 };
        let d: [f64; 3] = std::array::from_fn(|a| line(a) + e[a] * t - p[a]);
        let far = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if far < 0.01 * metre {
            return 0;
        }
        let d = d.map(|v| v / far);
        let cloth = &cloth[usize::from(is_arm(mesh.limb[i]))];
        let wide = BESIDE_LINE * metre;
        let look = |way: f64, most: f64| -> f64 {
            let mut found = f64::INFINITY;
            let mut s = 0.0;
            while s <= most && found == f64::INFINITY {
                cloth.table.round(&cloth.points, std::array::from_fn(|a| p[a] + way * d[a] * s), step, |j, _| {
                    let g: [f64; 3] = std::array::from_fn(|a| cloth.points[j * 3 + a] - p[a]);
                    let along = way * (g[0] * d[0] + g[1] * d[1] + g[2] * d[2]);
                    if along <= 0.0 || along >= found || g[0] * g[0] + g[1] * g[1] + g[2] * g[2] - along * along > wide * wide {
                        return;
                    }
                    found = along;
                });
                s += step;
            }
            found
        };
        let outward = look(-1.0, OUTWARD * metre);
        let inward = look(1.0, far.min(INWARD * metre));
        match (inward.is_finite(), outward.is_finite()) {
            // Cloth right against it on both sides of the line's reckoning: whichever is plainly nearer.
            (true, true) if inward.min(outward) > 0.02 * metre => 0,
            (true, true) => {
                if inward * 3.0 < outward {
                    1
                } else if outward * 3.0 < inward {
                    -1
                } else {
                    0
                }
            }
            (true, false) => 1,
            (false, true) => -1,
            (false, false) => 0,
        }
    };

    body.iter()
        .map(|mesh| {
            let count = mesh.points.len() / 3;
            // ITS PIECES: the points its triangles join.
            let (ids, welded) = weld(mesh.points, 1e-4 * metre);
            let mut root: Vec<u32> = (0..welded as u32).collect();
            fn top(root: &mut [u32], mut i: usize) -> usize {
                while root[i] as usize != i {
                    root[i] = root[root[i] as usize];
                    i = root[i] as usize;
                }
                i
            }
            let mut f = 0;
            while f + 2 < corners(mesh.index, count) {
                let a = top(&mut root, ids[corner(mesh.index, f)] as usize);
                for k in 1..3 {
                    let b = top(&mut root, ids[corner(mesh.index, f + k)] as usize);
                    if a != b {
                        root[b] = top(&mut root, a) as u32;
                    }
                }
                f += 3;
            }
            let mut size = vec![0usize; welded];
            let piece: Vec<usize> = ids.iter().map(|id| top(&mut root, *id as usize)).collect();
            for p in &piece {
                size[*p] += 1;
            }

            // A few points of each piece are asked: more of a large one, and enough of a small one.
            let (mut met, mut yes, mut no) = (vec![0usize; welded], vec![0u32; welded], vec![0u32; welded]);
            let mut asked: Vec<f64> = Vec::new();
            let mut said: Vec<(usize, f64)> = Vec::new();
            for i in 0..count {
                let p = piece[i];
                let every = ((size[p] as f64 / 16f64.max((ASKED * size[p]) as f64 / total as f64)).floor() as usize).max(1);
                met[p] += 1;
                if !met[p].is_multiple_of(every) {
                    continue;
                }
                let vote = ask(mesh, i);
                if vote == 0 {
                    continue;
                }
                if vote > 0 {
                    yes[p] += 1;
                } else {
                    no[p] += 1;
                }
                asked.extend(mesh.points[i * 3..i * 3 + 3].iter().map(|v| *v as f64));
                said.push((p, vote as f64));
            }

            let near = 0.05 * metre;
            let mut votes: Option<CellTable> = None;
            let mut out = vec![0u8; count];
            for i in 0..count {
                let p = piece[i];
                let all = (yes[p] + no[p]) as f64;
                if yes[p] == 0 {
                    continue;
                }
                if yes[p] as f64 >= CLEAR_CUT * all {
                    out[i] = 1;
                } else if (no[p] as f64) < CLEAR_CUT * all {
                    // One piece of both: a body and its belt made as one. Each point as those of the piece
                    // near it said.
                    let table = votes.get_or_insert_with(|| CellTable::new(&asked, near));
                    let mut sum = 0.0;
                    table.round(&asked, std::array::from_fn(|a| mesh.points[i * 3 + a] as f64), near, |j, apart| {
                        if said[j].0 == p {
                            sum += said[j].1 * (1.0 - apart.sqrt() / near);
                        }
                    });
                    out[i] = u8::from(sum > 0.0);
                }
            }
            out.contains(&1).then_some(out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tube round the y axis from -0.3 to 0.3, `radius` thick.
    fn tube(radius: f64, low: f64, high: f64) -> (Vec<f32>, Vec<u32>) {
        let (round, rows) = (48u32, ((high - low) / 0.02).round() as u32);
        let (mut points, mut index) = (Vec::new(), Vec::new());
        for row in 0..=rows {
            for k in 0..round {
                let turn = k as f64 / round as f64 * std::f64::consts::TAU;
                points.extend([(turn.cos() * radius) as f32, (low + (high - low) * row as f64 / rows as f64) as f32, (turn.sin() * radius) as f32]);
            }
        }
        for row in 0..rows {
            for k in 0..round {
                let [a, b] = [row * round + k, row * round + (k + 1) % round];
                index.extend([a, b, a + round, b, b + round, a + round]);
            }
        }
        (points, index)
    }

    #[test]
    fn a_belt_lies_over_a_skirt_and_the_body_doesnt() {
        let mesh = |(points, index): &(Vec<f32>, Vec<u32>)| -> (usize, Vec<f32>, Vec<u32>) { (points.len() / 3, points.clone(), index.clone()) };
        let (body, belt, skirt) = (mesh(&tube(0.1, -0.3, 0.3)), mesh(&tube(0.135, -0.04, 0.04)), mesh(&tube(0.12, -0.3, 0.3)));
        let layer = |(count, points, index): &(usize, Vec<f32>, Vec<u32>)| {
            let (points, index): (&[f32], &[u32]) = (Box::leak(points.clone().into_boxed_slice()), Box::leak(index.clone().into_boxed_slice()));
            LayerMesh { points, index: Some(index), bone: vec![0; *count], limb: vec![0; *count] }
        };
        let lines = [0.0, -0.3, 0.0, 0.0, 0.3, 0.0];
        let over = lying_over(&[layer(&body), layer(&belt)], &layer(&skirt), &lines, &|_| false, 1.0);
        assert!(over[0].is_none());
        assert!(over[1].as_ref().is_some_and(|o| o.iter().all(|v| *v == 1)));
    }
}
