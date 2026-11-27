//! Scene files: `.bsn` files in the game's `assets/` folder, written in the syntax of Bevy's
//! `bsn!` macro, loaded as Bevy scenes.
//!
//! ```ignore
//! commands.spawn(ScenePatchInstance(asset_server.load("scenes/main.bsn")));
//! ```
//!
//! Loading a file reads it and the files it includes (`:"prefabs/enemy.bsn"`), finds every
//! component among the game's registered types, and builds their values. Mistakes are found
//! here, before anything spawns, and reported with the file, line and column. The result is a
//! Bevy [`ScenePatch`], so scene files spawn, nest and combine like scenes written in Rust.
//!
//! A game's own components can be used once they derive `Reflect` and say
//! `#[reflect(Component)]` (and `#[reflect(Default)]` to be listed without every field).

pub(crate) mod build;
mod inline;
mod known;
mod reload;
mod report;
pub mod text;

pub use report::{FileStatus, SceneStatus};
pub(crate) use report::{report_file_error, report_file_loaded};

pub use reload::FromSceneFile;

/// Where an entity made by a scene file comes from: its address, and where it's written.
///
/// The address is the scene file plus the path of names from the scene's root
/// (`scenes/main.bsn#Enemies/Boss`); an entity without a name, or sharing it with a
/// sibling, is named by its position among its siblings, from 0 (`scenes/main.bsn#Enemies/2`).
/// Where it's written can be another file: a prefab's own parts are written in the prefab.
#[derive(Component, Reflect, Default, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct SceneEntity {
    /// The scene file that made it (the root of its address), in `assets/`.
    pub scene: String,
    /// Its path of names (or positions) from that scene's root; empty for the root.
    pub path: String,
    /// The file it's written in: the scene, or a prefab the scene includes.
    pub file: String,
    /// Its path inside that file.
    pub file_path: String,
    /// The line it starts on in that file.
    pub line: u32,
    /// The prefab file it includes, if any.
    pub prefab: Option<String>,
}

impl SceneEntity {
    /// `scenes/main.bsn#Enemies/Boss`, or just the file for the root.
    pub fn address(&self) -> String {
        if self.path.is_empty() { self.scene.clone() } else { format!("{}#{}", self.scene, self.path) }
    }
}

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::ecs::error::BevyError;
use bevy::ecs::reflect::AppTypeRegistry;
use bevy::ecs::template::{SceneEntityReference, TemplateContext};
use bevy::prelude::*;
use bevy::reflect::TypeRegistryArc;
use bevy::scene::{ErasedBundleTemplate, ResolveContext, ResolveSceneError, ResolvedScene, Scene, ScenePatch};
use z3d_bsn::{Entity as BsnEntity, Entry};

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bevy::ecs::reflect::ReflectComponent;
use bevy::reflect::PartialReflect;
use build::{BuiltEntity, Builder, Files};
pub use inline::InlineAssets;


/// Loads `.bsn` scene files as Bevy scenes. Part of [`Z3dPlugins`](crate::Z3dPlugins).
pub struct SceneFilesPlugin;

impl Plugin for SceneFilesPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(InlineAssets::with_defaults())
            .init_resource::<SceneStatus>()
            .init_asset_loader::<SceneFileLoader>()
            // Between Bevy resolving a reloaded scene and spawning newly queued ones.
            .add_systems(
                bevy::app::SpawnScene,
                reload::reload_scene_files.after(bevy::scene::resolve_scene_patches).before(bevy::scene::spawn_queued),
            )
            .add_systems(Last, report::report_scene_events);
    }
}

/// A problem in a scene file (or a file it includes), with where it is.
#[derive(Debug, Clone)]
pub struct SceneFileError {
    /// The file with the problem, as an asset path (`scenes/main.bsn`).
    pub file: String,
    /// Line and column, from 1, when the problem is at a place in the file.
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
    /// How to fix it, when there's something specific to say.
    pub help: Option<String>,
}

impl SceneFileError {
    /// A problem at a place in `file`.
    pub fn at(file: &str, source: &str, error: &z3d_bsn::Error) -> Self {
        let place = z3d_bsn::location(source, error.span.start);
        SceneFileError {
            file: file.to_string(),
            line: Some(place.line),
            column: Some(place.column),
            message: error.message.clone(),
            help: error.help.clone(),
        }
    }

    /// A problem with `file` as a whole.
    pub fn file(file: &str, message: impl Into<String>) -> Self {
        SceneFileError { file: file.to_string(), line: None, column: None, message: message.into(), help: None }
    }
}

