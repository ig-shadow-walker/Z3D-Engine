//! Raytracing (`raytracing = true` in z3d.toml's [render], realistic look): Bevy Solari's
//! raytraced lighting (light bouncing between surfaces, and soft shadows from every light
//! without shadow maps), on GPUs that can raytrace, at the desktop and high levels. Elsewhere
//! the game draws without it, as the realistic look does.
//!
//! Every mesh with a StandardMaterial takes part, its mesh given what raytracing needs (UVs,
//! tangents, 32-bit indices). Meshes that can't (skinned, or with vertex colours) are drawn but
//! don't cast raytraced light or shadow.

use std::collections::HashSet;

use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::renderer::RenderDevice;
use bevy::solari::prelude::{RaytracingMesh3d, SolariPlugins};

use super::RaytracingSupport;

pub struct RaytracedPlugin;

impl Plugin for RaytracedPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(SolariPlugins).add_systems(PostUpdate, (raytrace_meshes, warn_of_unlit_lights));
    }

    fn finish(&self, app: &mut App) {
        let needs = SolariPlugins::required_wgpu_features();
        let device = app.get_sub_app(RenderApp).and_then(|render| render.world().get_resource::<RenderDevice>());
        let supported = device.is_some_and(|device| device.features().contains(needs));
        if device.is_some() && !supported {
            warn!("raytracing = true, but this GPU can't raytrace: the game draws without raytracing (as the realistic look does).");
        }
        app.insert_resource(RaytracingSupport(supported));
    }
}

/// Raytraced lighting comes from suns (DirectionalLight), glowing surfaces (emissive
/// materials) and environment maps: point and spot lights don't light anything. Says so once.
#[allow(clippy::type_complexity)]
fn warn_of_unlit_lights(
    support: Res<RaytracingSupport>,
    presets: Res<super::RenderPresets>,
    lights: Query<(), Or<(Added<PointLight>, Added<SpotLight>)>>,
    mut warned: Local<bool>,
) {
    if *warned || !support.0 || !presets.settings().raytracing || lights.is_empty() {
        return;
    }
    *warned = true;
    warn!(
        "Raytraced lighting comes from suns (DirectionalLight), glowing surfaces (emissive materials) and environment maps: \
         this scene's point and spot lights don't light it. Use those instead, or another look."
    );
}

/// Meshes found fit for raytracing (made so if they weren't), and ones that can't be.
#[derive(Default)]
struct Checked {
    fit: HashSet<AssetId<Mesh>>,
    unfit: HashSet<AssetId<Mesh>>,
}

#[allow(clippy::type_complexity)]
fn raytrace_meshes(
    mut commands: Commands,
    support: Res<RaytracingSupport>,
    presets: Res<super::RenderPresets>,
    meshes_to_add: Query<(Entity, &Mesh3d), (With<MeshMaterial3d<StandardMaterial>>, Without<RaytracingMesh3d>)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut checked: Local<Checked>,
) {
    // Only while the look raytraces: a game can switch looks.
    if !support.0 || !presets.settings().raytracing {
        return;
    }
    for (entity, mesh) in &meshes_to_add {
        let id = mesh.id();
        if checked.unfit.contains(&id) {
            continue;
        }
        if !checked.fit.contains(&id) {
            // Not loaded yet: next frame.
            let Some(asset) = meshes.get(id) else { continue };
            let fit = match needs(asset) {
                Needs::Nothing => true,
                Needs::Cannot => false,
                Needs::Changes => meshes.get_mut(id).is_some_and(|mut asset| make_fit(&mut asset)),
            };
            if !fit {
                checked.unfit.insert(id);
                continue;
            }
            checked.fit.insert(id);
        }
        commands.entity(entity).insert(RaytracingMesh3d(mesh.0.clone()));
    }
}

enum Needs {
    Nothing,
    Changes,
    Cannot,
}

/// Raytracing takes triangles with positions, normals, UVs and tangents (nothing else), and
/// 32-bit indices.
fn needs(mesh: &Mesh) -> Needs {
    let allowed = [Mesh::ATTRIBUTE_POSITION.id, Mesh::ATTRIBUTE_NORMAL.id, Mesh::ATTRIBUTE_UV_0.id, Mesh::ATTRIBUTE_TANGENT.id, Mesh::ATTRIBUTE_UV_1.id];
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList
        || mesh.indices().is_none()
        || !mesh.contains_attribute(Mesh::ATTRIBUTE_NORMAL)
        || mesh.attributes().any(|(attribute, _)| !allowed.contains(&attribute.id))
    {
        return Needs::Cannot;
    }
    if mesh.contains_attribute(Mesh::ATTRIBUTE_UV_0)
        && mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT)
        && !mesh.contains_attribute(Mesh::ATTRIBUTE_UV_1)
        && matches!(mesh.indices(), Some(Indices::U32(_)))
    {
        Needs::Nothing
    } else {
        Needs::Changes
    }
}

fn make_fit(mesh: &mut Mesh) -> bool {
    if !mesh.contains_attribute(Mesh::ATTRIBUTE_UV_0) {
        let count = mesh.count_vertices();
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32, 0.0]; count]);
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, vec![[0.0f32, 0.0, 0.0, 0.0]; count]);
    }
    if !mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT) && mesh.generate_tangents().is_err() {
        return false;
    }
    mesh.remove_attribute(Mesh::ATTRIBUTE_UV_1);
    if let Some(indices) = mesh.indices_mut()
        && let Indices::U16(_) = indices
    {
        *indices = Indices::U32(indices.iter().map(|i| i as u32).collect());
    }
    true
}

/// Turns Solari's lighting on a 3D camera on or off.
pub(super) fn apply_to_camera(camera: &mut EntityCommands, on: bool) {
    use bevy::camera::CameraMainTextureUsages;
    use bevy::render::render_resource::TextureUsages;
    use bevy::solari::prelude::SolariLighting;
    if on {
        camera.insert((SolariLighting::default(), CameraMainTextureUsages::default().with(TextureUsages::STORAGE_BINDING)));
    } else {
        camera.try_remove::<SolariLighting>();
    }
}
