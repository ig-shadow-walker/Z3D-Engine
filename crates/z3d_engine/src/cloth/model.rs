//! A cloth's model, worked out once from its mesh and its file: the particles (the mesh's
//! vertices, welded where several share a place), the triangles between them, each particle's
//! mass, the joints that move it, and which are held.
//!
//! Positions here are in the mesh's own space at rest, scaled to the size the mesh has in the
//! world ("rest space"), so lengths are real metres whatever scale the model was made at.
//! Nothing here touches the physics engine: every solver starts from this model.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use bevy::prelude::*;

use super::def::ClothDef;

/// Vertices closer than this (in metres) are one particle.
const WELD: f32 = 1.0e-4;

/// One mesh of the cloth (a glTF mesh has one for each of its materials).
#[derive(Debug, Clone, Default)]
pub struct PartInput {
    /// In the mesh's own space.
    pub positions: Vec<Vec3>,
    pub normals: Option<Vec<Vec3>>,
    pub colors: Option<Vec<[f32; 4]>>,
    /// Each vertex's joints (as the mesh numbers them) and weights.
    pub skin: Option<(Vec<[u16; 4]>, Vec<[f32; 4]>)>,
    /// The cloth's joint for each of the mesh's.
    pub joint_map: Vec<u32>,
    pub indices: Vec<u32>,
}

/// How one mesh's vertices map onto the cloth.
#[derive(Debug, Clone, Default)]
pub struct PartMap {
    /// Each vertex's particle (`u32::MAX` for a vertex no triangle uses).
    pub particle: Vec<u32>,
    /// Each vertex's normal slot: vertices of one particle that faced the same way at rest
    /// share one, so seams shade smoothly and the two faces of a doubled sheet stay apart.
    pub slot: Vec<u32>,
    pub triangles: Vec<[u32; 3]>,
}

#[derive(Debug, Clone, Default)]
pub struct ClothModel {
    /// What takes the mesh's space to rest space.
    pub scale: Vec3,
    pub rest: Vec<Vec3>,
    /// 1 / mass; 0 for held particles.
    pub inv_mass: Vec<f32>,
    pub faces: Vec<[u32; 3]>,
    pub skin_joints: Vec<[u32; 4]>,
    pub skin_weights: Vec<[f32; 4]>,
    /// How far each may go from where its joints put it: 0 held, negative anywhere.
    pub max_distance: Vec<f32>,
    /// How far behind its skinned place each may go (negative: anywhere); empty for no backstop.
    pub back_stop: Vec<f32>,
    /// How fast each is drawn back to its skinned place, per second (0: not at all).
    pub drive: Vec<f32>,
    /// Pieces of the mesh that nothing held, held whole (`[pin] loose`).
    pub loose: usize,
    /// Metres each may be inside its collision shapes: as deep as it was when the cloth
    /// started (a garment modelled tight to the body sits inside shapes that only roughly
    /// follow it, and isn't pushed out through what is worn over it). Empty: none.
    pub slack: Vec<f32>,
    /// 0 at held particles, rising to 1 a little way into the free cloth: how much of the
    /// simulation (against the animation) shows there.
    pub free: Vec<f32>,
    pub pinned: usize,
    /// Each pair of particles a triangle joins, once, with its length at rest.
    pub edges: Vec<[u32; 2]>,
    pub edge_rest: Vec<f32>,
    pub parts: Vec<PartMap>,
    pub slots: usize,
    /// Square metres.
    pub area: f32,
    /// Kilograms.
    pub mass: f32,
    pub mean_edge: f32,
    /// The box around the particles at rest.
    pub min: Vec3,
    pub max: Vec3,
}

