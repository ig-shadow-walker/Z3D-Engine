//! Save games: the player's progress in a slot ("1", "2", "autosave", ...), as a readable
//! file in the game's data folder (see [`crate::data`]).
//!
//! What's saved:
//!
//! - every entity with [`Saved`]: its components, written as in scene files (all of its own,
//!   or just those [`Saved::only`] names). Entities from scene files are matched by their
//!   address when loading; entities spawned while playing are spawned again.
//! - the game's own data: resources it registers with [`SaveAppExt::save_resource`];
//! - entities from scene files that were removed while playing (a coin picked up).
//!
//! ```ignore
//! app.save_resource::<Progress>();
//!
//! fn pause_menu(mut commands: Commands, keys: Res<ButtonInput<KeyCode>>) {
//!     if keys.just_pressed(KeyCode::F5) {
//!         commands.save_game("1");
//!     }
//!     if keys.just_pressed(KeyCode::F9) {
//!         commands.load_game("1");
//!     }
//! }
//! ```
//!
//! Loading puts what was saved on top of the game as it is: what a save leaves out (a
//! component added in a later version of the game) keeps its value, and what it has that
//! the game no longer knows is skipped with a warning, so old saves keep loading. A save is
//! written to a new file first and only then takes the old one's place (which is kept as a
//! backup, and loaded if the new one turns out unreadable).

use std::any::TypeId;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use bevy::ecs::reflect::ReflectComponent;
use bevy::prelude::*;
use bevy::reflect::std_traits::ReflectDefault;
use bevy::reflect::{GetTypeRegistration, PartialReflect, TypeRegistry};

use crate::SceneEntity;
use crate::scene::build::{Assets, Builder, Files};
use crate::scene::text::{find_entity, find_type, to_bsn};

/// The save file format this engine writes and reads.
const FORMAT: i64 = 1;

/// Saves this entity's state in save games.
#[derive(Component, Reflect, Default, Debug, Clone)]
#[reflect(Component, Default)]
pub struct Saved {
    /// Only these components (by name, such as `"Health"`); empty: all of the entity's own.
    pub only: Vec<String>,
    /// Never these.
    pub skip: Vec<String>,
}

/// `z3d.toml`'s `[saves]`.
#[derive(serde::Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SavesSettings {
    /// Saves to the "autosave" slot this often (0 or none: never).
    pub autosave_minutes: Option<f32>,
}

/// Finds the entity holding a resource.
type ResourceHolder = fn(&World) -> Option<Entity>;

/// One save slot, for a load menu.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotInfo {
    pub slot: String,
    /// What the game said about it ([`Saves::set_label`]): a level's name, say.
    pub label: String,
    /// When, in UTC: `2026-11-20 16:40:12`.
    pub saved_at: String,
    /// Seconds played.
    pub playtime: f64,
    pub game_version: String,
}

/// Save games: the slots there are, the label and playtime the next save gets.
#[derive(Resource, Debug)]
pub struct Saves {
    /// Where saves go (none: the game can't save).
    dir: Option<PathBuf>,
    game_version: String,
    start_scene: Option<String>,
    label: String,
    /// Playtime from the save loaded last, and the game's clock when it was loaded.
    playtime_base: f64,
    playtime_since: f64,
    /// Scene entities with [`Saved`] removed while playing.
    removed: BTreeSet<String>,
    /// Saved resources: their type, and how to find the entity holding each (resources are
    /// components of their own entities).
    resources: Vec<(TypeId, ResourceHolder)>,
    /// Changes an older save before loading it: `(its game version, the save)`.
    migrate: Option<fn(&str, &mut toml::Table)>,
    autosave_minutes: f32,
    last_autosave: f64,
}

