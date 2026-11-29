//! The instancer: meshes scattered over the terrain (grass, rocks, bushes), kept in the
//! regions and drawn with GPU instancing and LODs. A port of Terrain3D's `Terrain3DInstancer`
//! (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and Contributors; see
//! LICENSE-Terrain3D.txt).
//!
//! As in Terrain3D, each region keeps its instances by mesh asset and by **cell**: a square of
//! [`CELL_SIZE`] × [`CELL_SIZE`] pixels (32 m at 1 m spacing). Cells are what's drawn, culled
//! and switched between LODs ([`super::instance_draw`]). The mesh assets themselves are
//! `[[meshes]]` in `terrain.toml` ([`super::instance_assets`]); a mesh's id is its place in
//! that list. Each region's instances are saved in `<location>.instances.bin` (FORMAT.md).
//!
//! The API, for the editor, the recipes and game code (change the terrain through
//! `Assets<TerrainData>::get_mut` and the instances on screen follow, cell by cell):
//!
//! - [`TerrainData::add_instances`]`(mesh, &[Transform])`: instances at world transforms
//!   (Terrain3D's `add_transforms`); [`TerrainData::add_instances_colored`] with a tint each.
//! - [`TerrainData::add_at`]`(mesh, area, density, &rules)`: scatter by the rules in an area,
//!   a brush dab (Terrain3D's `add_instances`).
//! - [`TerrainData::remove_in`]`(area, mesh)`: remove instances of one mesh, or every mesh.
//! - [`TerrainData::clear_instances`]`(mesh)`: remove every instance of a mesh.
//! - [`TerrainData::update_transforms`]`(area)`: put instances back on the ground after the
//!   heights there changed (instances over new holes are removed).
//! - [`TerrainData::instances_in`], [`TerrainData::instance_count`]: what's there.
//! - [`super::scatter::scatter`]`(data, mesh, &rules)`: scatter over the whole terrain.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use bevy::math::{IVec2, Quat, UVec2, Vec2, Vec3};
use bevy::prelude::Transform;
use serde::{Deserialize, Serialize};

use super::data::TerrainData;
use super::scatter::ScatterRules;

/// A cell's side in pixels (Terrain3D's `CELL_SIZE`).
pub const CELL_SIZE: u32 = 32;

/// The instances file's first four bytes.
pub const INSTANCES_MAGIC: [u8; 4] = *b"Z3DI";
/// The instances file version this engine reads and writes.
pub const INSTANCES_VERSION: u32 = 1;
/// Bytes per instance in the instances file.
pub const INSTANCE_BYTES: usize = 44;

/// One instance, in its region's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Instance {
    /// X and Z in pixels (vertex grid units) from the region's corner, Y in metres. Pixels,
    /// not metres, so the instances stay on their spot when the vertex spacing changes.
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    /// A tint multiplied onto the mesh's colour, sRGB (white: none). Terrain3D's instance
    /// colour.
    pub color: [u8; 4],
}

/// The tint that changes nothing.
pub const WHITE: [u8; 4] = [255, 255, 255, 255];

/// One mesh's instances in one cell.
#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub instances: Vec<Instance>,
    /// Changes whenever the instances do, so the drawing redraws only changed cells.
    revision: u64,
}

impl PartialEq for Cell {
    fn eq(&self, other: &Self) -> bool {
        self.instances == other.instances
    }
}

