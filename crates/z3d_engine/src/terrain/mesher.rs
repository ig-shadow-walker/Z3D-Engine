//! The geometry clipmap: flat grid meshes made once, in rings of detail around the camera,
//! moved to follow it in steps that keep every vertex on the map's pixel grid. The vertex
//! shader lifts them to the heightmap and morphs each ring's outer vertices onto the next
//! ring's coarser grid, so rings meet without cracks.
//!
//! Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
//! Contributors; see LICENSE-Terrain3D.txt): `terrain_3d_mesher.cpp` (itself after Mike J.
//! Savage's geometry clipmaps), and the geomorph in `shaders/main.glsl`'s `vertex()`.
//!
//! Each LOD is twice as coarse as the last. LOD0 is a 4×4 grid of `mesh_size` tiles with a
//! 2-vertex trim around it; each further LOD is a ring of 12 tiles with fills in its gaps.
//! Every LOD has two edge strips on each axis that bridge to the next, placed by where this
//! LOD sits inside the next one's snapped grid.

use bevy::asset::RenderAssetUsages;
use bevy::math::{Vec2, Vec3};
use bevy::mesh::{Indices, Mesh, PrimitiveTopology};

/// The kinds of mesh the clipmap is built from (Terrain3D's `MeshType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MeshType {
    Tile,
    EdgeA,
    EdgeB,
    FillA,
    FillB,
    StandardTrimA,
    StandardTrimB,
    StandardTile,
    StandardEdgeA,
    StandardEdgeB,
}

pub const MESH_TYPES: [MeshType; 10] = [
    MeshType::Tile,
    MeshType::EdgeA,
    MeshType::EdgeB,
    MeshType::FillA,
    MeshType::FillB,
    MeshType::StandardTrimA,
    MeshType::StandardTrimB,
    MeshType::StandardTile,
    MeshType::StandardEdgeA,
    MeshType::StandardEdgeB,
];

impl MeshType {
    /// Quads across (x) and along (z).
    pub fn size(self, mesh_size: u32) -> (u32, u32) {
        let m = mesh_size;
        match self {
            MeshType::Tile | MeshType::StandardTile => (m, m),
            MeshType::EdgeA | MeshType::StandardEdgeA => (2, m * 4 + 8),
            MeshType::EdgeB | MeshType::StandardEdgeB => (m * 4 + 4, 2),
            MeshType::FillA => (4, m),
            MeshType::FillB => (m, 4),
            MeshType::StandardTrimA => (2, m * 4 + 2),
            MeshType::StandardTrimB => (m * 4 + 2, 2),
        }
    }
    /// LOD0's meshes are "standard" grids (every quad split the same way); the others
    /// alternate their diagonals so they line up with the morph.
    pub fn standard(self) -> bool {
        matches!(self, MeshType::StandardTrimA | MeshType::StandardTrimB | MeshType::StandardTile | MeshType::StandardEdgeA | MeshType::StandardEdgeB)
    }
}

/// A flat grid of `size` quads, from (0, 0) along +X and +Z, one unit apart (Terrain3D's
/// `_generate_mesh`). Normals all point up, as Terrain3D's do (Bevy's normal prepass asks for
/// them); the shader works out the real heights and normals.
pub fn grid_mesh(size: (u32, u32), standard: bool) -> Mesh {
    let (w, h) = size;
    let mut positions = Vec::with_capacity(((w + 1) * (h + 1)) as usize);
    for y in 0..=h {
        for x in 0..=w {
            positions.push([x as f32, 0.0, y as f32]);
        }
    }
    let mut indices = Vec::with_capacity((w * h * 6) as usize);
    for y in 0..h {
        for x in 0..w {
            let bl = y * (w + 1) + x;
            let br = bl + 1;
            let tl = (y + 1) * (w + 1) + x;
            let tr = tl + 1;
            // Terrain3D's triangles, wound the other way: Godot's front faces are clockwise,
            // Bevy's counter-clockwise (seen from above).
            if (x + y) % 2 == 0 || standard {
                indices.extend_from_slice(&[bl, tl, tr, bl, tr, br]);
            } else {
                indices.extend_from_slice(&[bl, tl, br, tl, tr, br]);
            }
        }
    }
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    let normals = vec![[0.0f32, 1.0, 0.0]; positions.len()];
    // Unused by the shader, but it makes Bevy's pipeline carry a UV channel, which the shader
    // fills with the LOD for the LOD debug view.
    let uvs = vec![[0.0f32, 0.0]; positions.len()];
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// One mesh instance of the clipmap: its LOD, kind and slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Piece {
    pub lod: u32,
    /// Terrain3D's per-LOD slots: 0 tiles, 1 edges A, 2 edges B, 3 fills A (trims A on LOD0),
    /// 4 fills B (trims B on LOD0).
    pub slot: u32,
    pub instance: u32,
}

