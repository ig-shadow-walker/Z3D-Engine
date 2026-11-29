//! Turning a parsed scene file into components: names become the game's registered types,
//! values become reflected values, asset paths become handles.
//!
//! Components follow BSN's rules: `Transform { translation: ... }` and `Score(10)` change only
//! the fields they list (keeping what earlier entries or an included file set), while a
//! constructor (`Transform::from_xyz(...)`), constant or enum variant replaces the whole
//! value. Nested `Type { ... }` values change only their listed fields too.

use std::any::TypeId;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;

use bevy::asset::{LoadContext, ReflectHandle, UntypedHandle};
use bevy::ecs::world::World;
use bevy::ecs::reflect::ReflectComponent;
use bevy::prelude::*;
use bevy::reflect::array::DynamicArray;
use bevy::reflect::enums::{DynamicEnum, DynamicVariant, VariantInfo};
use bevy::reflect::list::DynamicList;
use bevy::reflect::std_traits::ReflectDefault;
use bevy::reflect::structs::DynamicStruct;
use bevy::reflect::tuple::DynamicTuple;
use bevy::reflect::tuple_struct::DynamicTupleStruct;
use bevy::reflect::{PartialReflect, ReflectMut, TypeInfo, TypeRegistration, TypeRegistry};
use z3d_bsn::{Entity as BsnEntity, Entry, Error, Path, Span, Value, ValueKind};

use super::inline::InlineAssets;
use super::SceneEntity;
use crate::Tags;
use bevy::reflect::FromReflect;
use super::known;

/// One entity, ready to spawn: its components (in the order the file gives them) and its
/// children.
pub struct BuiltEntity {
    pub components: Vec<BuiltComponent>,
    pub children: Vec<BuiltEntity>,
    /// Where the entity is written: the file (an index into `Files`), its path of names
    /// (or positions) inside that file, and its place in the text.
    source: (usize, Vec<String>, Span),
    /// The prefab file the entity includes, if any.
    prefab: Option<String>,
    /// Its address and source, filled in once the whole scene is built.
    pub scene_entity: SceneEntity,
    /// When other entities refer to this one (`#Name` values): its number among the
    /// entities referred to.
    pub reference: Option<usize>,
    /// On the root: for each `#Name` value in the scene (see [`reference_marker`]), the
    /// number of the entity it refers to, or `None` when it refers to nothing.
    pub references: Vec<Option<usize>>,
}

impl BuiltEntity {
    fn new(file: usize, path: Vec<String>, span: Span) -> Self {
        BuiltEntity {
            components: Vec::new(),
            children: Vec::new(),
            source: (file, path, span),
            prefab: None,
            scene_entity: SceneEntity::default(),
            reference: None,
            references: Vec::new(),
        }
    }

    /// The entity's name, if it has one.
    fn name(&self) -> Option<String> {
        let name = self.components.iter().find(|c| c.type_id == TypeId::of::<Name>())?;
        Name::from_reflect(name.value.as_ref()).map(|n| n.as_str().to_string())
    }
}

pub struct BuiltComponent {
    pub type_id: TypeId,
    pub reflect: ReflectComponent,
    pub value: Box<dyn PartialReflect>,
}

/// A scene file being built, and the files it includes.
pub struct Files {
    /// (path, source, parsed), for the file being built and every file it includes.
    pub files: Vec<(String, String, BsnEntity)>,
}

impl Files {
    fn get(&self, path: &str) -> Option<(usize, &BsnEntity)> {
        self.files.iter().position(|(p, ..)| p == path).map(|i| (i, &self.files[i].2))
    }
}

/// An error with the file it's in, displayed the way compilers show them.
pub struct FileError {
    pub file: usize,
    pub error: Error,
}