impl Cell {
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A region's instances: by mesh id, then cell (Terrain3D's `Region::_instances`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Instances {
    /// (mesh id, cell x, cell z) → the cell. Sorted, so files are written the same every time.
    cells: BTreeMap<(u32, u32, u32), Cell>,
}

impl Instances {
    pub fn is_empty(&self) -> bool {
        self.cells.values().all(|c| c.instances.is_empty())
    }
    /// Every non-empty cell: (mesh id, cell, the cell).
    pub fn cells(&self) -> impl Iterator<Item = (u32, UVec2, &Cell)> {
        self.cells.iter().filter(|(_, c)| !c.instances.is_empty()).map(|(&(m, x, z), c)| (m, UVec2::new(x, z), c))
    }
    pub fn cell(&self, mesh: u32, cell: UVec2) -> Option<&Cell> {
        self.cells.get(&(mesh, cell.x, cell.y))
    }
    /// The mesh ids that have instances here.
    pub fn meshes(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.cells().map(|(m, _, _)| m).collect();
        ids.dedup();
        ids
    }
    pub fn count(&self, mesh: Option<u32>) -> usize {
        self.cells().filter(|(m, _, _)| mesh.is_none_or(|id| id == *m)).map(|(_, _, c)| c.instances.len()).sum()
    }
    /// Adds an instance to the cell its position is in.
    pub fn push(&mut self, mesh: u32, region_size: u32, instance: Instance) {
        let cell = cell_of(instance.position, region_size);
        let entry = self.cells.entry((mesh, cell.x, cell.y)).or_default();
        entry.instances.push(instance);
        entry.revision = next_revision();
    }
    /// Keeps the instances `keep` says yes to, letting it change them; returns how many were
    /// removed or changed. `keep` gets the mesh id and the instance.
    pub fn retain_mut(&mut self, mut keep: impl FnMut(u32, &mut Instance) -> bool) -> usize {
        let mut touched = 0;
        for (&(mesh, _, _), cell) in self.cells.iter_mut() {
            let mut changed = 0;
            cell.instances.retain_mut(|i| {
                let before = *i;
                let kept = keep(mesh, i);
                changed += usize::from(!kept || *i != before);
                kept
            });
            touched += changed;
            if changed > 0 {
                cell.revision = next_revision();
            }
        }
        self.cells.retain(|_, c| !c.instances.is_empty());
        touched
    }
    /// Removes every instance of a mesh; returns how many.
    pub fn clear_mesh(&mut self, mesh: u32) -> usize {
        let n = self.count(Some(mesh));
        self.cells.retain(|&(m, _, _), _| m != mesh);
        n
    }
}

/// The cell a region-space position is in (Terrain3D's `_get_cell`), kept inside the region.
pub fn cell_of(position: Vec3, region_size: u32) -> UVec2 {
    let last = (region_size / CELL_SIZE).max(1) - 1;
    let axis = |v: f32| ((v.floor().max(0.0) as u32) / CELL_SIZE).min(last);
    UVec2::new(axis(position.x), axis(position.z))
}

/// An area of the world, on X and Z, for editing instances.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Area {
    /// The whole terrain.
    #[default]
    Everywhere,
    /// A circle: its centre (world X, Z) and radius in metres.
    Circle { center: [f32; 2], radius: f32 },
    /// A rectangle from its lowest X, Z corner to its highest.
    Rect { min: [f32; 2], max: [f32; 2] },
}

impl Area {
    pub fn circle(center: Vec2, radius: f32) -> Self {
        Area::Circle { center: center.into(), radius }
    }
    pub fn rect(min: Vec2, max: Vec2) -> Self {
        Area::Rect { min: min.min(max).into(), max: min.max(max).into() }
    }
    /// Whether a world position (X, Z) is inside.
    pub fn contains(&self, p: Vec2) -> bool {
        match *self {
            Area::Everywhere => true,
            Area::Circle { center, radius } => p.distance_squared(center.into()) < radius * radius,
            Area::Rect { min, max } => p.x >= min[0] && p.y >= min[1] && p.x < max[0] && p.y < max[1],
        }
    }
    /// The rectangle around it (`None`: everywhere).
    pub fn bounds(&self) -> Option<(Vec2, Vec2)> {
        match *self {
            Area::Everywhere => None,
            Area::Circle { center, radius } => Some((Vec2::from(center) - radius, Vec2::from(center) + radius)),
            Area::Rect { min, max } => Some((min.into(), max.into())),
        }
    }
}

