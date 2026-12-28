//! Points by the cell of space they're in, asked for what is round a place; points at one place told
//! as one; and points put inside large triangles. Ports of the platform's `cloth-skin.ts › CellTable`,
//! `weld.ts` and `surface-points.ts`, number for number.

/// The slot a cell's points are kept under, before the table's mask.
pub fn cell_hash(x: i64, y: i64, z: i64) -> i32 {
    (x as i32).wrapping_mul(73_856_093) ^ (y as i32).wrapping_mul(19_349_663) ^ (z as i32).wrapping_mul(83_492_791)
}

/// Points (three numbers each) in a table by the cell they're in. The points themselves stay with
/// whoever has them, and are given again each time.
pub struct CellTable {
    head: Vec<i32>,
    next: Vec<i32>,
    mask: i32,
    cell: f64,
    scaled: f64,
}

impl CellTable {
    pub fn new<P: Copy + Into<f64>>(points: &[P], cell: f64) -> CellTable {
        let count = points.len() / 3;
        let mut size = 64;
        while size < count * 2 {
            size *= 2;
        }
        let mut table = CellTable { head: vec![-1; size], next: vec![-1; count], mask: size as i32 - 1, cell, scaled: cell };
        table.fill(points, 1.0);
        table
    }

    fn slot(&self, x: i64, y: i64, z: i64) -> usize {
        (cell_hash(x, y, z) & self.mask) as usize
    }

    /// Reads the points again, where they are now, the cells `scale` times as wide.
    pub fn fill<P: Copy + Into<f64>>(&mut self, points: &[P], scale: f64) {
        self.scaled = self.cell * scale;
        self.head.fill(-1);
        for i in 0..self.next.len() {
            let c = |a: usize| (points[i * 3 + a].into() / self.scaled).floor() as i64;
            let slot = self.slot(c(0), c(1), c(2));
            self.next[i] = self.head[slot];
            self.head[slot] = i as i32;
        }
    }

    /// Calls `each` with every point within `within` of a place, and its squared distance. `within`: no
    /// more than a cell.
    pub fn round<P: Copy + Into<f64>>(&self, points: &[P], at: [f64; 3], within: f64, mut each: impl FnMut(usize, f64)) {
        let cell = |v: f64| (v / self.scaled).floor() as i64;
        let most = within * within;
        let low = at.map(|v| cell(v - within));
        let high = at.map(|v| cell(v + within));
        for cx in low[0]..=high[0] {
            for cy in low[1]..=high[1] {
                for cz in low[2]..=high[2] {
                    let mut i = self.head[self.slot(cx, cy, cz)];
                    while i >= 0 {
                        let n = i as usize;
                        i = self.next[n];
                        let p: [f64; 3] = std::array::from_fn(|a| points[n * 3 + a].into());
                        // Two cells may share a slot: a point is answered for its own.
                        if cell(p[0]) != cx || cell(p[1]) != cy || cell(p[2]) != cz {
                            continue;
                        }
                        let apart = (p[0] - at[0]).powi(2) + (p[1] - at[1]).powi(2) + (p[2] - at[2]).powi(2);
                        if apart <= most {
                            each(n, apart);
                        }
                    }
                }
            }
        }
    }
}

/// Which points are at one place: `ids[i]` is point i's, numbered in the order they're first met.
pub fn weld(points: &[f32], tolerance: f64) -> (Vec<u32>, usize) {
    let count = points.len() / 3;
    let mut size = 16;
    while size < count * 2 {
        size *= 2;
    }
    let mask = size as i32 - 1;
    let mut table = vec![-1i32; size];
    let mut ids = vec![0u32; count];
    let cell = |i: usize| -> [i64; 3] { std::array::from_fn(|a| (points[i * 3 + a] as f64 / tolerance + 0.5).floor() as i64) };
    let mut found = 0;
    for i in 0..count {
        let here = cell(i);
        let mut slot = (cell_hash(here[0], here[1], here[2]) & mask) as usize;
        loop {
            let first = table[slot];
            if first < 0 {
                table[slot] = i as i32;
                ids[i] = found as u32;
                found += 1;
                break;
            }
            if cell(first as usize) == here {
                ids[i] = ids[first as usize];
                break;
            }
            slot = (slot + 1) & mask as usize;
        }
    }
    (ids, found)
}