impl Piece {
    pub fn mesh_type(&self) -> MeshType {
        match (self.slot, self.lod == 0) {
            (0, true) => MeshType::StandardTile,
            (0, false) => MeshType::Tile,
            (1, true) => MeshType::StandardEdgeA,
            (1, false) => MeshType::EdgeA,
            (2, true) => MeshType::StandardEdgeB,
            (2, false) => MeshType::EdgeB,
            (3, true) => MeshType::StandardTrimA,
            (3, false) => MeshType::FillA,
            (_, true) => MeshType::StandardTrimB,
            (_, false) => MeshType::FillB,
        }
    }
}

/// Every instance of a clipmap with `lods` levels (Terrain3D's `_generate_clipmap`).
pub fn pieces(lods: u32) -> Vec<Piece> {
    let mut out = Vec::new();
    for lod in 0..lods {
        let tiles = if lod == 0 { 16 } else { 12 };
        for (slot, count) in [(0, tiles), (1, 2), (2, 2), (3, 2), (4, 2)] {
            for instance in 0..count {
                out.push(Piece { lod, slot, instance });
            }
        }
    }
    out
}

/// Where every instance's mesh goes for a given clipmap size (Terrain3D's
/// `_generate_offset_data`). Meshes grow along +X+Z from their origin; offsets allow for it.
#[derive(Clone, Debug)]
pub struct Offsets {
    tile_lod0: Vec<Vec2>,
    trim_a: Vec<Vec2>,
    trim_b: Vec<Vec2>,
    tile: Vec<Vec2>,
    fill_a: Vec<Vec2>,
    fill_b: Vec<Vec2>,
    offset_a: f32,
    edge: [[f32; 3]; 2],
}

impl Offsets {
    pub fn new(mesh_size: u32) -> Self {
        let m = mesh_size as f32;
        let v = Vec2::new;
        let (a, b, c) = (m * 2.0 + 2.0, m * 2.0 + 4.0, m * 2.0 + 6.0);
        Offsets {
            // LOD0: a full 4x4 grid of tiles, the outer 12 then the inner 4.
            tile_lod0: vec![
                v(0.0, m), v(m, m), v(m, 0.0), v(m, -m), v(m, -m * 2.0), v(0.0, -m * 2.0), v(-m, -m * 2.0), v(-m * 2.0, -m * 2.0),
                v(-m * 2.0, -m), v(-m * 2.0, 0.0), v(-m * 2.0, m), v(-m, m), v(0.0, 0.0), v(-m, 0.0), v(0.0, -m), v(-m, -m),
            ],
            // LOD0: a fixed 2 unit wide ring around the tiles.
            trim_a: vec![v(m * 2.0, -m * 2.0), v(-m * 2.0 - 2.0, -m * 2.0 - 2.0)],
            trim_b: vec![v(-m * 2.0, -m * 2.0 - 2.0), v(-m * 2.0 - 2.0, m * 2.0)],
            // LOD1+: a 4x4 ring of tiles with a 2 unit gap on each axis for the fills.
            tile: vec![
                v(2.0, m + 2.0), v(m + 2.0, m + 2.0), v(m + 2.0, -2.0), v(m + 2.0, -m - 2.0), v(m + 2.0, -m * 2.0 - 2.0), v(-2.0, -m * 2.0 - 2.0),
                v(-m - 2.0, -m * 2.0 - 2.0), v(-m * 2.0 - 2.0, -m * 2.0 - 2.0), v(-m * 2.0 - 2.0, -m + 2.0), v(-m * 2.0 - 2.0, 2.0), v(-m * 2.0 - 2.0, m + 2.0), v(-m + 2.0, m + 2.0),
            ],
            fill_a: vec![v(m - 2.0, -m * 2.0 - 2.0), v(-m - 2.0, m + 2.0)],
            fill_b: vec![v(m + 2.0, m - 2.0), v(-m * 2.0 - 2.0, -m - 2.0)],
            // Edge pairs sit both before, straddling, or both after, by where this LOD is
            // within the next (test_x / test_z in snap).
            offset_a: a,
            edge: [[a, a, -b], [b, -b, -c]],
        }
    }