/// Where assets made or named by a scene go: into the scene file's asset while loading, or
/// straight into the running game for live changes. When only checking a file, nothing is
/// loaded or made (see `CheckReport`).
pub enum Assets<'a, 'ctx> {
    Loading(&'a mut LoadContext<'ctx>),
    Live(&'a mut World),
    Check(&'a mut CheckReport),
}

/// What checking a file found: the asset files it names, with the file (an index into
/// `Files`) and the place naming each; and its problems, as building goes on past each
/// component or child entity with one.
#[derive(Default)]
pub struct CheckReport {
    pub assets: Vec<(String, usize, Span)>,
    pub errors: Vec<FileError>,
}

pub struct Builder<'a, 'ctx> {
    pub registry: &'a TypeRegistry,
    pub assets: Assets<'a, 'ctx>,
    pub inline: &'a InlineAssets,
    pub files: &'a Files,
    /// Which file is being read now (an index into `files`), and the includes leading to it.
    pub stack: Vec<usize>,
    pub labels: usize,
    /// The `#Name` values met so far: the name (or path), where, and the file.
    references: Vec<(String, Span, usize)>,
    /// Each file's line starts, made the first time a place in it is needed.
    lines: Vec<OnceCell<z3d_bsn::Lines>>,
    /// Types found by name so far (a scene names the same few types again and again, and
    /// some names need a search through every registered type).
    found_types: RefCell<HashMap<String, Option<TypeId>>>,
}

type Result<T> = std::result::Result<T, Error>;

/// The stand-in for the entity the `index`th `#Name` value of a scene refers to, until the
/// scene spawns and the real entity is known.
pub fn reference_marker(index: usize) -> Entity {
    Entity::from_raw_u32(u32::MAX - 1 - index as u32).expect("below u32::MAX")
}

/// Which `#Name` value a stand-in entity is for, if it is one.
pub fn reference_index(entity: Entity) -> Option<usize> {
    let index = (u32::MAX - 1).checked_sub(entity.index_u32())?;
    (index < MAX_REFERENCES).then_some(index as usize)
}

/// How many `#Name` values one scene can have.
const MAX_REFERENCES: u32 = 1 << 20;

impl<'a, 'ctx> Builder<'a, 'ctx> {
    pub fn new(registry: &'a TypeRegistry, assets: Assets<'a, 'ctx>, inline: &'a InlineAssets, files: &'a Files) -> Self {
        Builder {
            registry,
            assets,
            inline,
            files,
            stack: Vec::new(),
            labels: 0,
            references: Vec::new(),
            lines: files.files.iter().map(|_| OnceCell::new()).collect(),
            found_types: Default::default(),
        }
    }
}

impl Builder<'_, '_> {
    fn file(&self) -> usize {
        self.stack.last().copied().unwrap_or(0)
    }

    /// A problem stops the build, except when only checking: then it's noted and the build
    /// goes on, so the rest of the file is checked too.
    fn keep_going(&mut self, result: std::result::Result<(), FileError>) -> std::result::Result<(), FileError> {
        match (&mut self.assets, result) {
            (Assets::Check(report), Err(error)) => {
                report.errors.push(error);
                Ok(())
            }
            (_, result) => result,
        }
    }

    /// Builds the root entity of the first file.
    pub fn build_root(&mut self) -> std::result::Result<BuiltEntity, FileError> {
        self.stack = vec![0];
        let root = self.files.files[0].2.clone();
        let mut built = BuiltEntity::new(0, Vec::new(), root.span);
        self.entity(&root, &[], &mut built)?;
        self.address(&mut built, String::new());
        self.resolve_references(&mut built)?;
        Ok(built)
    }

    /// Finds the entity each `#Name` value refers to, and numbers the entities referred to.
    fn resolve_references(&mut self, root: &mut BuiltEntity) -> std::result::Result<(), FileError> {
        let mut everyone = Vec::new();
        collect(root, &mut everyone);
        let root_name = root.name();
        let mut targets: Vec<String> = Vec::new();
        let mut references = Vec::new();
        for (name, span, file) in std::mem::take(&mut self.references) {
            let found: Vec<&(String, Option<String>)> = if name.contains('/') {
                let within_root = root_name.as_ref().and_then(|root| name.strip_prefix(&format!("{root}/")));
                everyone.iter().filter(|(path, _)| *path == name || within_root == Some(path.as_str())).collect()
            } else {
                everyone.iter().filter(|(_, n)| n.as_deref() == Some(name.as_str())).collect()
            };
            let problem = match found.as_slice() {
                [(path, _)] => {
                    let slot = targets.iter().position(|t| t == path).unwrap_or_else(|| {
                        targets.push(path.clone());
                        targets.len() - 1
                    });
                    references.push(Some(slot));
                    continue;
                }
                [] => format!("there's no entity `{name}` in this scene"),
                several => format!(
                    "{} entities are named `{name}`; write the path of the one meant, such as `#{}`",
                    several.len(),
                    several[0].0
                ),
            };
            references.push(None);
            self.keep_going(Err(FileError { file, error: Error::new(problem, span) }))?;
        }
        mark(root, &targets);
        root.references = references;
        return Ok(());

        fn collect(entity: &BuiltEntity, into: &mut Vec<(String, Option<String>)>) {
            into.push((entity.scene_entity.path.clone(), entity.name()));
            entity.children.iter().for_each(|child| collect(child, into));
        }
        fn mark(entity: &mut BuiltEntity, targets: &[String]) {
            entity.reference = targets.iter().position(|t| *t == entity.scene_entity.path);
            entity.children.iter_mut().for_each(|child| mark(child, targets));
        }
    }

    /// Gives `entity` and its children their addresses: the path of names from the scene's
    /// root, where an entity without a name (or sharing it with a sibling) is named by its
    /// position among its siblings, counting from 0.
    fn address(&self, entity: &mut BuiltEntity, path: String) {
        let (file, file_path, span) = &entity.source;
        let (file_name, source, _) = &self.files.files[*file];
        entity.scene_entity = SceneEntity {
            scene: self.files.files[0].0.clone(),
            path: path.clone(),
            file: file_name.clone(),
            file_path: file_path.join("/"),
            line: self.lines[*file].get_or_init(|| z3d_bsn::Lines::new(source)).location(source, span.start).line as u32,
            prefab: entity.prefab.clone(),
        };
        let names: Vec<Option<String>> = entity.children.iter().map(BuiltEntity::name).collect();
        let mut uses: HashMap<&str, usize> = HashMap::new();
        for name in names.iter().flatten() {
            *uses.entry(name.as_str()).or_default() += 1;
        }
        for (index, child) in entity.children.iter_mut().enumerate() {
            let unique = names[index].as_ref().filter(|name| uses.get(name.as_str()) == Some(&1));
            let segment = unique.cloned().unwrap_or_else(|| index.to_string());
            let child_path = if path.is_empty() { segment } else { format!("{path}/{segment}") };
            self.address(child, child_path);
        }
    }

    /// Adds `entity`'s entries to `built`, following includes. `file_path` is where
    /// `entity` is in its file (names, or positions for entities without one).
    fn entity(&mut self, entity: &BsnEntity, file_path: &[String], built: &mut BuiltEntity) -> std::result::Result<(), FileError> {
        let file = self.file();
        let fail = |error| FileError { file, error };
        // As in Bevy's scenes, an included file is the base and the entity's own entries
        // change it, wherever the include is written.
        let (includes, others): (Vec<&Entry>, Vec<&Entry>) =
            entity.entries.iter().partition(|entry| matches!(entry, Entry::Include { .. }));
        for entry in includes.into_iter().chain(others) {
            match entry {
                Entry::Name { name, .. } => {
                    set_component(built, TypeId::of::<Name>(), self.reflect_component::<Name>(), Box::new(Name::new(name.clone())));
                }
                Entry::Include { path, span } => {
                    let Some((index, included)) = self.files.get(path) else {
                        return Err(fail(Error::new(format!("couldn't read `{path}`"), *span)));
                    };
                    if self.stack.contains(&index) {
                        return Err(fail(Error::new(format!("`{path}` includes itself"), *span)
                            .with_help("a scene file can't include a file that includes it back")));
                    }
                    self.stack.push(index);
                    let included = included.clone();
                    built.prefab.get_or_insert_with(|| path.clone());
                    self.entity(&included, &[], built)?;
                    self.stack.pop();
                }
                Entry::Component(value) => {
                    let result = self.component(value, built).map_err(fail);
                    self.keep_going(result)?;
                }
                Entry::Related { relationship, entities, .. } => {
                    if relationship.last() != "Children" {
                        return Err(fail(Error::new(
                            format!("scene files can list `Children [...]`, not `{relationship} [...]` yet"),
                            relationship.span,
                        )));
                    }
                    for child in entities {
                        // Its place in this file: its name, or its position among this
                        // entity's children here.
                        let position = entity.related("Children").position(|c| std::ptr::eq(c, child)).unwrap_or(0);
                        let segment = child.name().map_or_else(|| position.to_string(), str::to_string);
                        let child_path: Vec<String> = file_path.iter().cloned().chain([segment]).collect();
                        let mut built_child = BuiltEntity::new(self.file(), child_path.clone(), child.span);
                        let result = self.entity(child, &child_path, &mut built_child);
                        self.keep_going(result)?;
                        built.children.push(built_child);
                    }
                }
            }
        }
        Ok(())
    }

    fn reflect_component<T: 'static>(&self) -> ReflectComponent {
        self.registry
            .get_type_data::<ReflectComponent>(TypeId::of::<T>())
            .cloned()
            .expect("Bevy registers its own components")
    }

    /// One component entry.
    fn component(&mut self, value: &Value, built: &mut BuiltEntity) -> Result<()> {
        enum Change {
            /// `Type { fields }` or `Type(fields)`: change the listed fields.
            Patch,
            /// `Type`: make sure the component is there.
            Ensure,
            /// A whole new value.
            Replace(Box<dyn PartialReflect>),
        }
        let (registration, change) = match &value.kind {
            ValueKind::Struct { path, .. } | ValueKind::Call { path, .. } | ValueKind::Path(path) => {
                match self.find_type(path)? {
                    Some(registration) => {
                        let change = if matches!(value.kind, ValueKind::Path(_)) { Change::Ensure } else { Change::Patch };
                        (registration, change)
                    }
                    None => {
                        // `Enum::Variant`, a constant or a constructor.
                        let (type_id, built_value) = self.standalone(value)?;
                        (self.registration(type_id, path.span)?, Change::Replace(built_value))
                    }
                }
            }
            ValueKind::Method { .. } => {
                let (type_id, built_value) = self.standalone(value)?;
                (self.registration(type_id, value.span)?, Change::Replace(built_value))
            }
            _ => {
                return Err(Error::new("expected a component", value.span)
                    .with_help("components are written like `Transform { ... }`, `Score(10)` or `Sword`"));
            }
        };
        let type_id = registration.type_id();
        let name = registration.type_info().type_path_table().short_path();
        let Some(reflect) = registration.data::<ReflectComponent>().cloned() else {
            return Err(Error::new(format!("`{name}` isn't a component"), value.span).with_help(format!(
                "only components can be listed for an entity; if `{name}` is yours, derive `Component` and add \
                 `#[reflect(Component)]`"
            )));
        };
        let existing = built.components.iter().position(|c| c.type_id == type_id);
        match change {
            Change::Replace(new_value) => set_component(built, type_id, reflect, new_value),
            Change::Ensure => {
                if existing.is_none() {
                    let default = self.default_value(registration, value.span)?;
                    set_component(built, type_id, reflect, default);
                }
            }
            Change::Patch => {
                let mut current = match existing {
                    Some(index) => built.components.remove(index).value,
                    None => self.default_value(registration, value.span)?,
                };
                if type_id == TypeId::of::<Tags>() {
                    // Tags add up: an entity keeps its prefab's tags and adds its own.
                    let mut added = self.default_value(registration, value.span)?;
                    self.patch(added.as_mut(), value)?;
                    let mut tags = Tags::from_reflect(current.as_ref()).unwrap_or_default();
                    tags.extend(Tags::from_reflect(added.as_ref()).unwrap_or_default().0);
                    current = Box::new(tags);
                } else {
                    self.patch(current.as_mut(), value)?;
                }
                match existing {
                    Some(index) => built.components.insert(index, BuiltComponent { type_id, reflect, value: current }),
                    None => built.components.push(BuiltComponent { type_id, reflect, value: current }),
                }
            }
        }
        Ok(())
    }

    fn registration(&self, type_id: TypeId, span: Span) -> Result<&TypeRegistration> {
        let registry: &TypeRegistry = self.registry;
        registry.get(type_id).ok_or_else(|| Error::new("this type isn't registered for scenes", span))
    }

    /// The type a path names, if it names one: `Transform`, or `bevy::prelude::Transform`.
    /// A short name several types share means the game's own one, else z3d's, if there is one.
    /// Errors when a short name is shared by several types.
    fn find_type(&self, path: &Path) -> Result<Option<&TypeRegistration>> {
        let key = path.segments.join("::");
        if let Some(found) = self.found_types.borrow().get(&key) {
            return Ok(found.and_then(|id| self.registry.get(id)));
        }
        let found = self.search_type(path)?;
        self.found_types.borrow_mut().insert(key, found.map(TypeRegistration::type_id));
        Ok(found)
    }

    fn search_type(&self, path: &Path) -> Result<Option<&TypeRegistration>> {
        let registry: &TypeRegistry = self.registry;
        if path.segments.len() == 1 {
            let name = &path.segments[0];
            if registry.is_ambiguous(name) {
                if let Some(ours) = z3d_type_named(registry, name) {
                    return Ok(Some(ours));
                }
                let mut paths: Vec<&str> = registry
                    .iter()
                    .filter(|r| r.type_info().type_path_table().short_path() == name)
                    .map(|r| r.type_info().type_path())
                    .collect();
                paths.sort();
                return Err(Error::new(format!("several types are called `{name}`"), path.span)
                    .with_help(format!("write the full path of the one you mean: {}", paths.join(", "))));
            }
            if let Some(found) = registry.get_with_short_type_path(name) {
                return Ok(Some(found));
            }
            return self.generic_type(name, path);
        }
        let text = path.to_string();
        Ok(registry.get_with_type_path(&text).or_else(|| {
            // `module::Type` written with a shorter module path than the full one.
            registry.iter().find(|r| {
                let full = r.type_info().type_path();
                full.ends_with(&format!("::{text}")) && !full.contains('<')
            })
        }))
    }

    /// A generic type named without its parameters, like `MeshMaterial3d` for
    /// `MeshMaterial3d<StandardMaterial>`: the only one registered, or Bevy's usual one.
    fn generic_type(&self, name: &str, path: &Path) -> Result<Option<&TypeRegistration>> {
        if name.contains('<') {
            return Ok(None);
        }
        let registry: &TypeRegistry = self.registry;
        let prefix = format!("{name}<");
        let mut candidates: Vec<&TypeRegistration> =
            registry.iter().filter(|r| r.type_info().type_path_table().short_path().starts_with(&prefix)).collect();
        candidates.sort_by_key(|r| r.type_info().type_path_table().short_path());
        match candidates.len() {
            0 => Ok(None),
            1 => Ok(Some(candidates[0])),
            _ => {
                const USUAL: [&str; 2] = ["MeshMaterial3d<StandardMaterial>", "MeshMaterial2d<ColorMaterial>"];
                if let Some(usual) = candidates.iter().find(|r| USUAL.contains(&r.type_info().type_path_table().short_path())) {
                    return Ok(Some(usual));
                }
                let names: Vec<&str> = candidates.iter().map(|r| r.type_info().type_path_table().short_path()).collect();
                Err(Error::new(format!("there are several kinds of `{name}`"), path.span)
                    .with_help(format!("write which one, such as `{}`; the choices are {}", names[0], names.join(", "))))
            }
        }
    }

    /// The default value of a type.
    fn default_value(&self, registration: &TypeRegistration, span: Span) -> Result<Box<dyn PartialReflect>> {
        if let Some(default) = registration.data::<ReflectDefault>() {
            return Ok(default.default().into_partial_reflect());
        }
        // A type with nothing in it (a marker such as Bevy's `Button`) has one value.
        match registration.type_info() {
            info @ TypeInfo::Struct(s) if s.field_len() == 0 => {
                let mut empty = DynamicStruct::default();
                empty.set_represented_type(Some(info));
                return Ok(Box::new(empty));
            }
            info @ TypeInfo::TupleStruct(s) if s.field_len() == 0 => {
                let mut empty = bevy::reflect::tuple_struct::DynamicTupleStruct::default();
                empty.set_represented_type(Some(info));
                return Ok(Box::new(empty));
            }
            _ => {}
        }
        let name = registration.type_info().type_path_table().short_path();
        Err(Error::new(format!("`{name}` has no default value, so it needs its whole value"), span).with_help(format!(
            "give every field of `{name}`, or a constructor; if `{name}` is yours, derive `Default` and add \
             `#[reflect(Default)]`"
        )))
    }

    /// A value that says its own type: an enum variant (`Visibility::Hidden`), a constant
    /// (`Vec3::ZERO`), a constructor (`Vec3::new(...)`) or a method call. Returns the type
    /// and the value.
    fn standalone(&mut self, value: &Value) -> Result<(TypeId, Box<dyn PartialReflect>)> {
        if let Some(output) = known::output_type(value) {
            let built = self.build(output, value)?;
            return Ok((output, built));
        }
        let path = match &value.kind {
            ValueKind::Struct { path, .. } | ValueKind::Call { path, .. } | ValueKind::Path(path) => path,
            ValueKind::Method { method, method_span, .. } => {
                return Err(Error::new(format!("`.{method}(...)` can't be used here"), *method_span).with_help(
                    "scene files know a few methods, such as `Transform::from_xyz(...).looking_at(...)`; write the value itself instead",
                ));
            }
            _ => return Err(Error::new("expected a component", value.span)),
        };
        if path.segments.len() >= 2 {
            let enum_path = Path { segments: path.segments[..path.segments.len() - 1].to_vec(), span: path.span };
            if let Some(registration) = self.find_type(&enum_path)?
                && matches!(registration.type_info(), TypeInfo::Enum(_))
            {
                let type_id = registration.type_id();
                return Ok((type_id, self.build(type_id, value)?));
            }
        }
        Err(self.unknown_name(path))
    }

    /// "No type called X", with the closest registered names.
    fn unknown_name(&self, path: &Path) -> Error {
        let registry: &TypeRegistry = self.registry;
        let wanted = path.last().to_lowercase();
        let mut close: Vec<(usize, &str)> = registry
            .iter()
            .map(|r| r.type_info().type_path_table().short_path())
            .filter(|name| !name.contains('<'))
            .map(|name| (distance(&wanted, &name.to_lowercase()), name))
            .filter(|(d, name)| *d <= 2.max(name.len() / 4))
            .collect();
        close.sort();
        close.dedup_by_key(|(_, name)| *name);
        let mut error = Error::new(format!("there's no component or type called `{path}`"), path.span);
        // Types older Bevy versions had under another name.
        const RENAMED: &[(&str, &str)] = &[("SceneRoot", "WorldAssetRoot"), ("DynamicSceneRoot", "DynamicWorldRoot")];
        if let Some((_, now)) = RENAMED.iter().find(|(old, _)| *old == path.last()) {
            return error.with_help(format!("in this version of Bevy it's called `{now}`"));
        }
        // 3D types, in a game built without 3D drawing.
        #[cfg(not(feature = "3d"))]
        {
            const THREE_D: &[&str] = &[
                "StandardMaterial", "PointLight", "DirectionalLight", "SpotLight", "AmbientLight", "EnvironmentMapLight",
                "DistanceFog", "NotShadowCaster", "NotShadowReceiver", "ToonShading", "LightProbe", "Skybox",
            ];
            if THREE_D.contains(&path.last()) {
                return error.with_help(
                    "it's for 3D, and this game is built without 3D drawing (`3d = false` under [render] in z3d.toml); \
                     set `3d = true` to draw 3D things",
                );
            }
        }
        if !close.is_empty() {
            let names: Vec<String> = close.iter().take(3).map(|(_, n)| format!("`{n}`")).collect();
            error = error.with_help(format!("did you mean {}?", names.join(" or ")));
        } else {
            error = error.with_help(
                "a game's own components need `#[derive(Component, Reflect)]` and `#[reflect(Component)]` to be used in scene files",
            );
        }
        error
    }

    /// Changes the fields `value` lists on `target`: `Type { a: ..., b: ... }` or `Type(x, y)`.
    pub fn patch(&mut self, target: &mut dyn PartialReflect, value: &Value) -> Result<()> {
        let info = target.get_represented_type_info().ok_or_else(|| Error::new("this value has no type", value.span))?;
        let type_name = info.type_path_table().short_path();
        match (&value.kind, target.reflect_mut()) {
            (ValueKind::Struct { path, fields }, ReflectMut::Struct(target)) => {
                self.check_type_name(path, info)?;
                for field in fields {
                    let Some(slot) = target.field_mut(&field.name) else {
                        let names: Vec<&str> = (0..target.field_len()).filter_map(|i| target.name_at(i)).collect();
                        return Err(unknown_field(&field.name, field.name_span, type_name, &names));
                    };
                    // Files named by text rather than a handle: checked like assets.
                    if let (Assets::Check(report), ValueKind::String(file)) = (&mut self.assets, &field.value.kind)
                        && FILE_FIELDS.contains(&(type_name, field.name.as_str()))
                        && !file.is_empty()
                        && !file.starts_with("preset:")
                    {
                        report.assets.push((file.clone(), self.stack.last().copied().unwrap_or(0), field.value.span));
                    }
                    self.set(slot, &field.value)?;
                }
                Ok(())
            }
            (ValueKind::Call { path, args }, ReflectMut::TupleStruct(target)) => {
                self.check_type_name(path, info)?;
                if args.len() > target.field_len() {
                    return Err(Error::new(
                        format!("`{type_name}` has {} field{}, not {}", target.field_len(), plural(target.field_len()), args.len()),
                        value.span,
                    ));
                }
                for (index, arg) in args.iter().enumerate() {
                    let slot = target.field_mut(index).expect("checked the field count");
                    self.set(slot, arg)?;
                }
                Ok(())
            }
            (ValueKind::Struct { .. }, _) => Err(Error::new(format!("`{type_name}` has no named fields"), value.span)
                .with_help(format!("write it as `{type_name}(...)` or with a constructor"))),
            (ValueKind::Call { .. }, _) => Err(Error::new(format!("`{type_name}` has no numbered fields"), value.span)
                .with_help(format!("write it as `{type_name} {{ field: value }}` or with a constructor"))),
            _ => self.set(target, value),
        }
    }

    fn check_type_name(&self, path: &Path, info: &TypeInfo) -> Result<()> {
        let table = info.type_path_table();
        let written = path.to_string();
        let matches = path.last() == table.ident().unwrap_or("")
            || written == table.short_path()
            || table.path().ends_with(&format!("::{written}"))
            || written == table.path();
        if matches {
            Ok(())
        } else {
            Err(Error::new(format!("expected `{}`, found `{written}`", table.short_path()), path.span))
        }
    }

    /// Sets `target` to `value`. A `Type { ... }` of the target's own type changes only
    /// the listed fields.
    pub fn set(&mut self, target: &mut dyn PartialReflect, value: &Value) -> Result<()> {
        let info = target.get_represented_type_info().ok_or_else(|| Error::new("this value has no type", value.span))?;
        let names_own_type = match &value.kind {
            ValueKind::Struct { path, .. } => matches!(info, TypeInfo::Struct(_)) && self.check_type_name(path, info).is_ok(),
            ValueKind::Call { path, .. } => matches!(info, TypeInfo::TupleStruct(_)) && self.check_type_name(path, info).is_ok(),
            _ => false,
        };
        if names_own_type && known::output_type(value).is_none() && self.registry.get(info.type_id()).and_then(|r| r.data::<ReflectHandle>()).is_none() {
            return self.patch(target, value);
        }
        let built = self.build(info.type_id(), value)?;
        target.try_apply(built.as_ref()).map_err(|e| Error::new(format!("this value doesn't fit here: {e}"), value.span))
    }

    /// Builds a value of type `type_id` from `value`.
    pub fn build(&mut self, type_id: TypeId, value: &Value) -> Result<Box<dyn PartialReflect>> {
        let registry: &TypeRegistry = self.registry;
        let Some(registration) = registry.get(type_id) else {
            return Err(Error::new("this field's type isn't registered for scenes", value.span));
        };
        let info = registration.type_info();
        let type_name = info.type_path_table().short_path();

        if let Some(handle) = registration.data::<ReflectHandle>() {
            let handle = handle.clone();
            let untyped = self.asset(handle.asset_type_id(), value)?;
            return Ok(handle.typed(untyped).into_partial_reflect());
        }
        if known::output_type(value) == Some(type_id) {
            return known::evaluate(self, value);
        }
        if let Some(literal) = literal(type_id, value)? {
            return Ok(literal);
        }
        if let ValueKind::EntityRef(name) = &value.kind {
            if type_id != TypeId::of::<Entity>() {
                return Err(Error::new(format!("`#{name}` is an entity, but this is a `{type_name}`"), value.span));
            }
            // A live change refers to an entity of the running game; a file's, to one of its
            // own entities, found once the whole scene is built.
            if let Assets::Live(world) = &mut self.assets {
                return live_entity(world, name).map(|e| Box::new(e) as Box<dyn PartialReflect>).map_err(|problem| Error::new(problem, value.span));
            }
            self.references.push((name.clone(), value.span, self.file()));
            return Ok(Box::new(reference_marker(self.references.len() - 1)));
        }

        match info {
            TypeInfo::Struct(struct_info) => {
                let fields = match &value.kind {
                    ValueKind::Struct { path, fields } => {
                        self.check_type_name(path, info)?;
                        fields.as_slice()
                    }
                    ValueKind::Path(path) if self.check_type_name(path, info).is_ok() => &[],
                    _ => return Err(self.expected(type_name, value)),
                };
                match registration.data::<ReflectDefault>() {
                    Some(default) => {
                        let mut built = default.default().into_partial_reflect();
                        self.patch(built.as_mut(), &Value { kind: ValueKind::Struct { path: path_of(info, value.span), fields: fields.to_vec() }, span: value.span })?;
                        Ok(built)
                    }
                    None => {
                        let mut dynamic = DynamicStruct::default();
                        dynamic.set_represented_type(Some(info));
                        for name in struct_info.field_names() {
                            let Some(field) = fields.iter().find(|f| f.name == *name) else {
                                return Err(Error::new(format!("`{type_name}` has no default value, so `{name}` is needed"), value.span));
                            };
                            let field_type = struct_info.field(name).expect("listed").type_id();
                            dynamic.insert_boxed(*name, self.build(field_type, &field.value)?);
                        }
                        if let Some(extra) = fields.iter().find(|f| struct_info.field(&f.name).is_none()) {
                            return Err(unknown_field(&extra.name, extra.name_span, type_name, struct_info.field_names()));
                        }
                        Ok(Box::new(dynamic))
                    }
                }
            }
            TypeInfo::TupleStruct(tuple_info) => {
                let args = match &value.kind {
                    ValueKind::Call { path, args } => {
                        self.check_type_name(path, info)?;
                        args.as_slice()
                    }
                    ValueKind::Path(path) if self.check_type_name(path, info).is_ok() => &[],
                    _ => return Err(self.expected(type_name, value)),
                };
                if let Some(default) = registration.data::<ReflectDefault>() {
                    let mut built = default.default().into_partial_reflect();
                    if !args.is_empty() {
                        self.patch(built.as_mut(), value)?;
                    }
                    return Ok(built);
                }
                if args.len() != tuple_info.field_len() {
                    return Err(Error::new(format!("`{type_name}` needs {} value{}", tuple_info.field_len(), plural(tuple_info.field_len())), value.span));
                }
                let mut dynamic = DynamicTupleStruct::default();
                dynamic.set_represented_type(Some(info));
                for (index, arg) in args.iter().enumerate() {
                    dynamic.insert_boxed(self.build(tuple_info.field_at(index).expect("counted").type_id(), arg)?);
                }
                Ok(Box::new(dynamic))
            }
            TypeInfo::Tuple(tuple_info) => {
                let ValueKind::Tuple(items) = &value.kind else { return Err(self.expected(type_name, value)) };
                if items.len() != tuple_info.field_len() {
                    return Err(Error::new(format!("expected {} values in `( )`, found {}", tuple_info.field_len(), items.len()), value.span));
                }
                let mut dynamic = DynamicTuple::default();
                for (index, item) in items.iter().enumerate() {
                    dynamic.insert_boxed(self.build(tuple_info.field_at(index).expect("counted").type_id(), item)?);
                }
                dynamic.set_represented_type(Some(info));
                Ok(Box::new(dynamic))
            }
            TypeInfo::List(list_info) => {
                let ValueKind::List(items) = &value.kind else { return Err(self.expected(type_name, value)) };
                let mut dynamic = DynamicList::default();
                for item in items {
                    dynamic.push_box(self.build(list_info.item_ty().id(), item)?);
                }
                dynamic.set_represented_type(Some(info));
                Ok(Box::new(dynamic))
            }
            TypeInfo::Array(array_info) => {
                let ValueKind::List(items) = &value.kind else { return Err(self.expected(type_name, value)) };
                if items.len() != array_info.capacity() {
                    return Err(Error::new(format!("expected {} values in `[ ]`, found {}", array_info.capacity(), items.len()), value.span));
                }
                let built: Vec<Box<dyn PartialReflect>> =
                    items.iter().map(|item| self.build(array_info.item_ty().id(), item)).collect::<Result<_>>()?;
                let mut dynamic = DynamicArray::new(built.into_boxed_slice());
                dynamic.set_represented_type(Some(info));
                Ok(Box::new(dynamic))
            }
            TypeInfo::Enum(enum_info) => {
                let (path, variant_value) = match &value.kind {
                    ValueKind::Path(path) | ValueKind::Call { path, .. } | ValueKind::Struct { path, .. } => (path, value),
                    _ => return Err(self.expected(type_name, value)),
                };
                // `Visibility::Hidden`, or just `Hidden` where the enum is known.
                if path.segments.len() >= 2 {
                    let enum_path = Path { segments: path.segments[..path.segments.len() - 1].to_vec(), span: path.span };
                    self.check_type_name(&enum_path, info)?;
                }
                let variant_name = path.last();
                let Some(variant) = enum_info.variant(variant_name) else {
                    let names = enum_info.variant_names();
                    let mut error = Error::new(format!("`{type_name}` has no variant `{variant_name}`"), path.span);
                    error = error.with_help(format!("its variants are {}", names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ")));
                    return Err(error);
                };
                let dynamic_variant = match (variant, &variant_value.kind) {
                    (VariantInfo::Unit(_), ValueKind::Path(_)) => DynamicVariant::Unit,
                    (VariantInfo::Tuple(tuple), ValueKind::Call { args, .. }) => {
                        if args.len() > tuple.field_len() {
                            return Err(Error::new(format!("`{variant_name}` has {} field{}", tuple.field_len(), plural(tuple.field_len())), value.span));
                        }
                        let mut fields = DynamicTuple::default();
                        for index in 0..tuple.field_len() {
                            let field_type = tuple.field_at(index).expect("counted").type_id();
                            fields.insert_boxed(match args.get(index) {
                                Some(arg) => self.build(field_type, arg)?,
                                None => self.default_of(field_type, value.span)?,
                            });
                        }
                        DynamicVariant::Tuple(fields)
                    }
                    (VariantInfo::Struct(struct_variant), ValueKind::Struct { fields, .. }) => {
                        let mut dynamic = DynamicStruct::default();
                        for name in struct_variant.field_names() {
                            let field_type = struct_variant.field(name).expect("listed").type_id();
                            dynamic.insert_boxed(*name, match fields.iter().find(|f| f.name == *name) {
                                Some(field) => self.build(field_type, &field.value)?,
                                None => self.default_of(field_type, value.span)?,
                            });
                        }
                        if let Some(extra) = fields.iter().find(|f| struct_variant.field(&f.name).is_none()) {
                            return Err(unknown_field(&extra.name, extra.name_span, variant_name, struct_variant.field_names()));
                        }
                        DynamicVariant::Struct(dynamic)
                    }
                    (VariantInfo::Unit(_), _) => return Err(Error::new(format!("`{variant_name}` takes no values"), value.span)),
                    (VariantInfo::Tuple(_), _) => return Err(Error::new(format!("`{variant_name}` is written `{variant_name}(...)`"), value.span)),
                    (VariantInfo::Struct(_), _) => {
                        return Err(Error::new(format!("`{variant_name}` is written `{variant_name} {{ field: value }}`"), value.span));
                    }
                };
                let mut dynamic = DynamicEnum::new(variant_name, dynamic_variant);
                dynamic.set_represented_type(Some(info));
                Ok(Box::new(dynamic))
            }
            TypeInfo::Opaque(_) | TypeInfo::Map(_) | TypeInfo::Set(_) => Err(Error::new(
                format!("scene files can't give a `{type_name}` value yet"),
                value.span,
            )),
        }
    }

    /// The default value of the type `type_id`.
    fn default_of(&self, type_id: TypeId, span: Span) -> Result<Box<dyn PartialReflect>> {
        let registration = self.registration(type_id, span)?;
        self.default_value(registration, span)
    }

    fn expected(&self, type_name: &str, value: &Value) -> Error {
        Error::new(format!("expected a `{type_name}` here"), value.span)
    }

    /// An asset for a field of type `Handle<A>`: a path to load, or a value to make the asset from.
    fn asset(&mut self, asset_type: TypeId, value: &Value) -> Result<UntypedHandle> {
        if let ValueKind::String(path) = &value.kind {
            // A picture's channels made into a texture: "rock_nrm_rgh.png#roughness=a".
            #[cfg(feature = "3d")]
            if asset_type == TypeId::of::<Image>() {
                let (picture, packing) = crate::render::textures::split_packed(path).map_err(|e| Error::new(e, value.span))?;
                if let Some(packing) = packing {
                    return Ok(self.packed_image(picture, packing, value.span).untyped());
                }
            }
            return Ok(match &mut self.assets {
                Assets::Loading(context) => context.load_builder().load_erased(asset_type, path.clone()),
                Assets::Live(world) => world.resource::<AssetServer>().load_builder().load_erased(asset_type, path.clone()),
                Assets::Check(report) => {
                    report.assets.push((path.clone(), self.stack.last().copied().unwrap_or(0), value.span));
                    UntypedHandle::Uuid { type_id: asset_type, uuid: bevy::asset::uuid::Uuid::nil() }
                }
            });
        }
        let Some(make) = self.inline.get(asset_type) else {
            let name = self.registry.get(asset_type).map_or("asset", |r| r.type_info().type_path_table().short_path());
            return Err(Error::new(format!("expected the path of a {name} file, in quotes"), value.span));
        };
        make(self, value)
    }

    /// A texture made from a picture's channels (see `render::textures`).
    #[cfg(feature = "3d")]
    fn packed_image(&mut self, picture: &str, packing: crate::render::textures::Packing, span: Span) -> Handle<Image> {
        use crate::render::textures;
        let source: Handle<Image> = match &mut self.assets {
            Assets::Loading(context) => context.load_builder().load(picture.to_string()),
            Assets::Live(world) => world.resource::<AssetServer>().load(picture.to_string()),
            Assets::Check(report) => {
                report.assets.push((picture.to_string(), self.stack.last().copied().unwrap_or(0), span));
                return Handle::default();
            }
        };
        let target = self.add_asset(textures::placeholder());
        textures::request_packed(source, target.clone(), packing);
        target
    }

    /// Adds an asset made from a scene value, as a part of the scene file's asset.
    pub fn add_asset<A: Asset>(&mut self, asset: A) -> Handle<A> {
        self.labels += 1;
        match &mut self.assets {
            Assets::Loading(context) => {
                context.add_labeled_asset(format!("{}{}", std::any::type_name::<A>().rsplit("::").next().unwrap_or("Asset"), self.labels), asset)
            }
            Assets::Live(world) => world.resource_mut::<bevy::asset::Assets<A>>().add(asset),
            Assets::Check(_) => Handle::default(),
        }
    }

    /// The type a value names (for building a value of a type the field doesn't fix, like a
    /// mesh's shape).
    pub fn named_type(&self, value: &Value) -> Result<Option<TypeId>> {
        let path = match &value.kind {
            ValueKind::Struct { path, .. } | ValueKind::Call { path, .. } | ValueKind::Path(path) => path,
            ValueKind::Method { .. } => return Ok(known::output_type(value)),
            _ => return Ok(None),
        };
        if let Some(output) = known::output_type(value) {
            return Ok(Some(output));
        }
        Ok(self.find_type(path)?.map(TypeRegistration::type_id))
    }
}

/// Puts a component in `built`, replacing one of the same type.
fn set_component(built: &mut BuiltEntity, type_id: TypeId, reflect: ReflectComponent, value: Box<dyn PartialReflect>) {
    match built.components.iter_mut().find(|c| c.type_id == type_id) {
        Some(existing) => existing.value = value,
        None => built.components.push(BuiltComponent { type_id, reflect, value }),
    }
}

fn path_of(info: &TypeInfo, span: Span) -> Path {
    Path { segments: vec![info.type_path_table().short_path().to_string()], span }
}

/// A number, text or `true`/`false` for a field of a plain type.
fn literal(type_id: TypeId, value: &Value) -> Result<Option<Box<dyn PartialReflect>>> {
    macro_rules! number {
        ($($t:ty),*) => {$(
            if type_id == TypeId::of::<$t>() {
                return match value.kind {
                    ValueKind::Integer(n) => <$t>::try_from(n)
                        .map(|n| Some(Box::new(n) as Box<dyn PartialReflect>))
                        .map_err(|_| Error::new(format!("{n} doesn't fit in a `{}`", stringify!($t)), value.span)),
                    ValueKind::Float(_) => Err(Error::new(format!("expected a whole number (`{}`)", stringify!($t)), value.span)),
                    _ => Err(Error::new(format!("expected a number (`{}`)", stringify!($t)), value.span)),
                };
            }
        )*};
    }
    number!(u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize);
    if type_id == TypeId::of::<f32>() || type_id == TypeId::of::<f64>() {
        let number = match value.kind {
            ValueKind::Integer(n) => n as f64,
            ValueKind::Float(n) => n,
            _ => return Err(Error::new("expected a number", value.span)),
        };
        return Ok(Some(if type_id == TypeId::of::<f32>() { Box::new(number as f32) } else { Box::new(number) }));
    }
    if type_id == TypeId::of::<bool>() {
        return match value.kind {
            ValueKind::Bool(b) => Ok(Some(Box::new(b))),
            _ => Err(Error::new("expected `true` or `false`", value.span)),
        };
    }
    if type_id == TypeId::of::<String>() {
        return match &value.kind {
            ValueKind::String(text) => Ok(Some(Box::new(text.clone()))),
            _ => Err(Error::new("expected text in quotes", value.span)),
        };
    }
    if type_id == TypeId::of::<char>() {
        return match &value.kind {
            ValueKind::String(text) if text.chars().count() == 1 => Ok(Some(Box::new(text.chars().next().unwrap_or(' ')))),
            _ => Err(Error::new("expected one character in quotes", value.span)),
        };
    }
    Ok(None)
}

fn unknown_field(name: &str, span: Span, type_name: &str, names: &[&str]) -> Error {
    let closest = names.iter().min_by_key(|candidate| distance(name, candidate));
    let mut error = Error::new(format!("`{type_name}` has no field `{name}`"), span);
    error = match closest {
        Some(closest) if distance(name, closest) <= 2.max(name.len() / 3) => error.with_help(format!("did you mean `{closest}`?")),
        _ => error.with_help(format!("its fields are {}", names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", "))),
    };
    error
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// How many single-character edits turn `a` into `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let substitute = previous + usize::from(ca != *cb);
            previous = row[j + 1];
            row[j + 1] = substitute.min(row[j] + 1).min(row[j + 1] + 1);
        }
    }
    row[b.len()]
}

