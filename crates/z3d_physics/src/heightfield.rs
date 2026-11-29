//! What every engine's heightfield ([`Collider::Heightfield`](crate::Collider::Heightfield))
//! shares: checking one, where its samples are, how each square between four samples splits
//! into two triangles, and which triangles holes take away. Every engine is given the same
//! split and the same holes, so a ray or a ball meets the same ground whichever engine a game
//! picks. Avian and Rapier both build their heightfields with parry, so that's here too.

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
/// this way, and parry does with its "zigzag" split.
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

#[cfg(feature = "avian3d")]
use avian3d::parry;
#[cfg(feature = "rapier3d")]
use bevy_rapier3d::parry;

/// The heightfield as parry's shape (Avian's and Rapier's). Parry keeps heights column by
/// column (`heights[row + column * rows]`, its matrix's rows running along Z), centres the
/// grid in X and Z as z3d does, and takes the whole grid's size as its scale. Its squares are
/// split the other way unless told to "zigzag", and its holes are triangles taken away.
#[cfg(any(feature = "avian3d", feature = "rapier3d"))]
pub(crate) fn parry_shape(heights: &[f32], columns: u32, rows: u32, scale: Vec3, holes: &[bool]) -> Result<parry::shape::SharedShape, String> {
    use parry::shape::{HeightField, HeightFieldCellStatus, HeightFieldFlags, SharedShape};
    use parry::utils::Array2;
    check(heights, columns, rows, scale, holes)?;
    let (c, r) = (columns as usize, rows as usize);
    let mut by_column = Vec::with_capacity(c * r);
    for column in 0..c {
        by_column.extend((0..r).map(|row| heights[row * c + column]));
    }
    let mut statuses = Vec::with_capacity((c - 1) * (r - 1));
    for column in 0..columns - 1 {
        for row in 0..rows - 1 {
            let (z_gone, x_gone) = holed(holes, columns, column, row);
            let mut status = HeightFieldCellStatus::ZIGZAG_SUBDIVISION;
            // Parry's "left" triangle of a zigzag square is the one on the +Z side.
            if z_gone {
                status |= HeightFieldCellStatus::LEFT_TRIANGLE_REMOVED;
            }
            if x_gone {
                status |= HeightFieldCellStatus::RIGHT_TRIANGLE_REMOVED;
            }
            statuses.push(status);
        }
    }
    let size = Vec3::new((c - 1) as f32 * scale.x, scale.y, (r - 1) as f32 * scale.z);
    // Fixing internal edges keeps balls rolling smoothly across the triangles' edges instead
    // of bumping on them (Jolt and PhysX do the same by themselves).
    let mut shape = HeightField::with_flags(Array2::new(r, c, by_column), size, HeightFieldFlags::FIX_INTERNAL_EDGES);
    *shape.cells_statuses_mut() = Array2::new(r - 1, c - 1, statuses);
    Ok(SharedShape::new(shape))
}