    /// An instance's local origin, given where this LOD sits in the next (0-2 per axis).
    fn origin(&self, piece: Piece, test_x: usize, test_z: usize) -> Vec2 {
        let i = piece.instance as usize;
        match piece.slot {
            0 if piece.lod == 0 => self.tile_lod0[i],
            0 => self.tile[i],
            1 => Vec2::new(self.edge[i][test_x], -(self.offset_a + test_z as f32 * 2.0)),
            2 => Vec2::new(-self.offset_a, self.edge[i][test_z]),
            3 if piece.lod == 0 => self.trim_a[i],
            3 => self.fill_a[i],
            _ if piece.lod == 0 => self.trim_b[i],
            _ => self.fill_b[i],
        }
    }
}

/// Where one LOD's centre and edges go for a target (Terrain3D's `snap()`): its snapped
/// position, scale, and which side its edge strips are on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodPlacement {
    pub position: Vec2,
    pub scale: f32,
    pub test_x: usize,
    pub test_z: usize,
}

/// Each LOD's placement for a target position.
pub fn snap(target: Vec3, lods: u32, vertex_spacing: f32) -> Vec<LodPlacement> {
    let snapped = (Vec2::new(target.x, target.z) / vertex_spacing).floor() * vertex_spacing;
    (0..lods)
        .map(|lod| {
            let snap_step = 2f32.powi(lod as i32 + 1) * vertex_spacing;
            let position = (snapped / snap_step).round() * snap_step;
            let next_step = 2f32.powi(lod as i32 + 2) * vertex_spacing;
            let next = (snapped / next_step).round() * next_step;
            let test = |p: f32, n: f32| (((p - n) / snap_step).round() as i32 + 1).clamp(0, 2) as usize;
            LodPlacement { position, scale: 2f32.powi(lod as i32) * vertex_spacing, test_x: test(position.x, next.x), test_z: test(position.y, next.y) }
        })
        .collect()
}

/// A piece's world placement: its origin (y 0) and its scale on X and Z.
pub fn place(offsets: &Offsets, piece: Piece, lod: &LodPlacement) -> (Vec3, f32) {
    let o = offsets.origin(piece, lod.test_x, lod.test_z) * lod.scale + lod.position;
    (Vec3::new(o.x, 0.0, o.y), lod.scale)
}

/// Whether the target has moved far enough to snap again (a whole vertex step on either axis).
pub fn should_snap(last: Option<Vec2>, target: Vec3, vertex_spacing: f32) -> bool {
    match last {
        None => true,
        Some(l) => (l.x - target.x).abs().max((l.y - target.z).abs()) >= vertex_spacing,
    }
}