impl Saves {
    /// The folder saves are kept in.
    pub fn folder(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// What the next save is called in load menus (a level's name, say).
    pub fn set_label(&mut self, label: impl Into<String>) {
        self.label = label.into();
    }

    /// Seconds played, counting from the save loaded last.
    pub fn playtime(&self, time: &Time<Virtual>) -> f64 {
        self.playtime_base + time.elapsed_secs_f64() - self.playtime_since
    }

    /// Changes saves from older versions of the game before they load (fields renamed, say).
    pub fn set_migration(&mut self, migrate: fn(&str, &mut toml::Table)) {
        self.migrate = Some(migrate);
    }

    fn file(&self, slot: &str) -> Result<PathBuf, String> {
        check_slot(slot)?;
        let dir = self.dir.as_ref().ok_or("this game has nowhere to keep saves")?;
        Ok(dir.join(format!("{slot}.save")))
    }

    /// Whether a slot has a save.
    pub fn exists(&self, slot: &str) -> bool {
        self.file(slot).is_ok_and(|f| f.is_file())
    }

    /// Every slot with a save, newest first.
    pub fn slots(&self) -> Vec<SlotInfo> {
        let Some(dir) = &self.dir else { return Vec::new() };
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut slots: Vec<SlotInfo> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let slot = name.strip_suffix(".save")?.to_string();
                let table = std::fs::read_to_string(entry.path()).ok()?.parse::<toml::Table>().ok()?;
                let header = table.get("save")?.as_table()?;
                let text = |key: &str| header.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_string();
                Some(SlotInfo {
                    slot,
                    label: text("label"),
                    saved_at: text("saved_at"),
                    playtime: header.get("playtime").and_then(|v| v.as_float()).unwrap_or(0.0),
                    game_version: text("game_version"),
                })
            })
            .collect();
        slots.sort_by(|a, b| b.saved_at.cmp(&a.saved_at));
        slots
    }

    /// Deletes a slot's save (and its backup).
    pub fn delete(&self, slot: &str) -> Result<(), String> {
        let file = self.file(slot)?;
        if !file.is_file() {
            return Err(format!("there's no save in slot `{slot}`"));
        }
        std::fs::remove_file(&file).map_err(|e| format!("couldn't delete {}: {e}", file.display()))?;
        let _ = std::fs::remove_file(file.with_extension("save.bak"));
        Ok(())
    }

    /// The save file's text, as written.
    pub fn read(&self, slot: &str) -> Result<String, String> {
        let file = self.file(slot)?;
        std::fs::read_to_string(&file).map_err(|_| format!("there's no save in slot `{slot}`"))
    }
}

/// Slot names become file names: letters, digits, `-` and `_`.
fn check_slot(slot: &str) -> Result<(), String> {
    if slot.is_empty() || slot.len() > 64 || !slot.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("`{slot}` isn't a slot name: use letters, digits, - and _ (such as 1, autosave, chapter-2)"));
    }
    Ok(())
}

/// What happened to a save or load.
#[derive(Message, Debug, Clone, PartialEq)]
pub enum SaveEvent {
    Saved { slot: String },
    /// Loaded; `warnings` lists what was skipped (things the game no longer has).
    Loaded { slot: String, warnings: Vec<String> },
    Failed { slot: String, error: String },
}

/// Saving and loading from systems.
pub trait SaveCommands {
    /// Saves the game in a slot at the end of this frame ([`SaveEvent`] says how it went).
    fn save_game(&mut self, slot: impl Into<String>);
    /// Loads a slot's save at the end of this frame.
    fn load_game(&mut self, slot: impl Into<String>);
}

impl SaveCommands for Commands<'_, '_> {
    fn save_game(&mut self, slot: impl Into<String>) {
        let slot = slot.into();
        self.queue(move |world: &mut World| {
            let event = match save(world, &slot) {
                Ok(_) => SaveEvent::Saved { slot },
                Err(error) => {
                    warn!("Couldn't save in slot {slot}: {error}");
                    SaveEvent::Failed { slot, error }
                }
            };
            world.write_message(event);
        });
    }

    fn load_game(&mut self, slot: impl Into<String>) {
        let slot = slot.into();
        self.queue(move |world: &mut World| {
            let event = match load(world, &slot) {
                Ok(warnings) => SaveEvent::Loaded { slot, warnings },
                Err(error) => {
                    warn!("Couldn't load slot {slot}: {error}");
                    SaveEvent::Failed { slot, error }
                }
            };
            world.write_message(event);
        });
    }
}

/// Registering the game's own data to save.
pub trait SaveAppExt {
    /// Saves a resource (its value, written as in scene files) in save games.
    fn save_resource<R: Resource + Reflect + FromReflect + TypePath + GetTypeRegistration + Default>(&mut self) -> &mut Self;
}

