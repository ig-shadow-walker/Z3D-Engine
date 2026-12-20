//! What every engine's heightfield ([`Collider::Heightfield`](crate::Collider::Heightfield))
//! shares: checking one, where its samples are, how each square between four samples splits
//! into two triangles, and which triangles holes take away. Every engine is given the same
//! split and the same holes, so a ray or a ball meets the same ground whichever engine a game
//! picks.

use bevy::prelude::*;

/// Why a heightfield's fields don't make one, if they don't.
pub(crate) fn check(heights: &[f32], columns: u32, rows: u32, scale: Vec3, holes: &[bool]) -> Result<(), String> {
    if columns < 2 || rows < 2 {
        return Err(format!("a Heightfield collider needs at least 2 columns and 2 rows of samples; it has {columns} by {rows}"));
    }
    let samples = u64::from(columns) * u64::from(rows);
    // Triangles name their corners by sample index, as 32-bit numbers.
    if samples > u64::from(u32::MAX) {
        return Err(format!("a Heightfield collider of {columns} by {rows} samples is too big; split it into several"));
    }
    if heights.len() as u64 != samples {
        return Err(format!("a Heightfield collider of {columns} by {rows} samples needs {samples} heights; it has {}", heights.len()));
    }
    if !holes.is_empty() && holes.len() as u64 != samples {
        return Err(format!("a Heightfield collider's holes are either empty or one per sample ({samples}); it has {}", holes.len()));
    }
    if !(scale.is_finite() && scale.min_element() > 0.0) {
        return Err(format!("a Heightfield collider's scale must be more than 0 on every axis; it's {scale}"));
    }
    if let Some(i) = heights.iter().position(|h| !h.is_finite()) {
        return Err(format!("a Heightfield collider's height {i} is {}; mark holes in `holes` instead", heights[i]));
    }
    Ok(())
}

/// Sample (`column`, `row`)'s place in the collider's own space: the grid is centred in X and
/// Z, and heights are measured from the collider's origin.
pub(crate) fn point(columns: u32, rows: u32, scale: Vec3, column: u32, row: u32, height: f32) -> Vec3 {
    Vec3::new(
        (column as f32 - (columns - 1) as f32 / 2.0) * scale.x,
        height * scale.y,
        (row as f32 - (rows - 1) as f32 / 2.0) * scale.z,
    )
}

/// The two triangles of the square whose first corner is sample (`column`, `row`), split along
/// the diagonal to (`column + 1`, `row + 1`): sample indices, wound counter-clockwise seen from
/// above. First the triangle on the diagonal's +Z side (with corner (`column`, `row + 1`)), then
/// the one on its +X side (with corner (`column + 1`, `row`)). Jolt and PhysX can split squares
/// this way.
pub(crate) fn triangles(columns: u32, column: u32, row: u32) -> [[u32; 3]; 2] {
    let at = |c: u32, r: u32| r * columns + c;
    let (corner, opposite) = (at(column, row), at(column + 1, row + 1));
    [[corner, at(column, row + 1), opposite], [corner, opposite, at(column + 1, row)]]
}

/// Whether holes take away the square's two triangles (in the order of [`triangles`]): a hole
/// sample takes away every triangle it's a corner of, as Jolt does with its own holes.
pub(crate) fn holed(holes: &[bool], columns: u32, column: u32, row: u32) -> (bool, bool) {
    if holes.is_empty() {
        return (false, false);
    }
    let hole = |c: u32, r: u32| holes[(r * columns + c) as usize];
    let on_diagonal = hole(column, row) || hole(column + 1, row + 1);
    (on_diagonal || hole(column, row + 1), on_diagonal || hole(column + 1, row))
}