/// Fields that name a file in `assets/` as text: `z3d check` checks them too.
const FILE_FIELDS: [(&str, &str); 4] = [("Sound", "file"), ("Particles", "file"), ("Animator", "file"), ("Animator", "model")];

/// Among the types called `name`, the one a short name means: the game's own (its `MenuButton`
/// over Bevy's), else z3d's (`RigidBody` is z3d's physics component, though the physics engine
/// has one too). The others are then written with their full path.
pub(crate) fn z3d_type_named<'a>(registry: &'a TypeRegistry, name: &str) -> Option<&'a TypeRegistration> {
    const LIBRARIES: [&str; 12] = ["bevy", "z3d_", "avian", "rapier", "parry", "std", "core", "alloc", "glam", "kira", "smallvec", "uuid"];
    let named: Vec<&'a TypeRegistration> = registry.iter().filter(|r| r.type_info().type_path_table().short_path() == name).collect();
    let only = |found: Vec<&'a TypeRegistration>| (found.len() == 1).then(|| found[0]);
    let games: Vec<_> = named.iter().copied().filter(|r| !LIBRARIES.iter().any(|l| r.type_info().type_path().starts_with(l))).collect();
    only(games).or_else(|| only(named.into_iter().filter(|r| r.type_info().type_path().starts_with("z3d_")).collect()))
}

/// The running game's entity a `#Name` (or `#Level/Door`) refers to: by its path in its scene,
/// or by its name, when only one entity has it.
fn live_entity(world: &mut World, name: &str) -> std::result::Result<Entity, String> {
    let mut entities = world.query::<(Entity, Option<&Name>, Option<&SceneEntity>)>();
    let found: Vec<Entity> = entities
        .iter(world)
        .filter(|(_, n, scene)| {
            if name.contains('/') {
                scene.is_some_and(|s| s.path == name || s.path.ends_with(&format!("/{name}")))
            } else {
                n.is_some_and(|n| n.as_str() == name)
            }
        })
        .map(|(e, ..)| e)
        .collect();
    match found.as_slice() {
        [entity] => Ok(*entity),
        [] => Err(format!("there's no entity `{name}` in the game")),
        several => Err(format!("{} entities are named `{name}`; write its path, such as `#Level/{name}`", several.len())),
    }
}