impl ClothModel {
    /// Builds the model. `joint_names` are the cloth's joints' names (for `[pin] bones`).
    pub fn build(parts: &[PartInput], scale: Vec3, def: &ClothDef, joint_names: &[String]) -> Result<ClothModel, String> {
        let mut model = ClothModel { scale, ..default() };
        let skinned = parts.iter().any(|p| p.skin.is_some());

        // Particles: vertices that triangles use, welded by place.
        let mut by_place: HashMap<[i64; 3], u32> = HashMap::new();
        let mut colors: Vec<Option<[f32; 4]>> = Vec::new();
        let mut first_normal: Vec<Vec<(Vec3, u32)>> = Vec::new();
        let mut face_set: HashSet<[u32; 3]> = HashSet::new();
        for part in parts {
            if part.indices.len() % 3 != 0 {
                return Err("its mesh isn't a list of triangles".into());
            }
            if let Some(bad) = part.indices.iter().find(|&&i| i as usize >= part.positions.len()) {
                return Err(format!("its mesh's index {bad} is past its {} vertices", part.positions.len()));
            }
            let mut map = PartMap { particle: vec![u32::MAX; part.positions.len()], slot: vec![u32::MAX; part.positions.len()], triangles: Vec::new() };
            // Particles are numbered in the order of the mesh's vertices (every solver, on
            // every engine, then numbers them the same way).
            let mut used = vec![false; part.positions.len()];
            for &index in &part.indices {
                used[index as usize] = true;
            }
            for v in 0..part.positions.len() {
                if !used[v] {
                    continue;
                }
                let place = part.positions[v] * scale;
                let key = [(place.x / WELD).round() as i64, (place.y / WELD).round() as i64, (place.z / WELD).round() as i64];
                let particle = *by_place.entry(key).or_insert_with(|| {
                    model.rest.push(place);
                    let (joints, weights) = match &part.skin {
                        Some((joints, weights)) => skin_of(joints[v], weights[v], &part.joint_map),
                        None => ([0; 4], [1.0, 0.0, 0.0, 0.0]),
                    };
                    model.skin_joints.push(joints);
                    model.skin_weights.push(weights);
                    colors.push(part.colors.as_ref().map(|c| c[v]));
                    first_normal.push(Vec::new());
                    (model.rest.len() - 1) as u32
                });
                map.particle[v] = particle;
                // Its normal slot: one that faced much the same way at rest, or a new one.
                let normal = part.normals.as_ref().map_or(Vec3::ZERO, |n| n[v].normalize_or_zero());
                let groups = &mut first_normal[particle as usize];
                let slot = match groups.iter().find(|(n, _)| normal == Vec3::ZERO || n.dot(normal) > 0.5) {
                    Some((_, slot)) => *slot,
                    None => {
                        groups.push((normal, model.slots as u32));
                        model.slots += 1;
                        (model.slots - 1) as u32
                    }
                };
                map.slot[v] = slot;
            }
            for triangle in part.indices.as_chunks::<3>().0 {
                map.triangles.push(*triangle);
                let face = [map.particle[triangle[0] as usize], map.particle[triangle[1] as usize], map.particle[triangle[2] as usize]];
                if face[0] == face[1] || face[1] == face[2] || face[0] == face[2] {
                    continue;
                }
                // The same triangle twice (the back face of a doubled sheet) is one face.
                let mut sorted = face;
                sorted.sort_unstable();
                if face_set.insert(sorted) {
                    model.faces.push(face);
                }
            }
            model.parts.push(map);
        }
        let count = model.rest.len();
        if model.faces.is_empty() {
            return Err("its mesh has no triangles".into());
        }
        if count > 65_000 {
            return Err(format!("its mesh has {count} vertices to simulate: cloth takes up to 65,000 (a few thousand is plenty for a cape)"));
        }

        // Mass: each triangle's weight, a third to each corner.
        let mut area = vec![0.0f32; count];
        let mut edge_set: HashSet<[u32; 2]> = HashSet::new();
        for face in &model.faces {
            let [a, b, c] = face.map(|i| model.rest[i as usize]);
            let face_area = (b - a).cross(c - a).length() * 0.5;
            model.area += face_area;
            for &i in face {
                area[i as usize] += face_area / 3.0;
            }
            for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                let edge = if face[i] < face[j] { [face[i], face[j]] } else { [face[j], face[i]] };
                if edge_set.insert(edge) {
                    model.edges.push(edge);
                    model.edge_rest.push(model.rest[edge[0] as usize].distance(model.rest[edge[1] as usize]));
                }
            }
        }
        if model.area <= 1.0e-8 {
            return Err("its mesh has no area (every triangle is flat to a line)".into());
        }
        model.mass = model.area * def.weight;
        model.mean_edge = model.edge_rest.iter().sum::<f32>() / model.edge_rest.len() as f32;
        model.min = model.rest.iter().copied().fold(Vec3::splat(f32::MAX), Vec3::min);
        model.max = model.rest.iter().copied().fold(Vec3::splat(f32::MIN), Vec3::max);