/// The corners of a mesh's triangles, three each: its index, or its points in order.
pub fn corner(index: Option<&[u32]>, k: usize) -> usize {
    index.map_or(k, |index| index[k] as usize)
}

pub fn corners(index: Option<&[u32]>, points: usize) -> usize {
    index.map_or(points, <[u32]>::len)
}

pub fn apart(points: &[f32], p: usize, q: usize) -> f64 {
    let d = |a: usize| points[p * 3 + a] as f64 - points[q * 3 + a] as f64;
    (d(0) * d(0) + d(1) * d(1) + d(2) * d(2)).sqrt()
}

/// Points inside every triangle with a side longer than `spacing`, so no place on the surface is much
/// further than that from a point: where each is, and the corner nearest it.
pub fn fill_triangles(points: &[f32], index: Option<&[u32]>, spacing: f64) -> (Vec<f64>, Vec<u32>) {
    const MOST: usize = 400_000;
    let (mut at, mut from) = (Vec::new(), Vec::new());
    let mut f = 0;
    while f + 2 < corners(index, points.len() / 3) && from.len() < MOST {
        let (a, b, c) = (corner(index, f), corner(index, f + 1), corner(index, f + 2));
        f += 3;
        let longest = apart(points, a, b).max(apart(points, b, c)).max(apart(points, a, c));
        if longest.partial_cmp(&spacing) != Some(std::cmp::Ordering::Greater) {
            continue;
        }
        // A sliver a metre long is cut no finer than this: it's one triangle, not the garment.
        let steps = ((longest / spacing).ceil() as usize).min(64);
        for i in 0..=steps {
            for j in 0..=steps - i {
                let k = steps - i - j;
                // The corners themselves are there already.
                if i == steps || j == steps || k == steps {
                    continue;
                }
                let (u, v, w) = (i as f64 / steps as f64, j as f64 / steps as f64, k as f64 / steps as f64);
                for x in 0..3 {
                    at.push(points[a * 3 + x] as f64 * u + points[b * 3 + x] as f64 * v + points[c * 3 + x] as f64 * w);
                }
                from.push(if u >= v && u >= w { a } else if v >= w { b } else { c } as u32);
            }
        }
    }
    (at, from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_finds_what_is_round_a_place() {
        let points: Vec<f32> = (0..1000).flat_map(|i| [(i % 10) as f32 * 0.1 - 0.5, (i / 10 % 10) as f32 * 0.1 - 0.5, (i / 100) as f32 * 0.1 - 0.5]).collect();
        let mut table = CellTable::new(&points, 0.15);
        for scale in [1.0, 2.0] {
            table.fill(&points, scale);
            for at in [[0.02, -0.31, 0.18], [-0.5, -0.5, -0.5], [2.0, 0.0, 0.0]] {
                let mut found = Vec::new();
                table.round(&points, at, 0.15, |i, _| found.push(i));
                found.sort_unstable();
                let all: Vec<usize> = (0..1000).filter(|i| (0..3).map(|a| (points[i * 3 + a] as f64 - at[a]).powi(2)).sum::<f64>() <= 0.15 * 0.15).collect();
                assert_eq!(found, all);
            }
        }
    }

    #[test]
    fn points_at_one_place_are_one() {
        let (ids, count) = weld(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.000_001, 0.0, 0.0, 1.0, 0.0, 0.0], 1e-5);
        assert_eq!((ids, count), (vec![0, 1, 0, 1], 2));
    }
}