impl TerrainData {
    /// A region-space instance position as a world position.
    pub fn instance_to_world(&self, location: IVec2, position: Vec3) -> Vec3 {
        let size = self.region_size() as f32;
        let s = self.vertex_spacing();
        Vec3::new((location.x as f32 * size + position.x) * s, position.y, (location.y as f32 * size + position.z) * s)
    }
    /// A world position in its region's space, and that region's location.
    pub fn world_to_instance(&self, world: Vec3) -> (IVec2, Vec3) {
        let location = self.region_location(world);
        let size = self.region_size() as f32;
        let s = self.vertex_spacing();
        (location, Vec3::new(world.x / s - location.x as f32 * size, world.y, world.z / s - location.y as f32 * size))
    }
    /// An instance's world transform.
    pub fn instance_transform(&self, location: IVec2, instance: &Instance) -> Transform {
        Transform { translation: self.instance_to_world(location, instance.position), rotation: instance.rotation, scale: instance.scale }
    }

    fn check_mesh(&self, mesh: u32) -> Result<(), String> {
        let count = self.settings.meshes.len();
        if (mesh as usize) < count {
            Ok(())
        } else if count == 0 {
            Err(format!("mesh {mesh}: terrain.toml has no [[meshes]]"))
        } else {
            Err(format!("mesh {mesh}: terrain.toml's [[meshes]] go from 0 to {}", count - 1))
        }
    }

    /// Adds instances of a mesh at world transforms (Terrain3D's `add_transforms`). Each is
    /// raised by the mesh's `height_offset` along its own up axis and goes in the region and
    /// cell under it; those outside every region are dropped. Returns how many were added.
    pub fn add_instances(&mut self, mesh: u32, transforms: &[Transform]) -> Result<usize, String> {
        let colored: Vec<(Transform, [u8; 4])> = transforms.iter().map(|t| (*t, WHITE)).collect();
        self.add_instances_colored(mesh, &colored)
    }

    /// [`add_instances`](Self::add_instances), with a tint for each (sRGB; white: none).
    pub fn add_instances_colored(&mut self, mesh: u32, transforms: &[(Transform, [u8; 4])]) -> Result<usize, String> {
        self.check_mesh(mesh)?;
        let offset = self.settings.meshes[mesh as usize].height_offset;
        let size = self.region_size();
        let mut added = 0;
        for (t, color) in transforms {
            let mut world = t.translation;
            // Terrain3D offsets along the basis' up column, which carries the scale.
            world += t.rotation * Vec3::new(0.0, t.scale.y, 0.0) * offset;
            let (location, position) = self.world_to_instance(world);
            let Some(region) = self.region_mut(location) else { continue };
            region.instances.push(mesh, size, Instance { position, rotation: t.rotation, scale: t.scale, color: *color });
            region.modified = true;
            added += 1;
        }
        Ok(added)
    }

    /// Scatters instances of a mesh in an area by the rules, `density` per square metre (0 or
    /// less: the rules' density, else the mesh's): a brush dab (Terrain3D's `add_instances`).
    /// Returns how many were added. The same rules and seed give the same instances.
    pub fn add_at(&mut self, mesh: u32, area: Area, density: f32, rules: &ScatterRules) -> Result<usize, String> {
        let mut rules = rules.clone();
        rules.area = area;
        if density > 0.0 {
            rules.density = Some(density);
        }
        let placed = super::scatter::scatter_transforms(self, mesh, &rules)?;
        self.add_instances_colored(mesh, &placed)
    }

    /// Removes the instances in an area, of one mesh or (`None`) every mesh (Terrain3D's
    /// `remove_instances`, without the brush's randomness). Returns how many.
    pub fn remove_in(&mut self, area: Area, mesh: Option<u32>) -> usize {
        let mut removed = 0;
        for location in self.instance_regions(area) {
            let (size, spacing) = (self.region_size() as f32, self.vertex_spacing());
            let Some(region) = self.region_mut(location) else { continue };
            let n = region.instances.retain_mut(|m, i| {
                if mesh.is_some_and(|id| id != m) {
                    return true;
                }
                let world = Vec2::new((location.x as f32 * size + i.position.x) * spacing, (location.y as f32 * size + i.position.z) * spacing);
                !area.contains(world)
            });
            if n > 0 {
                region.modified = true;
            }
            removed += n;
        }
        removed
    }