impl std::fmt::Display for SceneFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.line, self.column) {
            (Some(line), Some(column)) => write!(f, "{}:{line}:{column}: {}", self.file, self.message)?,
            _ => write!(f, "{}: {}", self.file, self.message)?,
        }
        if let Some(help) = &self.help {
            write!(f, "\n  help: {help}")?;
        }
        Ok(())
    }
}

impl std::error::Error for SceneFileError {}

#[derive(TypePath)]
pub struct SceneFileLoader {
    registry: TypeRegistryArc,
    inline: InlineAssets,
}

impl FromWorld for SceneFileLoader {
    fn from_world(world: &mut World) -> Self {
        SceneFileLoader {
            registry: world.resource::<AppTypeRegistry>().0.clone(),
            inline: world.get_resource::<InlineAssets>().cloned().unwrap_or_else(InlineAssets::with_defaults),
        }
    }
}

impl AssetLoader for SceneFileLoader {
    type Asset = ScenePatch;
    type Settings = ();
    type Error = SceneFileError;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), load_context: &mut LoadContext<'_>) -> Result<ScenePatch, SceneFileError> {
        let path = load_context.path().to_string();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.map_err(|e| SceneFileError::file(&path, format!("couldn't read it: {e}")))?;
        let files = read_files(load_context, path, bytes).await?;

        let registry = self.registry.read();
        let mut builder = Builder::new(&registry, build::Assets::Loading(load_context), &self.inline, &files);
        let root = builder.build_root().map_err(|e| {
            let (file, source, _) = &files.files[e.file];
            SceneFileError::at(file, source, &e.error)
        })?;
        Ok(ScenePatch { scene: Some(Box::new(FileScene(root))), dependencies: Vec::new(), resolved: None })
    }

    fn extensions(&self) -> &[&str] {
        &["bsn"]
    }
}

/// Reads and parses the scene file and every file it includes, however deep.
async fn read_files(load_context: &mut LoadContext<'_>, path: String, bytes: Vec<u8>) -> Result<Files, SceneFileError> {
    let source = String::from_utf8(bytes).map_err(|_| SceneFileError::file(&path, "isn't UTF-8 text"))?;
    let parsed = z3d_bsn::parse(&source).map_err(|e| SceneFileError::at(&path, &source, &e))?;
    let mut pending = includes(&parsed, 0);
    let mut files = Files { files: vec![(path, source, parsed)] };
    while let Some((include, span, from)) = pending.pop() {
        if files.files.iter().any(|(p, ..)| *p == include) {
            continue;
        }
        let bytes = match load_context.read_asset_bytes(include.clone()).await {
            Ok(bytes) => bytes,
            Err(e) => {
                let (file, source, _) = &files.files[from];
                return Err(SceneFileError::at(file, source, &z3d_bsn::Error::new(format!("couldn't read `{include}`: {e}"), span)));
            }
        };
        let source = String::from_utf8(bytes).map_err(|_| SceneFileError::file(&include, "isn't UTF-8 text"))?;
        let parsed = z3d_bsn::parse(&source).map_err(|e| SceneFileError::at(&include, &source, &e))?;
        pending.extend(includes(&parsed, files.files.len()));
        files.files.push((include, source, parsed));
    }
    Ok(files)
}

/// The files an entity (and its children) include, with where, and the index of the file
/// they're in.
pub(crate) fn includes(entity: &BsnEntity, file: usize) -> Vec<(String, z3d_bsn::Span, usize)> {
    let mut found = Vec::new();
    for entry in &entity.entries {
        match entry {
            Entry::Include { path, span } => found.push((path.clone(), *span, file)),
            Entry::Related { entities, .. } => entities.iter().for_each(|e| found.extend(includes(e, file))),
            _ => {}
        }
    }
    found
}

/// A scene file, built: what each entity gets, ready to insert.
struct FileScene(BuiltEntity);

impl Scene for FileScene {
    fn resolve(self, _context: &mut ResolveContext, scene: &mut ResolvedScene) -> Result<(), ResolveSceneError> {
        // Entities referred to by `#Name` values go through Bevy's scene entity references, as
        // `bsn!`'s do: each spawn of the scene gets its own entities for them.
        static RESOLVED: AtomicU64 = AtomicU64::new(0);
        let resolve = RESOLVED.fetch_add(1, Ordering::Relaxed);
        let references: Arc<Vec<Option<SceneEntityReference>>> =
            Arc::new(self.0.references.iter().map(|slot| slot.map(|slot| reference(slot, resolve))).collect());
        resolve_entity(self.0, scene, &references, resolve);
        Ok(())
    }
}