impl SaveAppExt for App {
    fn save_resource<R: Resource + Reflect + FromReflect + TypePath + GetTypeRegistration + Default>(&mut self) -> &mut Self {
        self.register_type::<R>().register_type_data::<R, ReflectComponent>().init_resource::<R>();
        if let Some(mut saves) = self.world_mut().get_resource_mut::<Saves>() {
            saves.resources.push((TypeId::of::<R>(), |world| world.resource_entity::<R>()));
        } else {
            warn!("save_resource needs the save plugin (Z3dPlugins) added first.");
        }
        self
    }
}

pub struct SavesPlugin {
    pub settings: SavesSettings,
    pub dir: Option<PathBuf>,
    pub game_version: String,
    pub start_scene: Option<String>,
}

impl Plugin for SavesPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<Saved>()
            .add_message::<SaveEvent>()
            .insert_resource(Saves {
                dir: self.dir.clone(),
                game_version: self.game_version.clone(),
                start_scene: self.start_scene.clone(),
                label: String::new(),
                playtime_base: 0.0,
                playtime_since: 0.0,
                removed: BTreeSet::new(),
                resources: Vec::new(),
                migrate: None,
                autosave_minutes: self.settings.autosave_minutes.unwrap_or(0.0),
                last_autosave: 0.0,
            })
            .add_observer(note_removed)
            .add_systems(Update, autosave);
    }
}

/// A saved scene entity going: remembered, so loading removes it too.
fn note_removed(removed: On<Remove<Saved>>, scenes: Query<&SceneEntity>, mut saves: ResMut<Saves>) {
    if let Ok(scene) = scenes.get(removed.entity) {
        saves.removed.insert(scene.address());
    }
}

fn autosave(mut commands: Commands, mut saves: ResMut<Saves>, time: Res<Time<Real>>) {
    if saves.autosave_minutes <= 0.0 || saves.dir.is_none() {
        return;
    }
    let now = time.elapsed_secs_f64();
    if now - saves.last_autosave >= saves.autosave_minutes as f64 * 60.0 {
        saves.last_autosave = now;
        commands.save_game("autosave");
    }
}

/// Components never saved: what Bevy works out itself, the hierarchy, z3d's own notes.
const NOT_SAVED: [&str; 17] = [
    "GlobalTransform",
    "InheritedVisibility",
    "ViewVisibility",
    "TransformTreeChanged",
    "VisibilityClass",
    "Aabb",
    "ChildOf",
    "Children",
    "SceneEntity",
    "Frustum",
    "VisibleEntities",
    "CameraMainTextureUsages",
    "CameraRenderGraph",
    "FromSceneFile",
    "SoundStatus",
    "GamepadDetails",
    "Gamepad",
];

/// Physics engines' own components (z3d keeps them in step with z3d's, which are saved).
fn is_engine_internal(type_path: &str) -> bool {
    ["avian3d::", "avian2d::", "bevy_rapier3d::", "bevy_rapier2d::", "bevy_transform_interpolation::", "bevy_render::", "bevy_camera::primitives"]
        .iter()
        .any(|p| type_path.starts_with(p))
}

/// A component's name in a save: its short name, or its full path when two types share it.
fn type_key(registry: &TypeRegistry, type_path: &str, short: &str) -> String {
    if registry.is_ambiguous(short) { type_path.to_string() } else { short.to_string() }
}

