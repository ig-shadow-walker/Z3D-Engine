//! Collider shapes from meshes (`Collider::ConvexHullFromMesh`, `Collider::TriMeshFromMesh`).

use bevy::mesh::{Indices, Mesh, VertexAttributeValues};
use bevy::prelude::*;

use crate::Collider;

/// The shape a `...FromMesh` collider stands for, from the mesh: `Collider::ConvexHull` or
/// `Collider::TriMesh`. Other colliders come back as they are. `None` when the mesh has no
/// 3D positions (or, for triangles, isn't made of triangles).
pub fn collider_from_mesh(collider: &Collider, mesh: &Mesh) -> Option<Collider> {
    let positions: Vec<Vec3> = match mesh.attribute(Mesh::ATTRIBUTE_POSITION)? {
        VertexAttributeValues::Float32x3(positions) => positions.iter().map(|p| Vec3::from_array(*p)).collect(),
        _ => return None,
    };
    match collider {
        Collider::ConvexHullFromMesh => Some(Collider::ConvexHull { points: positions }),
        Collider::TriMeshFromMesh => {
            if mesh.primitive_topology() != bevy::mesh::PrimitiveTopology::TriangleList {
                return None;
            }
            let indices: Vec<u32> = match mesh.indices() {
                Some(Indices::U16(indices)) => indices.iter().map(|&i| u32::from(i)).collect(),
                Some(Indices::U32(indices)) => indices.clone(),
                None => (0..positions.len() as u32).collect(),
            };
            let triangles = indices.as_chunks::<3>().0.to_vec();
            Some(Collider::TriMesh { vertices: positions, indices: triangles })
        }
        other => Some(other.clone()),
    }
}
