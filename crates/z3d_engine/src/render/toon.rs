//! The toon look's shading: every mesh's [`StandardMaterial`] is drawn by a [`ToonMaterial`]
//! made from it, which puts the light into `toon.bands` flat bands.
//!
//! The mesh's own material stays its material: it's kept on the mesh in [`ToonOf`], and
//! changes to it (`Assets<StandardMaterial>`) show at once. Giving a mesh a new
//! `MeshMaterial3d<StandardMaterial>` works as anywhere else; it's taken over the same way.

use std::collections::HashMap;

use bevy::asset::embedded_asset;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;

use super::RenderPresets;

/// A StandardMaterial drawn in bands of light.
pub type ToonMaterial = ExtendedMaterial<StandardMaterial, ToonShading>;

/// The banding on top of a [`StandardMaterial`].
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct ToonShading {
    /// x: how many bands of light and shade.
    #[uniform(100)]
    pub params: Vec4,
}

const SHADER: &str = "embedded://z3d_engine/render/toon.wesl";

impl MaterialExtension for ToonShading {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }

    fn deferred_fragment_shader() -> ShaderRef {
        SHADER.into()
    }
}

/// The material a mesh has, while the toon look draws it with a [`ToonMaterial`].
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component)]
pub struct ToonOf(pub Handle<StandardMaterial>);

/// The toon material made for each StandardMaterial, so meshes sharing one share the other.
#[derive(Resource, Default)]
struct Made(HashMap<AssetId<StandardMaterial>, Handle<ToonMaterial>>);

pub struct ToonPlugin;

impl Plugin for ToonPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "toon.wesl");
        app.add_plugins(MaterialPlugin::<ToonMaterial>::default())
            .register_type::<ToonOf>()
            .init_resource::<Made>()
            .add_systems(PostUpdate, (take_over, follow_changes, keep_bands));
    }
}

fn shading(presets: &RenderPresets) -> ToonShading {
    ToonShading { params: Vec4::new(presets.settings().toon.bands as f32, 0.0, 0.0, 0.0) }
}

/// Draws meshes given a StandardMaterial with its toon version instead.
fn take_over(
    mut commands: Commands,
    presets: Res<RenderPresets>,
    meshes: Query<(Entity, &MeshMaterial3d<StandardMaterial>), Changed<MeshMaterial3d<StandardMaterial>>>,
    standard: Res<Assets<StandardMaterial>>,
    mut toon: ResMut<Assets<ToonMaterial>>,
    mut made: ResMut<Made>,
) {
    for (entity, material) in &meshes {
        let handle = made
            .0
            .entry(material.id())
            .or_insert_with(|| {
                // Not loaded yet: it's filled in when it is (follow_changes).
                let base = standard.get(&material.0).cloned().unwrap_or_default();
                toon.add(ToonMaterial { base, extension: shading(&presets) })
            })
            .clone();
        commands
            .entity(entity)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert((MeshMaterial3d(handle), ToonOf(material.0.clone())));
    }
}

/// Changes to a StandardMaterial show in its toon version.
fn follow_changes(
    mut events: MessageReader<AssetEvent<StandardMaterial>>,
    standard: Res<Assets<StandardMaterial>>,
    mut toon: ResMut<Assets<ToonMaterial>>,
    mut made: ResMut<Made>,
) {
    for event in events.read() {
        match *event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } => {
                if let (Some(handle), Some(base)) = (made.0.get(&id), standard.get(id))
                    && let Some(mut material) = toon.get_mut(handle)
                {
                    material.base = base.clone();
                }
            }
            AssetEvent::Removed { id } => {
                made.0.remove(&id);
            }
            _ => {}
        }
    }
}

/// `toon.bands` changed while running: every toon material follows.
fn keep_bands(presets: Res<RenderPresets>, made: Res<Made>, mut toon: ResMut<Assets<ToonMaterial>>, mut bands: Local<u32>) {
    let now = presets.settings().toon.bands;
    if !presets.is_changed() || now == *bands {
        return;
    }
    *bands = now;
    let shading = shading(&presets);
    for handle in made.0.values() {
        if let Some(mut material) = toon.get_mut(handle) {
            material.extension = shading.clone();
        }
    }
}