        // Held particles.
        let mut held = vec![false; count];
        let pin = &def.pin;
        if !pin.bones.is_empty() {
            if !skinned {
                return Err("[pin] bones: its mesh has no skeleton; hold it by an `edge` or a `color`".into());
            }
            let mut pin_joints = vec![false; joint_names.len()];
            for bone in &pin.bones {
                let found = joint_names.iter().position(|n| n == bone).or_else(|| joint_names.iter().position(|n| n.eq_ignore_ascii_case(bone)));
                match found {
                    Some(joint) => pin_joints[joint] = true,
                    None => {
                        let mut names: Vec<&str> = joint_names.iter().map(String::as_str).collect();
                        names.sort_unstable();
                        return Err(format!("[pin] bones: its mesh isn't moved by a bone named {bone:?}. The bones that move it: {}", names.join(", ")));
                    }
                }
            }
            for i in 0..count {
                let share: f32 = (0..4).filter(|&k| pin_joints.get(model.skin_joints[i][k] as usize).copied().unwrap_or(false)).map(|k| model.skin_weights[i][k]).sum();
                held[i] |= share >= pin.bone_weight;
            }
        }
        if let Some(edge) = pin.edge {
            let (axis, high) = edge.axis();
            let (low_end, high_end) = (model.min[axis], model.max[axis]);
            let size = high_end - low_end;
            if size <= WELD {
                return Err(format!("[pin] edge: its mesh is flat along that side's axis ({})", ["X", "Y", "Z"][axis]));
            }
            // At least the outermost row is held, however small the amount.
            let band = (size * pin.amount).max(WELD * 2.0);
            for i in 0..count {
                let at = model.rest[i][axis];
                held[i] |= if high { at >= high_end - band } else { at <= low_end + band };
            }
        }
        if let Some(channel) = pin.color {
            if colors.iter().all(Option::is_none) {
                return Err("[pin] color: its mesh has no vertex colours".into());
            }
            for i in 0..count {
                held[i] |= colors[i].is_some_and(|c| c[channel.index()] < 0.02);
            }
        }
        // A piece of the mesh (a pouch, a buckle) that nothing holds would fall off the body:
        // it goes with the body whole, as it is modelled.
        if pin.loose && held.iter().any(|h| *h) {
            let mut root: Vec<u32> = (0..count as u32).collect();
            fn find(root: &mut [u32], mut i: u32) -> u32 {
                while root[i as usize] != i {
                    root[i as usize] = root[root[i as usize] as usize];
                    i = root[i as usize];
                }
                i
            }
            for [a, b] in &model.edges {
                let (ra, rb) = (find(&mut root, *a), find(&mut root, *b));
                if ra != rb {
                    root[ra as usize] = rb;
                }
            }
            let piece: Vec<u32> = (0..count as u32).map(|i| find(&mut root, i)).collect();
            let mut piece_held = vec![false; count];
            for i in 0..count {
                piece_held[piece[i] as usize] |= held[i];
            }
            let mut loose = std::collections::HashSet::new();
            for i in 0..count {
                if !piece_held[piece[i] as usize] {
                    held[i] = true;
                    loose.insert(piece[i]);
                }
            }
            model.loose = loose.len();
        }
        model.pinned = held.iter().filter(|h| **h).count();
        if model.pinned == count {
            return Err("[pin] holds every vertex of its mesh, so nothing would move: hold fewer bones, or a smaller `amount`".into());
        }