    /// Removes every instance of a mesh (Terrain3D's `clear_by_mesh`). Returns how many.
    pub fn clear_instances(&mut self, mesh: u32) -> usize {
        let mut removed = 0;
        for location in self.region_locations().to_vec() {
            let Some(region) = self.region_mut(location) else { continue };
            let n = region.instances.clear_mesh(mesh);
            if n > 0 {
                region.modified = true;
            }
            removed += n;
        }
        removed
    }

    /// Puts the instances in an area back on the ground, after the heights there changed
    /// (Terrain3D's `update_transforms`): each keeps its mesh's height offset along its up
    /// axis, and those now over a hole or off the terrain are removed. Returns how many moved
    /// or went.
    pub fn update_transforms(&mut self, area: Area) -> usize {
        let offsets: Vec<f32> = self.settings.meshes.iter().map(|m| m.height_offset).collect();
        let mut touched = 0;
        for location in self.instance_regions(area) {
            // The new heights first (the region is borrowed while its instances change).
            let Some(region) = self.region(location) else { continue };
            let mut grounds: Vec<f32> = Vec::new();
            for (mesh, _, cell) in region.instances.cells() {
                for i in &cell.instances {
                    let up = i.rotation * Vec3::new(0.0, i.scale.y, 0.0) * offsets.get(mesh as usize).copied().unwrap_or(0.0);
                    let base = self.instance_to_world(location, i.position) - up;
                    grounds.push(if area.contains(Vec2::new(base.x, base.z)) { self.surface_height(base) } else { f32::INFINITY });
                }
            }
            let Some(region) = self.region_mut(location) else { continue };
            let mut next = grounds.into_iter();
            let n = region.instances.retain_mut(|mesh, i| {
                let ground = next.next().unwrap_or(f32::INFINITY);
                if ground == f32::INFINITY {
                    return true; // outside the area
                }
                if !ground.is_finite() {
                    return false; // over a hole now
                }
                let up = i.rotation * Vec3::new(0.0, i.scale.y, 0.0) * offsets.get(mesh as usize).copied().unwrap_or(0.0);
                i.position.y = ground + up.y;
                true
            });
            if n > 0 {
                region.modified = true;
            }
            touched += n;
        }
        touched
    }

    /// The instances in an area, of one mesh or every mesh: (mesh id, world transform, tint).
    pub fn instances_in(&self, area: Area, mesh: Option<u32>) -> Vec<(u32, Transform, [u8; 4])> {
        let mut found = Vec::new();
        for location in self.instance_regions(area) {
            let Some(region) = self.region(location) else { continue };
            for (m, _, cell) in region.instances.cells() {
                if mesh.is_some_and(|id| id != m) {
                    continue;
                }
                for i in &cell.instances {
                    let t = self.instance_transform(location, i);
                    if area.contains(Vec2::new(t.translation.x, t.translation.z)) {
                        found.push((m, t, i.color));
                    }
                }
            }
        }
        found
    }

    /// How many instances there are, of one mesh or every mesh.
    pub fn instance_count(&self, mesh: Option<u32>) -> usize {
        self.regions().map(|r| r.instances.count(mesh)).sum()
    }

    /// The regions an area touches, in a fixed order (by location), so results repeat.
    pub(crate) fn instance_regions(&self, area: Area) -> Vec<IVec2> {
        let mut locations: Vec<IVec2> = self.region_locations().to_vec();
        if let Some((min, max)) = area.bounds() {
            let lo = self.region_location(Vec3::new(min.x, 0.0, min.y));
            let hi = self.region_location(Vec3::new(max.x, 0.0, max.y));
            locations.retain(|l| l.x >= lo.x && l.y >= lo.y && l.x <= hi.x && l.y <= hi.y);
        }
        locations.sort_by_key(|l| (l.y, l.x));
        locations
    }
}