/// The vertex shader's geomorph, on the CPU (for tests, and the twin of `terrain.wesl`'s):
/// a vertex at `local` in a mesh placed at `origin` with `scale`. Returns its morphed XZ, the
/// vertex grid positions it samples heights from (start, end), and how far it has morphed.
pub fn geomorph(local: Vec2, origin: Vec3, scale: f32, target: Vec3, mesh_size: u32, vertex_spacing: f32) -> (Vec2, Vec2, Vec2, f32) {
    let m = mesh_size as f32;
    let v = Vec2::new(local.x * scale + origin.x, local.y * scale + origin.z);
    let inv_scale = 1.0 / scale;
    let max_xz = (v.x - target.x).abs().max((v.y - target.z).abs());
    let vertex_lerp = super::data::smoothstep(0.0, 1.0, (max_xz * inv_scale - m - 4.0) / (m - 4.0));
    let fract = |x: Vec2| x - x.floor();
    let vertex_fract = fract(local * 0.5) * 2.0;
    let modf = |x: f32, y: f32| x - y * (x / y).floor();
    let shift = if scale < vertex_spacing + 1e-6 {
        // LOD0: from a regular grid to the alternating grid LOD1+ uses.
        let k = (fract(Vec2::splat(modf(v.y * inv_scale, 4.0).round() * modf(v.x * inv_scale, 4.0).round() * 0.25)).x).round();
        vertex_fract.lerp(Vec2::new(vertex_fract.x, -vertex_fract.y), k)
    } else {
        vertex_fract * ((fract(v * 0.25 * inv_scale) - 0.5) * 4.0).round()
    };
    let density = 1.0 / vertex_spacing;
    let start = v * density;
    let end = (v - shift * scale) * density;
    (v - shift * scale * vertex_lerp, start, end, vertex_lerp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Every cell each piece covers, in vertex grid units.
    fn cells(offsets: &Offsets, mesh_size: u32, lod_pieces: &[Piece], lod: &LodPlacement, spacing: f32, out: &mut HashMap<(i64, i64), u32>) {
        for piece in lod_pieces {
            let (origin, scale) = place(offsets, *piece, lod);
            let (w, h) = piece.mesh_type().size(mesh_size);
            let step = (scale / spacing) as i64;
            let ox = (origin.x / spacing).round() as i64;
            let oz = (origin.z / spacing).round() as i64;
            for z in 0..h as i64 * step {
                for x in 0..w as i64 * step {
                    *out.entry((ox + x, oz + z)).or_default() += 1;
                }
            }
        }
    }

    #[test]
    fn rings_fill_each_other_without_gaps_or_overlaps() {
        let (mesh_size, lods, spacing) = (8u32, 5u32, 1.0f32);
        let offsets = Offsets::new(mesh_size);
        let all = pieces(lods);
        assert_eq!(all.len(), 24 + 20 * (lods as usize - 1));
        // Many targets, including negative and between vertices.
        for (i, target) in [Vec3::ZERO, Vec3::new(3.4, 0.0, -7.9), Vec3::new(-101.0, 5.0, 37.5), Vec3::new(255.5, 0.0, -1.0), Vec3::new(13.0, 0.0, 29.0)].into_iter().enumerate() {
            let placements = snap(target, lods, spacing);
            let mut covered = HashMap::new();
            for lod in 0..lods {
                let p = &placements[lod as usize];
                // This LOD's tiles, fills and trims (not its edges) must exactly fill the square
                // around everything finer.
                let body: Vec<Piece> = all.iter().copied().filter(|q| q.lod == lod && q.slot != 1 && q.slot != 2).collect();
                cells(&offsets, mesh_size, &body, p, spacing, &mut covered);
                let half = (2 * mesh_size as i64 + 2) * (p.scale / spacing) as i64;
                let (cx, cz) = ((p.position.x / spacing) as i64, (p.position.y / spacing) as i64);
                assert_eq!(covered.len() as i64, (2 * half) * (2 * half), "target {i}, LOD {lod}: a full square");
                for (&(x, z), &n) in &covered {
                    assert_eq!(n, 1, "target {i}, LOD {lod}: cell ({x}, {z}) drawn {n} times");
                    assert!(x >= cx - half && x < cx + half && z >= cz - half && z < cz + half, "target {i}, LOD {lod}: ({x}, {z}) outside");
                }
                // Then its edges, which fill the gap to the next LOD's hole.
                let edges: Vec<Piece> = all.iter().copied().filter(|q| q.lod == lod && (q.slot == 1 || q.slot == 2)).collect();
                cells(&offsets, mesh_size, &edges, p, spacing, &mut covered);
                assert!(covered.values().all(|&n| n == 1), "target {i}, LOD {lod}: edges overlap");
                if lod + 1 < lods {
                    // The next LOD's hole is exactly what's covered now.
                    let next = &placements[lod as usize + 1];
                    let hole = (mesh_size as i64 + 2) * (next.scale / spacing) as i64;
                    let (nx, nz) = ((next.position.x / spacing) as i64, (next.position.y / spacing) as i64);
                    assert_eq!(covered.len() as i64, (2 * hole) * (2 * hole), "target {i}, LOD {lod}: fills LOD {}'s hole", lod + 1);
                    assert!(covered.keys().all(|&(x, z)| x >= nx - hole && x < nx + hole && z >= nz - hole && z < nz + hole));
                }
            }
        }
    }

    #[test]
    fn snapping_keeps_vertices_on_the_grid() {
        let spacing = 0.5;
        for target in [Vec3::new(10.3, 0.0, -4.2), Vec3::new(-0.01, 0.0, 0.01), Vec3::new(1000.7, 0.0, 333.3)] {
            for (lod, p) in snap(target, 6, spacing).iter().enumerate() {
                assert_eq!(p.scale, spacing * 2f32.powi(lod as i32));
                // Each LOD's centre is on twice its own grid, so its vertices land on its grid
                // and the next LOD's grid lines up.
                let step = 2.0 * p.scale;
                assert!(((p.position.x / step).round() * step - p.position.x).abs() < 1e-3);
                assert!(((p.position.y / step).round() * step - p.position.y).abs() < 1e-3);
                // And it stays within one step of the target.
                assert!((p.position.x - target.x).abs() <= step && (p.position.y - target.z).abs() <= step);
            }
        }
        assert!(should_snap(None, Vec3::ZERO, 1.0));
        assert!(!should_snap(Some(Vec2::ZERO), Vec3::new(0.9, 0.0, -0.9), 1.0));
        assert!(should_snap(Some(Vec2::ZERO), Vec3::new(0.0, 0.0, 1.0), 1.0));
    }

    #[test]
    fn outer_vertices_morph_onto_the_coarser_grid() {
        let (mesh_size, lods, spacing) = (16u32, 4u32, 1.0f32);
        let offsets = Offsets::new(mesh_size);
        for target in [Vec3::new(0.2, 0.0, 0.7), Vec3::new(-37.4, 0.0, 12.9), Vec3::new(5.5, 0.0, -60.1)] {
            let placements = snap(target, lods, spacing);
            for piece in pieces(lods - 1) {
                let p = &placements[piece.lod as usize];
                let (origin, scale) = place(&offsets, piece, p);
                let (w, h) = piece.mesh_type().size(mesh_size);
                for z in 0..=h {
                    for x in 0..=w {
                        let (morphed, start, end, lerp) = geomorph(Vec2::new(x as f32, z as f32), origin, scale, target, mesh_size, spacing);
                        // Heights come from pixels: start and end are on the vertex grid.
                        assert!((start - start.round()).length() < 1e-3 && (end - end.round()).length() < 1e-3);
                        // A vertex on the ring's outer border has fully morphed, onto a vertex of
                        // the next LOD (twice as coarse), so the rings meet without T-junctions.
                        let world = Vec2::new(origin.x + x as f32 * scale, origin.z + z as f32 * scale);
                        let rel = (world - p.position) / scale;
                        // The ring's outer border is the next LOD's hole's border.
                        let next = &placements[piece.lod as usize + 1];
                        let rel_next = (world - next.position) / next.scale;
                        let border = rel_next.x.abs().max(rel_next.y.abs()) >= mesh_size as f32 + 2.0 - 1e-3;
                        if border {
                            assert!((lerp - 1.0).abs() < 1e-5, "LOD {}: lerp {lerp} at the border", piece.lod);
                            let coarse = 2.0 * scale / spacing;
                            assert!(((end / coarse) - (end / coarse).round()).length() < 1e-3, "LOD {}: end {end} off the coarse grid", piece.lod);
                            assert!((morphed - end * spacing).length() < 1e-3);
                        }
                        // The inner border of LOD1+ is unmorphed, matching the finer ring's outside.
                        if piece.lod > 0 && rel.x.abs().max(rel.y.abs()) <= mesh_size as f32 + 2.0 + 1e-3 {
                            assert_eq!(lerp, 0.0);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn meshes_are_grids() {
        // Every triangle faces up (counter-clockwise from above, Bevy's front face).
        for standard in [false, true] {
            let mesh = grid_mesh((4, 3), standard);
            let Some(bevy::mesh::VertexAttributeValues::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
            let idx: Vec<usize> = mesh.indices().unwrap().iter().collect();
            for t in idx.chunks(3) {
                let (a, b, c) = (Vec3::from(p[t[0]]), Vec3::from(p[t[1]]), Vec3::from(p[t[2]]));
                assert!((b - a).cross(c - a).y > 0.0, "triangle {t:?} faces down");
            }
        }
        let mesh = grid_mesh((3, 2), false);
        assert_eq!(mesh.count_vertices(), 4 * 3);
        assert_eq!(mesh.indices().unwrap().len(), 3 * 2 * 6);
        assert_eq!(MeshType::EdgeA.size(48), (2, 200));
        assert_eq!(MeshType::StandardTrimB.size(48), (194, 2));
    }
}