        // How far along the cloth each particle is from a held one.
        let from_held = distance_along(&model.edges, &model.edge_rest, &held);
        let blend = pin.falloff.max(model.mean_edge * 3.0);
        model.free = from_held.iter().map(|d| smooth((d / blend).min(1.0))).collect();
        model.inv_mass = (0..count).map(|i| if held[i] { 0.0 } else { 1.0 / (area[i] * def.weight).max(1.0e-6) }).collect();
        model.max_distance = (0..count)
            .map(|i| {
                if held[i] {
                    return 0.0;
                }
                if pin.reach <= 0.0 {
                    return -1.0;
                }
                let along = if pin.falloff > 0.0 { (from_held[i] / pin.falloff).min(1.0) } else { 1.0 };
                let painted = match pin.color {
                    Some(channel) => colors[i].map_or(1.0, |c| c[channel.index()].clamp(0.0, 1.0)),
                    None => 1.0,
                };
                (pin.reach * along * painted).max(1.0e-3)
            })
            .collect();
        // Painted cloth is drawn back to the body the less free it was painted: not at all at
        // 1, firmly near 0 (as Zetta 3D's cloth and Unreal's animation drive do).
        if pin.drive > 0.0
            && let Some(channel) = pin.color
        {
            model.drive = (0..count)
                .map(|i| {
                    let freedom = colors[i].map_or(1.0, |c| c[channel.index()]);
                    if held[i] || freedom >= 1.0 { 0.0 } else { pin.drive * (1.0 - freedom) / freedom.max(0.02) }
                })
                .collect();
        }
        if def.collide.backstop > 0.0 {
            model.back_stop = held.iter().map(|h| if *h { -1.0 } else { def.collide.backstop }).collect();
        }
        Ok(model)
    }

    /// How much longer than at rest the cloth's edges are now: the most stretched edge and
    /// the average, as shares (0.05 = 5% longer).
    pub fn stretch(&self, positions: &[Vec3]) -> (f32, f32) {
        let mut most = 0.0f32;
        let mut sum = 0.0f32;
        for (edge, rest) in self.edges.iter().zip(&self.edge_rest) {
            let now = positions[edge[0] as usize].distance(positions[edge[1] as usize]);
            let share = if *rest > 0.0 { now / rest - 1.0 } else { 0.0 };
            most = most.max(share);
            sum += share.max(0.0);
        }
        (most, sum / self.edges.len().max(1) as f32)
    }
}