// ---- The instances file (FORMAT.md) ----

/// A region's instances file's name (`_00_00.instances.bin`).
pub fn instances_file(location: IVec2) -> String {
    format!("{}.instances.bin", super::format::location_to_string(location))
}

/// A region's instances as the file's bytes (`None` when there are none: no file).
pub fn encode_instances(instances: &Instances) -> Option<Vec<u8>> {
    if instances.is_empty() {
        return None;
    }
    let groups: Vec<(u32, UVec2, &Cell)> = instances.cells().collect();
    let total: usize = groups.iter().map(|(_, _, c)| c.instances.len()).sum();
    let mut out = Vec::with_capacity(12 + groups.len() * 12 + total * INSTANCE_BYTES);
    out.extend_from_slice(&INSTANCES_MAGIC);
    out.extend_from_slice(&INSTANCES_VERSION.to_le_bytes());
    out.extend_from_slice(&(groups.len() as u32).to_le_bytes());
    for (mesh, cell, c) in groups {
        out.extend_from_slice(&mesh.to_le_bytes());
        out.extend_from_slice(&(cell.x as u16).to_le_bytes());
        out.extend_from_slice(&(cell.y as u16).to_le_bytes());
        out.extend_from_slice(&(c.instances.len() as u32).to_le_bytes());
        for i in &c.instances {
            for v in i.position.to_array().into_iter().chain(i.rotation.to_array()).chain(i.scale.to_array()) {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&i.color);
        }
    }
    Some(out)
}