/// Saves the game in a slot now. Returns the file.
pub fn save(world: &mut World, slot: &str) -> Result<PathBuf, String> {
    let file = world.resource::<Saves>().file(slot)?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();

    // The game's own data.
    let mut resources = toml::Table::new();
    for (type_id, holder) in world.resource::<Saves>().resources.clone() {
        let Some(registration) = registry.get(type_id) else { continue };
        let Some(reflect) = registration.data::<ReflectComponent>() else { continue };
        let Some(holder) = holder(world) else { continue };
        let Some(value) = reflect.reflect(world.entity(holder)) else { continue };
        let info = registration.type_info();
        let key = type_key(&registry, info.type_path(), info.type_path_table().short_path());
        resources.insert(key, toml::Value::String(to_bsn(value.as_partial_reflect(), &registry, world)));
    }

    // Saved entities.
    let mut saved = world.query::<(Entity, &Saved, Option<&SceneEntity>)>();
    let list: Vec<(Entity, Saved, Option<String>)> = saved.iter(world).map(|(e, s, scene)| (e, s.clone(), scene.map(SceneEntity::address))).collect();
    let mut entities = Vec::new();
    let mut present = BTreeSet::new();
    for (entity, saved, address) in list {
        let mut components = toml::Table::new();
        let ids: Vec<_> = world.entity(entity).archetype().iter_components().collect();
        for id in ids {
            let Some(type_id) = world.components().get_info(id).and_then(|info| info.type_id()) else { continue };
            let Some(registration) = registry.get(type_id) else { continue };
            let Some(reflect) = registration.data::<ReflectComponent>() else { continue };
            let info = registration.type_info();
            let short = info.type_path_table().short_path();
            let name = info.type_path_table().ident().unwrap_or(short);
            if NOT_SAVED.contains(&name) || is_engine_internal(info.type_path()) {
                continue;
            }
            if (!saved.only.is_empty() && name != "Saved" && !saved.only.iter().any(|o| o == name)) || saved.skip.iter().any(|s| s == name) {
                continue;
            }
            let Some(value) = reflect.reflect(world.entity(entity)) else { continue };
            let text = to_bsn(value.as_partial_reflect(), &registry, world);
            // Values with no written form (meshes made in code, say) aren't saved.
            if text.contains("/*") {
                continue;
            }
            components.insert(type_key(&registry, info.type_path(), short), toml::Value::String(text));
        }
        let mut item = toml::Table::new();
        match &address {
            Some(address) => {
                item.insert("address".into(), toml::Value::String(address.clone()));
                present.insert(address.clone());
            }
            None => {
                item.insert("spawned".into(), toml::Value::Boolean(true));
            }
        }
        item.insert("components".into(), toml::Value::Table(components));
        entities.push(toml::Value::Table(item));
    }

    let saves = world.resource::<Saves>();
    let mut header = toml::Table::new();
    header.insert("format".into(), toml::Value::Integer(FORMAT));
    header.insert("game_version".into(), toml::Value::String(saves.game_version.clone()));
    header.insert("saved_at".into(), toml::Value::String(utc_now()));
    let playtime = world.get_resource::<Time<Virtual>>().map_or(0.0, |t| saves.playtime(t));
    header.insert("playtime".into(), toml::Value::Float((playtime * 10.0).round() / 10.0));
    header.insert("label".into(), toml::Value::String(saves.label.clone()));
    if let Some(scene) = &saves.start_scene {
        header.insert("scene".into(), toml::Value::String(scene.clone()));
    }
    let removed: Vec<toml::Value> = saves.removed.iter().filter(|a| !present.contains(*a)).cloned().map(toml::Value::String).collect();

    let mut table = toml::Table::new();
    if !resources.is_empty() {
        table.insert("resources".into(), toml::Value::Table(resources));
    }
    if !removed.is_empty() {
        table.insert("removed".into(), toml::Value::Array(removed));
    }
    table.insert("entities".into(), toml::Value::Array(entities));
    let text = format!(
        "# A z3d save game. It's readable and can be edited; the game checks it when loading.\n\
         # [resources]: the game's own data. [[entities]]: saved entities, by their address in\n\
         # their scene file (or spawned while playing), with their components as scene files\n\
         # write them. removed: scene entities that were gone.\n\n[save]\n{}\n{}",
        toml::to_string_pretty(&header).map_err(|e| e.to_string())?,
        toml::to_string_pretty(&table).map_err(|e| e.to_string())?
    );
    write_safely(&file, &text)?;
    Ok(file)
}

/// Writes to a new file, then puts it in the old one's place (kept as `.bak`): a crash part
/// way leaves the last save as it was.
fn write_safely(file: &Path, text: &str) -> Result<(), String> {
    let dir = file.parent().ok_or("no folder for saves")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {}: {e}", dir.display()))?;
    let new = file.with_extension("save.new");
    std::fs::write(&new, text).map_err(|e| format!("couldn't write {}: {e}", new.display()))?;
    if file.is_file() {
        let _ = std::fs::rename(file, file.with_extension("save.bak"));
    }
    std::fs::rename(&new, file).map_err(|e| format!("couldn't save {}: {e}", file.display()))
}