/// Bevy's reference for the `slot`th entity a scene file's `#Name` values refer to.
fn reference(slot: usize, resolve: u64) -> SceneEntityReference {
    SceneEntityReference::new(("z3d scene file", 0, 0), slot, resolve)
}

fn resolve_entity(entity: BuiltEntity, scene: &mut ResolvedScene, references: &Arc<Vec<Option<SceneEntityReference>>>, resolve: u64) {
    if let Some(slot) = entity.reference {
        scene.entity_references.push(reference(slot, resolve));
    }
    let components = entity
        .components
        .into_iter()
        .map(|c| {
            let refers = has_reference(c.value.as_ref());
            (c.type_id, c.reflect, Arc::from(c.value), refers)
        })
        .collect();
    scene.push_bundle_template_erased(Box::new(ReflectedComponents(components, entity.scene_entity, references.clone())));
    if !entity.children.is_empty() {
        let children: Vec<ResolvedScene> = entity
            .children
            .into_iter()
            .map(|child| {
                let mut resolved = ResolvedScene::default();
                resolve_entity(child, &mut resolved, references, resolve);
                resolved
            })
            .collect();
        scene.get_or_insert_related_resolved_scenes::<ChildOf>().scenes.extend(children);
    }
}

/// Whether a value holds a stand-in for a `#Name` value somewhere inside.
fn has_reference(value: &dyn PartialReflect) -> bool {
    let mut found = false;
    if let Ok(mut copy) = value.to_dynamic() {
        each_entity(copy.as_mut(), &mut |entity| found |= build::reference_index(*entity).is_some());
    }
    found
}

/// Calls `visit` on every `Entity` inside a value.
fn each_entity(value: &mut dyn PartialReflect, visit: &mut dyn FnMut(&mut Entity)) {
    use bevy::reflect::ReflectMut;
    if let Some(entity) = value.try_downcast_mut::<Entity>() {
        visit(entity);
        return;
    }
    match value.reflect_mut() {
        ReflectMut::Struct(s) => (0..s.field_len()).for_each(|i| each_entity(s.field_at_mut(i).expect("in range"), visit)),
        ReflectMut::TupleStruct(s) => (0..s.field_len()).for_each(|i| each_entity(s.field_mut(i).expect("in range"), visit)),
        ReflectMut::Tuple(t) => (0..t.field_len()).for_each(|i| each_entity(t.field_mut(i).expect("in range"), visit)),
        ReflectMut::List(l) => (0..l.len()).for_each(|i| each_entity(l.get_mut(i).expect("in range"), visit)),
        ReflectMut::Array(a) => (0..a.len()).for_each(|i| each_entity(a.get_mut(i).expect("in range"), visit)),
        ReflectMut::Enum(e) => (0..e.field_len()).for_each(|i| each_entity(e.field_at_mut(i).expect("in range"), visit)),
        _ => {}
    }
}

/// An entity's components from a scene file, inserted through reflection. The values are
/// shared by every copy of the scene, and never change; a component holding `#Name` values
/// is copied for each spawn, with the entities it refers to put in.
struct ReflectedComponents(
    Vec<(std::any::TypeId, ReflectComponent, Arc<dyn PartialReflect>, bool)>,
    SceneEntity,
    Arc<Vec<Option<SceneEntityReference>>>,
);

impl ErasedBundleTemplate for ReflectedComponents {
    unsafe fn apply(&self, context: &mut TemplateContext) -> Result<(), BevyError> {
        let registry = context.entity.world().resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        for (_, reflect, value, refers) in &self.0 {
            if !refers {
                reflect.insert(context.entity, value.as_ref(), &registry);
                continue;
            }
            let Ok(mut copy) = value.as_ref().to_dynamic() else {
                reflect.insert(context.entity, value.as_ref(), &registry);
                continue;
            };
            each_entity(copy.as_mut(), &mut |entity| {
                if let Some(Some(reference)) = build::reference_index(*entity).and_then(|i| self.2.get(i)) {
                    *entity = context.get_entity(*reference);
                }
            });
            reflect.insert(context.entity, copy.as_ref(), &registry);
        }
        context.entity.insert((FromSceneFile { components: self.0.iter().map(|(type_id, ..)| *type_id).collect() }, self.1.clone()));
        Ok(())
    }

    fn clone_template(&self) -> Box<dyn ErasedBundleTemplate> {
        Box::new(ReflectedComponents(self.0.clone(), self.1.clone(), self.2.clone()))
    }
}
