//! Live reload: when a scene file (or a file it includes) changes while the game runs, the
//! entities it made are rebuilt from the new version.
//!
//! Every entity a scene file makes is marked with [`FromSceneFile`], listing the components
//! the file gave it. On reload, the scene's root keeps its identity (and whatever the game
//! added to it): only the file's components are replaced, and the entities the file made
//! under it are spawned again. Changes the game made to those entities while running are
//! lost. Watching files needs the engine's `live_reload` feature, which `z3d run` turns on.

use std::any::TypeId;

use bevy::ecs::bundle::BundleScratch;
use bevy::ecs::message::MessageCursor;
use bevy::prelude::*;
use bevy::scene::{ScenePatch, ScenePatchInstance};

/// Marks an entity made by a scene file, with the components the file gave it.
#[derive(Component, Debug, Clone)]
pub struct FromSceneFile {
    pub components: Vec<TypeId>,
}

type SceneRoots = QueryState<(Entity, &'static ScenePatchInstance), With<FromSceneFile>>;

/// Rebuilds the entities of scene files that were loaded again.
pub fn reload_scene_files(
    world: &mut World,
    mut reader: Local<MessageCursor<AssetEvent<ScenePatch>>>,
    mut scratch: Local<BundleScratch>,
    mut roots: Local<Option<SceneRoots>>,
) {
    let reloaded: Vec<AssetId<ScenePatch>> = {
        let events = world.resource::<Messages<AssetEvent<ScenePatch>>>();
        reader
            .read(events)
            .filter_map(|event| match event {
                AssetEvent::LoadedWithDependencies { id } => Some(*id),
                _ => None,
            })
            .collect()
    };
    if reloaded.is_empty() {
        return;
    }
    let roots = roots.get_or_insert_with(|| world.query_filtered());
    for id in reloaded {
        // Entities that were made from this file before: the first spawn isn't a reload.
        let entities: Vec<Entity> = roots.iter(world).filter(|(_, instance)| instance.0.id() == id).map(|(e, _)| e).collect();
        if entities.is_empty() {
            continue;
        }
        let Some(resolved) = world.resource::<Assets<ScenePatch>>().get(id).and_then(|patch| patch.resolved.clone()) else {
            continue;
        };
        let path = world.resource::<AssetServer>().get_path(id).map(|p| p.to_string()).unwrap_or_default();
        for entity in entities {
            clear(world, entity);
            let Ok(mut entity_mut) = world.get_entity_mut(entity) else { continue };
            if let Err(error) = resolved.apply(&mut entity_mut, &mut scratch) {
                error!("Couldn't reload {path}: {error}");
            }
        }
        info!("Reloaded {path}");
    }
}

/// Takes away what a scene file gave an entity: its components, and the entities it made
/// under it.
fn clear(world: &mut World, entity: Entity) {
    let Some(from_file) = world.get::<FromSceneFile>(entity).cloned() else { return };
    let made_by_file: Vec<Entity> = world
        .get::<Children>(entity)
        .map(|children| children.iter().filter(|child| world.get::<FromSceneFile>(*child).is_some()).collect())
        .unwrap_or_default();
    for child in made_by_file {
        world.entity_mut(child).despawn();
    }
    let ids: Vec<_> = from_file.components.iter().filter_map(|type_id| world.components().get_id(*type_id)).collect();
    let mut entity_mut = world.entity_mut(entity);
    for id in ids {
        entity_mut.remove_by_id(id);
    }
    entity_mut.remove::<FromSceneFile>();
}