/// Loads a slot's save into the game now. Returns what was skipped.
pub fn load(world: &mut World, slot: &str) -> Result<Vec<String>, String> {
    let file = world.resource::<Saves>().file(slot)?;
    let mut warnings = Vec::new();
    let mut table = match read_save(&file) {
        Ok(table) => table,
        Err(problem) => {
            // The backup, when the save itself can't be read.
            let backup = file.with_extension("save.bak");
            match read_save(&backup) {
                Ok(table) => {
                    warnings.push(format!("the save was unreadable ({problem}); loaded the one before it"));
                    table
                }
                Err(_) if !file.is_file() => return Err(format!("there's no save in slot `{slot}`")),
                Err(_) => return Err(problem),
            }
        }
    };
    let header = table.get("save").and_then(|h| h.as_table()).cloned().unwrap_or_default();
    let format = header.get("format").and_then(|f| f.as_integer()).unwrap_or(0);
    if format > FORMAT {
        return Err(format!("this save was made by a newer z3d (save format {format}; this game reads up to {FORMAT})"));
    }
    let version = header.get("game_version").and_then(|v| v.as_str()).unwrap_or_default().to_string();
    if let Some(migrate) = world.resource::<Saves>().migrate
        && version != world.resource::<Saves>().game_version
    {
        migrate(&version, &mut table);
    }

    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();

    // The game's own data.
    if let Some(resources) = table.get("resources").and_then(|r| r.as_table()) {
        for (name, text) in resources {
            let Some(text) = text.as_str() else { continue };
            if let Err(problem) = apply_resource(world, &registry, name, text) {
                warnings.push(format!("[resources] {name}: {problem}"));
            }
        }
    }

    // Scene entities that were gone.
    let removed: BTreeSet<String> = table.get("removed").and_then(|r| r.as_array()).into_iter().flatten().filter_map(|a| a.as_str().map(str::to_string)).collect();
    for address in &removed {
        if let Ok(entity) = find_entity(world, address) {
            world.despawn(entity);
        }
    }

    // Entities spawned while playing are replaced by the save's.
    let spawned: Vec<Entity> = world.query_filtered::<Entity, (With<Saved>, Without<SceneEntity>)>().iter(world).collect();
    for entity in spawned {
        world.despawn(entity);
    }
    for item in table.get("entities").and_then(|e| e.as_array()).into_iter().flatten() {
        let Some(item) = item.as_table() else { continue };
        let entity = match item.get("address").and_then(|a| a.as_str()) {
            Some(address) => match find_entity(world, address) {
                Ok(entity) => entity,
                Err(_) => {
                    warnings.push(format!("{address} isn't in the game any more"));
                    continue;
                }
            },
            None => world.spawn_empty().id(),
        };
        let label = item.get("address").and_then(|a| a.as_str()).unwrap_or("a spawned entity").to_string();
        for (name, text) in item.get("components").and_then(|c| c.as_table()).into_iter().flatten() {
            let Some(text) = text.as_str() else { continue };
            if let Err(problem) = apply_component(world, &registry, entity, name, text) {
                warnings.push(format!("{label}: {name}: {problem}"));
            }
        }
    }

    let playtime = header.get("playtime").and_then(|p| p.as_float()).unwrap_or(0.0);
    let now = world.get_resource::<Time<Virtual>>().map_or(0.0, |t| t.elapsed_secs_f64());
    let mut saves = world.resource_mut::<Saves>();
    saves.playtime_base = playtime;
    saves.playtime_since = now;
    saves.removed = removed;
    saves.label = header.get("label").and_then(|l| l.as_str()).unwrap_or_default().to_string();
    for warning in &warnings {
        warn!("Loading slot {slot}: {warning}");
    }
    Ok(warnings)
}

fn read_save(file: &Path) -> Result<toml::Table, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("couldn't read {}: {e}", file.display()))?;
    text.parse::<toml::Table>().map_err(|e| format!("{} isn't a save z3d can read: {}", file.display(), e.message()))
}