/// A region's instances from the file's bytes. Each instance goes in the cell its position
/// is in (the file's cell numbers are for readers that cull by cell).
pub fn decode_instances(bytes: &[u8], region_size: u32) -> Result<Instances, String> {
    let mut at = 0usize;
    let mut take = |n: usize| -> Result<&[u8], String> {
        let s = bytes.get(at..at + n).ok_or_else(|| format!("ends early, at byte {at} of {}", bytes.len()))?;
        at += n;
        Ok(s)
    };
    let u32_at = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    if take(4)? != INSTANCES_MAGIC {
        return Err("doesn't start with Z3DI".into());
    }
    let version = u32_at(take(4)?);
    if version > INSTANCES_VERSION {
        return Err(format!("version {version} is newer than this engine reads ({INSTANCES_VERSION})"));
    }
    let groups = u32_at(take(4)?);
    let mut instances = Instances::default();
    for _ in 0..groups {
        let mesh = u32_at(take(4)?);
        let _cell = take(4)?;
        let count = u32_at(take(4)?) as usize;
        let body = take(count.checked_mul(INSTANCE_BYTES).ok_or("an instance count too big")?)?;
        for chunk in body.as_chunks::<INSTANCE_BYTES>().0 {
            let f: Vec<f32> = chunk[..40].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            let instance = Instance {
                position: Vec3::new(f[0], f[1], f[2]),
                rotation: Quat::from_xyzw(f[3], f[4], f[5], f[6]),
                scale: Vec3::new(f[7], f[8], f[9]),
                color: [chunk[40], chunk[41], chunk[42], chunk[43]],
            };
            instances.push(mesh, region_size, instance);
        }
    }
    Ok(instances)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::instance_assets::MeshAssetSettings;
    use crate::terrain::settings::{TerrainSettings, WorldBackground};

    fn terrain() -> TerrainData {
        let mut s = TerrainSettings { region_size: 64, vertex_spacing: 1.0, ..Default::default() };
        s.material.world_background = WorldBackground::None;
        s.meshes = vec![MeshAssetSettings { name: "grass".into(), ..Default::default() }, MeshAssetSettings { name: "rock".into(), height_offset: 0.5, ..Default::default() }];
        let mut t = TerrainData::new(s);
        t.add_region_blank(IVec2::new(0, 0)).unwrap();
        t.add_region_blank(IVec2::new(-1, 0)).unwrap();
        t
    }

    #[test]
    fn cells_are_terrain3ds() {
        assert_eq!(cell_of(Vec3::new(0.0, 5.0, 0.0), 256), UVec2::new(0, 0));
        assert_eq!(cell_of(Vec3::new(31.9, 0.0, 32.0), 256), UVec2::new(0, 1));
        assert_eq!(cell_of(Vec3::new(255.99, 0.0, 100.0), 256), UVec2::new(7, 3));
        // Kept inside the region at its edges.
        assert_eq!(cell_of(Vec3::new(256.0, 0.0, -0.01), 256), UVec2::new(7, 0));
        assert_eq!(cell_of(Vec3::new(70.0, 0.0, 70.0), 64), UVec2::new(1, 1));

        // World positions go to the region and cell under them, in region-space pixels.
        let mut t = terrain();
        t.set_vertex_spacing(2.0);
        let n = t.add_instances(0, &[Transform::from_xyz(70.0, 1.0, 10.0), Transform::from_xyz(-3.0, 0.0, 66.0), Transform::from_xyz(500.0, 0.0, 0.0)]).unwrap();
        assert_eq!(n, 2, "the one off the terrain is dropped");
        let r0 = t.region(IVec2::new(0, 0)).unwrap();
        let (mesh, cell, c) = r0.instances.cells().next().unwrap();
        assert_eq!((mesh, cell), (0, UVec2::new(1, 0)));
        assert_eq!(c.instances[0].position, Vec3::new(35.0, 1.0, 5.0));
        assert!(r0.modified);
        let r1 = t.region(IVec2::new(-1, 0)).unwrap();
        assert_eq!(r1.instances.cells().next().unwrap().1, UVec2::new(1, 1));
        // Back to the world where they were put.
        let found = t.instances_in(Area::Everywhere, Some(0));
        assert!(found.iter().any(|(_, tr, _)| tr.translation.distance(Vec3::new(-3.0, 0.0, 66.0)) < 1e-4));
        // An unknown mesh is refused.
        assert!(t.add_instances(7, &[Transform::IDENTITY]).unwrap_err().contains("0 to 1"));
    }

    #[test]
    fn file_round_trip() {
        let mut t = terrain();
        let rot = Quat::from_rotation_y(0.7) * Quat::from_rotation_x(0.1);
        t.add_instances_colored(0, &[(Transform::from_xyz(3.25, 1.5, 40.0).with_rotation(rot).with_scale(Vec3::splat(1.3)), [10, 20, 30, 255])]).unwrap();
        t.add_instances(1, &[Transform::from_xyz(50.0, 0.0, 2.0), Transform::from_xyz(51.0, 0.0, 2.0)]).unwrap();
        let region = t.region(IVec2::ZERO).unwrap();
        let bytes = encode_instances(&region.instances).unwrap();
        assert_eq!(&bytes[..4], b"Z3DI");
        // Header, two groups of 12 bytes and three instances.
        assert_eq!(bytes.len(), 12 + 2 * 12 + 3 * INSTANCE_BYTES);
        // The first group: mesh 0, cell (0, 1), one instance, x = 3.25.
        assert_eq!(&bytes[12..24], &[0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0]);
        assert_eq!(f32::from_le_bytes(bytes[24..28].try_into().unwrap()), 3.25);
        let back = decode_instances(&bytes, 64).unwrap();
        assert_eq!(back, region.instances);
        assert!(encode_instances(&Instances::default()).is_none());
        assert!(decode_instances(&bytes[..30], 64).unwrap_err().contains("ends early"));
        assert!(decode_instances(b"NOPE", 64).is_err());
    }

    #[test]
    fn saved_and_loaded_with_the_terrain() {
        let mut t = terrain();
        t.settings.meshes[1].scene = "models/RockA.glb".into();
        t.settings.meshes[1].lod_ranges = vec![40.0, 90.0];
        t.add_instances(0, &[Transform::from_xyz(5.0, 0.0, 5.0), Transform::from_xyz(-5.0, 0.0, 5.0)]).unwrap();
        t.add_instances(1, &[Transform::from_xyz(6.0, 0.0, 6.0)]).unwrap();
        let dir = std::env::temp_dir().join(format!("z3d-instances-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::terrain::format::save(&mut t, &dir, false).unwrap();
        assert!(dir.join("_00_00.instances.bin").is_file() && dir.join("-01_00.instances.bin").is_file());
        let text = std::fs::read_to_string(dir.join("terrain.toml")).unwrap();
        assert!(text.contains("[[meshes]]") && text.contains("models/RockA.glb"), "{text}");
        let back = crate::terrain::format::load_dir(&dir).unwrap();
        assert_eq!(back.settings.meshes, t.settings.meshes);
        for (a, b) in back.regions().zip(t.regions()) {
            assert_eq!(a.instances, b.instances);
        }
        // A region left without instances loses its file on the next save.
        let mut edited = back;
        edited.remove_in(Area::rect(Vec2::new(-64.0, 0.0), Vec2::new(0.0, 64.0)), None);
        crate::terrain::format::save(&mut edited, &dir, true).unwrap();
        assert!(!dir.join("-01_00.instances.bin").exists());
        assert_eq!(crate::terrain::format::load_dir(&dir).unwrap().instance_count(None), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_transforms_keeps_instances_on_the_ground() {
        let mut t = terrain();
        let n = t.add_instances(1, &[Transform::from_xyz(10.0, 0.0, 10.0), Transform::from_xyz(20.0, 0.0, 20.0), Transform::from_xyz(40.0, 0.0, 40.0)]).unwrap();
        assert_eq!(n, 3);
        // Raise the ground under the first two by 5 m; the third is outside the updated area.
        for z in 0..32 {
            for x in 0..32 {
                t.set_height(Vec3::new(x as f32, 0.0, z as f32), 5.0);
            }
        }
        let moved = t.update_transforms(Area::rect(Vec2::ZERO, Vec2::splat(30.0)));
        assert_eq!(moved, 2);
        let ys: Vec<f32> = t.instances_in(Area::Everywhere, Some(1)).iter().map(|(_, tr, _)| tr.translation.y).collect();
        // On the ground plus the rock's 0.5 m height offset; the third untouched.
        assert!(ys.contains(&5.5) && ys.iter().filter(|y| **y == 5.5).count() == 2, "{ys:?}");
        assert!(ys.contains(&0.5));
        // A hole under one removes it.
        t.set_hole(Vec3::new(10.0, 0.0, 10.0), true);
        assert_eq!(t.update_transforms(Area::circle(Vec2::new(10.0, 10.0), 2.0)), 1);
        assert_eq!(t.instance_count(Some(1)), 2);
    }

    #[test]
    fn remove_and_clear() {
        let mut t = terrain();
        t.add_instances(0, &[Transform::from_xyz(5.0, 0.0, 5.0), Transform::from_xyz(30.0, 0.0, 30.0)]).unwrap();
        t.add_instances(1, &[Transform::from_xyz(5.5, 0.0, 5.5)]).unwrap();
        assert_eq!(t.remove_in(Area::circle(Vec2::new(5.0, 5.0), 3.0), Some(0)), 1);
        assert_eq!(t.instance_count(None), 2);
        assert_eq!(t.remove_in(Area::circle(Vec2::new(5.0, 5.0), 3.0), None), 1);
        assert_eq!(t.clear_instances(0), 1);
        assert_eq!(t.instance_count(None), 0);
        assert!(t.region(IVec2::ZERO).unwrap().instances.is_empty());
    }
}