/// A vertex's joints and weights as the cloth numbers them: no empty entries first, weights
/// adding up to 1.
fn skin_of(joints: [u16; 4], weights: [f32; 4], joint_map: &[u32]) -> ([u32; 4], [f32; 4]) {
    let mut pairs: Vec<(u32, f32)> = (0..4)
        .filter(|&k| weights[k] > 0.0)
        .filter_map(|k| joint_map.get(joints[k] as usize).map(|joint| (*joint, weights[k])))
        .collect();
    pairs.sort_by(|a, b| b.1.total_cmp(&a.1));
    let total: f32 = pairs.iter().map(|p| p.1).sum();
    if total <= 0.0 {
        return ([0; 4], [1.0, 0.0, 0.0, 0.0]);
    }
    let mut out = ([0u32; 4], [0.0f32; 4]);
    for (k, (joint, weight)) in pairs.into_iter().enumerate() {
        out.0[k] = joint;
        out.1[k] = weight / total;
    }
    out
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

#[derive(PartialEq)]
struct Reached(f32, u32);

impl Eq for Reached {}

impl Ord for Reached {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}

impl PartialOrd for Reached {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Each particle's distance along the cloth's edges from the nearest `held` one (infinite
/// where no path leads to one).
fn distance_along(edges: &[[u32; 2]], lengths: &[f32], held: &[bool]) -> Vec<f32> {
    let count = held.len();
    let mut next: Vec<Vec<(u32, f32)>> = vec![Vec::new(); count];
    for (edge, length) in edges.iter().zip(lengths) {
        next[edge[0] as usize].push((edge[1], *length));
        next[edge[1] as usize].push((edge[0], *length));
    }
    let mut distance = vec![f32::INFINITY; count];
    let mut heap = BinaryHeap::new();
    for (i, _) in held.iter().enumerate().filter(|(_, h)| **h) {
        distance[i] = 0.0;
        heap.push(Reached(0.0, i as u32));
    }
    while let Some(Reached(d, i)) = heap.pop() {
        if d > distance[i as usize] {
            continue;
        }
        for &(j, length) in &next[i as usize] {
            let through = d + length;
            if through < distance[j as usize] {
                distance[j as usize] = through;
                heap.push(Reached(through, j));
            }
        }
    }
    distance
}

/// A flat sheet in the XY plane, `columns` by `rows` squares of `spacing` metres, its top
/// edge along +Y (for tests and `z3d cloth`'s starter meshes).
pub fn sheet(columns: u32, rows: u32, spacing: f32) -> PartInput {
    let mut part = PartInput::default();
    let mut normals = Vec::new();
    for row in 0..=rows {
        for column in 0..=columns {
            part.positions.push(Vec3::new((column as f32 - columns as f32 / 2.0) * spacing, -(row as f32) * spacing, 0.0));
            normals.push(Vec3::Z);
        }
    }
    part.normals = Some(normals);
    let at = |column: u32, row: u32| row * (columns + 1) + column;
    for row in 0..rows {
        for column in 0..columns {
            part.indices.extend([at(column, row), at(column, row + 1), at(column + 1, row), at(column + 1, row), at(column, row + 1), at(column + 1, row + 1)]);
        }
    }
    part
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloth::def::ClothDef;

    fn def(text: &str) -> ClothDef {
        ClothDef::parse(text).unwrap()
    }

    #[test]
    fn a_sheet_held_by_its_top() {
        let model = ClothModel::build(&[sheet(4, 6, 0.25)], Vec3::ONE, &def("weight = 2.0\n[pin]\nedge = \"top\""), &[]).unwrap();
        assert_eq!(model.rest.len(), 5 * 7);
        assert_eq!(model.faces.len(), 4 * 6 * 2);
        assert_eq!(model.pinned, 5);
        assert!((model.area - 1.5).abs() < 1e-4);
        assert!((model.mass - 3.0).abs() < 1e-3);
        // The top row is held, the rest free, and masses add up to the free cloth's.
        assert!(model.inv_mass[..5].iter().all(|w| *w == 0.0));
        assert!(model.inv_mass[5..].iter().all(|w| *w > 0.0));
        assert!(model.max_distance[..5].iter().all(|d| *d == 0.0));
        assert!(model.max_distance[5..].iter().all(|d| *d < 0.0));
        assert_eq!(model.free[0], 0.0);
        assert_eq!(*model.free.last().unwrap(), 1.0);
        assert!(model.free[5] > 0.0 && model.free[5] < 1.0);
        let (most, mean) = model.stretch(&model.rest);
        assert!(most.abs() < 1e-5 && mean.abs() < 1e-5);
    }

    #[test]
    fn reach_grows_from_the_held_edge() {
        let model = ClothModel::build(&[sheet(2, 8, 0.1)], Vec3::ONE, &def("[pin]\nedge = \"top\"\nreach = 0.4\nfalloff = 0.4\n[collide]\nbackstop = 0.05"), &[]).unwrap();
        let row = |r: usize| model.max_distance[r * 3];
        assert_eq!(row(0), 0.0);
        assert!((row(2) - 0.2).abs() < 1e-4, "{}", row(2));
        assert!((row(4) - 0.4).abs() < 1e-4);
        assert!((row(8) - 0.4).abs() < 1e-4);
        assert_eq!(model.back_stop[0], -1.0);
        assert_eq!(model.back_stop[3], 0.05);
    }

    #[test]
    fn a_piece_nothing_holds_goes_with_the_body() {
        // A sheet held at its top, and a small one beside it (a pouch) that nothing holds.
        let mut part = sheet(2, 2, 0.1);
        let n = part.positions.len() as u32;
        let pouch = sheet(1, 1, 0.1);
        part.positions.extend(pouch.positions.iter().map(|p| *p + Vec3::new(1.0, -0.1, 0.0)));
        part.normals.as_mut().unwrap().extend(pouch.normals.unwrap());
        part.indices.extend(pouch.indices.iter().map(|i| i + n));
        let held = ClothModel::build(&[part.clone()], Vec3::ONE, &def("[pin]\nedge = \"top\"\namount = 0.01"), &[]).unwrap();
        assert_eq!(held.loose, 1);
        assert!(held.inv_mass[n as usize..].iter().all(|m| *m == 0.0));
        let free = ClothModel::build(&[part], Vec3::ONE, &def("[pin]\nedge = \"top\"\namount = 0.01\nloose = false"), &[]).unwrap();
        assert_eq!(free.loose, 0);
        assert!(free.inv_mass[n as usize..].iter().all(|m| *m > 0.0));
    }

    #[test]
    fn painted_cloth_is_driven_back_the_less_free_it_is() {
        let mut part = sheet(1, 1, 0.5);
        part.colors = Some(vec![[0.0, 1.0, 1.0, 1.0], [0.0, 1.0, 1.0, 1.0], [0.5, 1.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0]]);
        let model = ClothModel::build(&[part.clone()], Vec3::ONE, &def("[pin]\ncolor = \"red\"\ndrive = 6.0"), &[]).unwrap();
        // Held: none; half free: 6 × 0.5 / 0.5; free: none.
        assert_eq!(model.drive, vec![0.0, 0.0, 6.0, 0.0]);
        let undriven = ClothModel::build(&[part], Vec3::ONE, &def("[pin]\ncolor = \"red\""), &[]).unwrap();
        assert!(undriven.drive.is_empty());
    }

    #[test]
    fn seams_weld_and_doubled_faces_count_once() {
        // Two copies of a sheet in one mesh: the second faces the other way.
        let mut part = sheet(2, 2, 0.5);
        let n = part.positions.len() as u32;
        let copy = part.clone();
        part.positions.extend(copy.positions.iter());
        part.normals.as_mut().unwrap().extend(copy.normals.unwrap().iter().map(|n| -*n));
        part.indices.extend(copy.indices.as_chunks::<3>().0.iter().flat_map(|t| [t[0] + n, t[2] + n, t[1] + n]));
        let model = ClothModel::build(&[part], Vec3::ONE, &def("[pin]\nedge = \"top\""), &[]).unwrap();
        assert_eq!(model.rest.len(), 9);
        assert_eq!(model.faces.len(), 8);
        // Front and back shade apart.
        assert_eq!(model.slots, 18);
        assert_eq!(model.parts[0].triangles.len(), 16);
    }

    #[test]
    fn scale_makes_real_lengths() {
        let model = ClothModel::build(&[sheet(1, 1, 100.0)], Vec3::splat(0.01), &def(""), &[]).unwrap();
        assert!((model.area - 1.0).abs() < 1e-4);
        assert!((model.edge_rest[0] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn bones_hold_what_they_move() {
        let mut part = sheet(1, 2, 0.5);
        // The top row follows joint 1 (mesh numbering), the rest joint 0.
        let joints = vec![[1, 0, 0, 0], [1, 0, 0, 0], [0, 1, 0, 0], [0, 1, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]];
        let weights = vec![[1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.7, 0.3, 0.0, 0.0], [0.7, 0.3, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]];
        part.skin = Some((joints, weights));
        part.joint_map = vec![0, 1];
        let names = ["Cape".to_string(), "Spine".to_string()];
        let model = ClothModel::build(&[part.clone()], Vec3::ONE, &def("[pin]\nbones = [\"spine\"]"), &names).unwrap();
        assert_eq!(model.pinned, 2);
        assert_eq!(model.skin_joints[2][0], 0);
        assert!((model.skin_weights[2][1] - 0.3).abs() < 1e-6);
        let error = ClothModel::build(&[part.clone()], Vec3::ONE, &def("[pin]\nbones = [\"Neck\"]"), &names).unwrap_err();
        assert!(error.contains("Neck") && error.contains("Cape, Spine"), "{error}");
        let error = ClothModel::build(&[part], Vec3::ONE, &def("[pin]\nbones = [\"Spine\", \"Cape\"]"), &names).unwrap_err();
        assert!(error.contains("every vertex"), "{error}");
    }

    #[test]
    fn colours_hold_where_they_are_dark() {
        let mut part = sheet(1, 1, 1.0);
        part.colors = Some(vec![[0.0, 1.0, 1.0, 1.0], [0.0, 1.0, 1.0, 1.0], [0.5, 1.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0]]);
        let model = ClothModel::build(&[part], Vec3::ONE, &def("[pin]\ncolor = \"red\"\nreach = 1.0\nfalloff = 0"), &[]).unwrap();
        assert_eq!(model.pinned, 2);
        assert_eq!(model.max_distance, vec![0.0, 0.0, 0.5, 1.0]);
        assert!(ClothModel::build(&[sheet(1, 1, 1.0)], Vec3::ONE, &def("[pin]\ncolor = \"red\""), &[]).unwrap_err().contains("vertex colours"));
    }
}