/// Builds a value from its text in a save, on top of `current` (so fields the save leaves
/// out keep their values).
fn read_value(world: &mut World, registry: &TypeRegistry, type_id: TypeId, current: Option<Box<dyn Reflect>>, text: &str) -> Result<Box<dyn PartialReflect>, String> {
    let inline = world.get_resource::<crate::scene::InlineAssets>().cloned().unwrap_or_default();
    let files = Files { files: Vec::new() };
    let value = z3d_bsn::parse_component(text).map_err(|e| e.0)?;
    // Written as its own type's fields (`Health { current: 3.0 }`): on top of the current
    // value. Otherwise (an enum's variant, a constructor) a whole new value.
    let short = registry.get(type_id).map(|r| r.type_info().type_path_table().ident().unwrap_or_default().to_string()).unwrap_or_default();
    let own_fields = matches!(&value.kind, z3d_bsn::ValueKind::Struct { .. } | z3d_bsn::ValueKind::Call { .. })
        && z3d_bsn::component_name(&value).is_some_and(|name| name.rsplit("::").next() == Some(short.as_str()));
    let mut builder = Builder::new(registry, Assets::Live(world), &inline, &files);
    match current.filter(|_| own_fields) {
        Some(mut current) => {
            builder.patch(current.as_partial_reflect_mut(), &value).map_err(|e| e.display("save", text))?;
            Ok(current.into_partial_reflect())
        }
        None => builder.build(type_id, &value).map_err(|e| e.display("save", text)),
    }
}

fn registration_for<'a>(registry: &'a TypeRegistry, name: &str) -> Result<&'a bevy::reflect::TypeRegistration, String> {
    let path = z3d_bsn::Path { segments: name.split("::").map(str::to_string).collect(), span: z3d_bsn::Span::default() };
    find_type(registry, &path).map_err(|e| e.message)?.ok_or_else(|| "the game has no such type now".to_string())
}

fn apply_component(world: &mut World, registry: &TypeRegistry, entity: Entity, name: &str, text: &str) -> Result<(), String> {
    // Names are written `Name("Player")`, and set directly.
    if name == "Name" {
        let inner = text.trim().strip_prefix("Name(").and_then(|t| t.strip_suffix(')')).map(str::trim).ok_or("a name is written Name(\"...\")")?;
        let quoted = inner.strip_prefix('"').and_then(|t| t.strip_suffix('"')).ok_or("a name is written Name(\"...\")")?;
        world.entity_mut(entity).insert(Name::new(quoted.replace("\\\"", "\"").replace("\\\\", "\\")));
        return Ok(());
    }
    let registration = registration_for(registry, name)?;
    let reflect = registration.data::<ReflectComponent>().ok_or("isn't a component")?.clone();
    let current = match reflect.reflect(world.entity(entity)) {
        Some(existing) => existing.reflect_clone().ok(),
        None => registration.data::<ReflectDefault>().map(|d| d.default()),
    };
    let value = read_value(world, registry, registration.type_id(), current, text)?;
    reflect.insert(&mut world.entity_mut(entity), value.as_ref(), registry);
    Ok(())
}

fn apply_resource(world: &mut World, registry: &TypeRegistry, name: &str, text: &str) -> Result<(), String> {
    let registration = registration_for(registry, name)?;
    let type_id = registration.type_id();
    let holder = world.resource::<Saves>().resources.iter().find(|(t, _)| *t == type_id).and_then(|(_, holder)| holder(world));
    let Some(holder) = holder else { return Err("the game doesn't save this now".into()) };
    apply_component(world, registry, holder, name, text)
}

/// Now, in UTC: `2026-11-20 16:40:12`.
fn utc_now() -> String {
    #[cfg(target_arch = "wasm32")]
    let seconds = (js_sys::Date::now() / 1000.0) as i64;
    #[cfg(not(target_arch = "wasm32"))]
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Days since 1970 to a date (Howard Hinnant's civil-from-days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_names_are_safe_file_names() {
        assert!(check_slot("1").is_ok() && check_slot("chapter-2").is_ok() && check_slot("autosave").is_ok());
        assert!(check_slot("../etc").is_err() && check_slot("").is_err() && check_slot("a b").is_err());
    }

    #[test]
    fn utc_dates() {
        let now = utc_now();
        assert_eq!(now.len(), 19, "{now}");
        assert!(now.starts_with("20"), "{now}");
    }
}
