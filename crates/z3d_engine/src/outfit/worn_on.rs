//! WHAT A GARMENT IS WORN ON, AND WHAT IS WORN ON IT: a port of the platform's `cloth-worn-on.ts`
//! (2026-12-27). The body in the loaded model as two surfaces for the cloth (`skin.rs`): what of it lies
//! under the garment (skin, a shirt, boots), and what lies over it (belts, pouches, a cape:
//! `layers.rs`). Read off the model as it was bound, whatever pose it's in.

use bevy::math::{DMat3, DMat4, DVec3};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;

use super::cells::{corner, corners};
use super::layers::{LayerMesh, lying_over};
use super::skin::{ClothSkin, SkinSource};

/// How far apart the surface's points are (metres).
const SPACING: f64 = 0.015;
/// Skin further than this from the garment as it was made (metres) is left out: a skirt's hem swings, and
/// a leg swings to meet it.
const REACH: f64 = 0.3;
/// What lies over a garment lies within this of it (metres).
const OVER_REACH: f64 = 0.12;

/// A skinned mesh as it was bound: its points (its own space), the four bones that carry each and each
/// one's share, its normals and its triangles.
pub struct Bound {
    pub points: Vec<f32>,
    pub bones: Vec<u16>,
    pub shares: Vec<f32>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub index: Option<Vec<u32>>,
}

impl Bound {
    /// `None` for a mesh with no skin, or none that can be read.
    pub fn read(mesh: &Mesh) -> Option<Bound> {
        let (Some(VertexAttributeValues::Float32x3(positions)), Some(joints), Some(weights)) = (mesh.attribute(Mesh::ATTRIBUTE_POSITION), mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX), mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT)) else { return None };
        if positions.len() < 3 {
            return None;
        }
        let joints: Vec<[u16; 4]> = match joints {
            VertexAttributeValues::Uint16x4(v) => v.clone(),
            VertexAttributeValues::Uint8x4(v) => v.iter().map(|c| c.map(u16::from)).collect(),
            _ => return None,
        };
        let weights: Vec<[f32; 4]> = match weights {
            VertexAttributeValues::Float32x4(v) => v.clone(),
            VertexAttributeValues::Unorm8x4(v) => v.iter().map(|c| c.map(|x| f32::from(x) / 255.0)).collect(),
            VertexAttributeValues::Unorm16x4(v) => v.iter().map(|c| c.map(|x| f32::from(x) / 65535.0)).collect(),
            _ => return None,
        };
        let total = positions.len();
        let mut bones = vec![0u16; total * 4];
        let mut shares = vec![0f32; total * 4];
        for i in 0..total {
            let mut sum = 0f32;
            for k in 0..4 {
                let share = weights[i][k].max(0.0);
                bones[i * 4 + k] = if share > 0.0 { joints[i][k] } else { 0 };
                shares[i * 4 + k] = share;
                sum += share;
            }
            if sum > 0.0 {
                for k in 0..4 {
                    shares[i * 4 + k] /= sum;
                }
            } else {
                shares[i * 4] = 1.0;
            }
        }
        Some(Bound {
            points: positions.iter().flatten().copied().collect(),
            bones,
            shares,
            normals: match mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
                Some(VertexAttributeValues::Float32x3(v)) => Some(v.iter().map(|n| Vec3::from_array(*n).normalize_or(Vec3::Y).to_array()).collect()),
                _ => None,
            },
            index: mesh.indices().map(|index| index.iter().map(|i| i as u32).collect()),
        })
    }

    /// Of point `i`'s four bones, the one that carries most of it.
    pub fn lead(&self, i: usize) -> usize {
        let mut lead = i * 4;
        for k in i * 4 + 1..i * 4 + 4 {
            if self.shares[k] > self.shares[lead] {
                lead = k;
            }
        }
        self.bones[lead] as usize
    }
}

/// A mesh's normals worked out from its triangles, for one that has none.
fn normals_from(points: &[f32], index: Option<&[u32]>) -> Vec<f32> {
    let mut out = vec![0f32; points.len()];
    let point = |i: usize| DVec3::new(points[i * 3] as f64, points[i * 3 + 1] as f64, points[i * 3 + 2] as f64);
    let mut f = 0;
    while f + 2 < corners(index, points.len() / 3) {
        let of = [corner(index, f), corner(index, f + 1), corner(index, f + 2)];
        let a = point(of[0]);
        let n = (point(of[1]) - a).cross(point(of[2]) - a).to_array();
        for i in of {
            for k in 0..3 {
                out[i * 3 + k] = (out[i * 3 + k] as f64 + n[k]) as f32;
            }
        }
        f += 3;
    }
    out
}

/// A mesh the garment meets.
pub struct Met<'a> {
    pub mesh: &'a Bound,
    /// Its bones, as the garment's skeleton numbers them.
    pub remap: Vec<usize>,
    /// The way from the space it was bound in to the garment's; `None`: they're one.
    pub into: Option<DMat4>,
    /// It's cloth itself, and is met where it was last drawn.
    pub drawn: bool,
}

/// The garment's skeleton, as far as it matters here.
pub struct Skeleton<'a> {
    /// Where each bone's joint was as the garment was bound.
    pub places: Vec<DVec3>,
    /// The bones hung from each.
    pub next: Vec<Vec<usize>>,
    /// The limb each is part of (0 for the trunk), and which limbs are arms.
    pub limb: &'a [u16],
    pub is_arm: &'a dyn Fn(u16) -> bool,
}

pub struct WornOn {
    /// Made of every mesh met: `body`'s, then `unders`'.
    pub under: ClothSkin,
    /// With which of `body` it's made of, in order.
    pub over: Option<(ClothSkin, Vec<usize>)>,
}

/// Each bone's line as it was bound: from its joint to the next one's, or to the middle of what it
/// carries where it has no one next.
fn bone_lines(skeleton: &Skeleton, meshes: &[LayerMesh]) -> Vec<f32> {
    let mut middle = vec![(DVec3::ZERO, 0.0); skeleton.places.len()];
    for mesh in meshes {
        for (p, bone) in mesh.points.chunks_exact(3).zip(&mesh.bone) {
            let middle = &mut middle[*bone as usize];
            middle.0 += DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64);
            middle.1 += 1.0;
        }
    }
    let mut lines = Vec::with_capacity(skeleton.places.len() * 6);
    for (b, at) in skeleton.places.iter().enumerate() {
        let to = match skeleton.next[b][..] {
            [next] => skeleton.places[next],
            _ if middle[b].1 > 0.0 => middle[b].0 / middle[b].1,
            _ => *at,
        };
        lines.extend(at.to_array().into_iter().chain(to.to_array()).map(|v| v as f32));
    }
    lines
}

/// The two surfaces for `garment`, over `body` and the garments it's worn over (`unders`). `metre`: the
/// garment's own units in a metre. `coarse`: this many times as far between points (a phone). `None`:
/// there's nothing under it.
pub fn worn_on(body: &[Met], garment: &Bound, unders: &[Met], skeleton: &Skeleton, metre: f64, coarse: f64) -> Option<WornOn> {
    struct Read<'a> {
        met: &'a Met<'a>,
        points: Vec<f32>,
        normals: Vec<f32>,
        bone: Vec<u16>,
        limb: Vec<u16>,
    }
    let read: Vec<Read> = body
        .iter()
        .chain(unders)
        .map(|met| {
            let mesh = met.mesh;
            let mut points = mesh.points.clone();
            let mut normals = mesh.normals.as_ref().map_or_else(|| normals_from(&mesh.points, mesh.index.as_deref()), |n| n.iter().flatten().copied().collect());
            if let Some(into) = met.into {
                let whole = DMat3::from_mat4(into);
                let turn = DMat3::from_cols(whole.x_axis.normalize_or_zero(), whole.y_axis.normalize_or_zero(), whole.z_axis.normalize_or_zero());
                let each = |list: &mut [f32], to: &dyn Fn(DVec3) -> DVec3| {
                    for v in list.chunks_exact_mut(3) {
                        v.copy_from_slice(&to(DVec3::new(v[0] as f64, v[1] as f64, v[2] as f64)).as_vec3().to_array());
                    }
                };
                each(&mut points, &|p| into.transform_point3(p));
                each(&mut normals, &|n| turn * n);
            }
            let bone: Vec<u16> = (0..points.len() / 3).map(|i| met.remap.get(mesh.lead(i)).copied().unwrap_or(0) as u16).collect();
            let limb = bone.iter().map(|b| skeleton.limb.get(*b as usize).copied().unwrap_or(0)).collect();
            Read { met, points, normals, bone, limb }
        })
        .collect();

    // WHAT OF THE BODY LIES OVER THE GARMENT.
    let layers: Vec<LayerMesh> = read[..body.len()].iter().map(|r| LayerMesh { points: &r.points, index: r.met.mesh.index.as_deref(), bone: r.bone.clone(), limb: r.limb.clone() }).collect();
    let bone: Vec<u16> = (0..garment.points.len() / 3).map(|i| garment.lead(i) as u16).collect();
    let limb = bone.iter().map(|b| skeleton.limb.get(*b as usize).copied().unwrap_or(0)).collect();
    let own = LayerMesh { points: &garment.points, index: garment.index.as_deref(), bone, limb };
    let apart = lying_over(&layers, &own, &bone_lines(skeleton, &layers), skeleton.is_arm, metre);

    let spacing = SPACING * metre * coarse;
    fn source<'a>(r: &'a Read, skip: Option<&'a [u8]>) -> SkinSource<'a> {
        let mesh = r.met.mesh;
        SkinSource { points: &r.points, normals: &r.normals, index: mesh.index.as_deref(), skip, limb: &r.limb, carried: (!r.met.drawn).then_some((&mesh.bones, &mesh.shares)) }
    }
    let sources: Vec<SkinSource> = read.iter().enumerate().map(|(r, mesh)| source(mesh, apart.get(r).and_then(Option::as_deref))).collect();
    let under = ClothSkin::new(&sources, spacing, &garment.points, REACH * metre, None)?;
    let over_from: Vec<usize> = (0..body.len()).filter(|r| apart[*r].is_some()).collect();
    let rest: Vec<Vec<u8>> = over_from.iter().map(|r| apart[*r].iter().flatten().map(|v| 1 - v).collect()).collect();
    let sources: Vec<SkinSource> = over_from.iter().zip(&rest).map(|(r, rest)| source(&read[*r], Some(rest))).collect();
    let over = if sources.is_empty() { None } else { ClothSkin::new(&sources, spacing, &garment.points, OVER_REACH * metre, Some(&under)) };
    Some(WornOn { under, over: over.map(|skin| (skin, over_from)) })
}
