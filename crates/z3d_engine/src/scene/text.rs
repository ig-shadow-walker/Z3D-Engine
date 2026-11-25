//! Entities and values as text: entities' addresses (`scenes/main.bsn#Player`, `name:Coin`,
//! `entity:12v0`), values written as BSN (as scene files write them), and finding a type by
//! its name. Used by save games and by the agent tools.

use std::any::TypeId;

use bevy::asset::ReflectHandle;
use bevy::prelude::*;
use bevy::reflect::enums::VariantType;
use bevy::reflect::{PartialReflect, ReflectRef, TypeInfo, TypeRegistration, TypeRegistry};
use z3d_bsn::{Error, Path};

use crate::SceneEntity;

/// The entity an address refers to.
pub fn find_entity(world: &mut World, address: &str) -> Result<Entity, String> {
    let address = address.trim();
    if let Some(id) = address.strip_prefix("entity:") {
        let mut entities = world.query::<Entity>();
        return entities.iter(world).find(|e| e.to_string() == id).ok_or_else(|| format!("there's no entity {id}"));
    }
    if let Some(name) = address.strip_prefix("name:") {
        return one(by_name(world, name), &format!("named `{name}`"));
    }
    let mut scene_entities = world.query::<(Entity, &SceneEntity)>();
    let found: Vec<(Entity, String)> = if address.contains('#') || address.ends_with(".bsn") {
        scene_entities.iter(world).filter(|(_, s)| s.address() == address).map(|(e, s)| (e, s.address())).collect()
    } else {
        scene_entities.iter(world).filter(|(_, s)| s.path == address).map(|(e, s)| (e, s.address())).collect()
    };
    match found.len() {
        1 => Ok(found[0].0),
        0 if !address.contains('#') => {
            // The end of a longer path: `Menu/Start` for `Ui/Menu/Start` (an entity in a
            // prefab, under the entity that includes it), when only one path ends that way.
            let suffix = format!("/{address}");
            let mut ending: Vec<(Entity, String)> =
                scene_entities.iter(world).filter(|(_, s)| s.path.ends_with(&suffix)).map(|(e, s)| (e, s.address())).collect();
            ending.sort_by(|a, b| a.1.cmp(&b.1));
            ending.dedup_by(|a, b| a.1 == b.1 && a.0 == b.0);
            match ending.len() {
                1 => return Ok(ending[0].0),
                2.. => {
                    return Err(format!(
                        "several entities' paths end with `{address}`; say which: {}",
                        ending.iter().map(|(_, a)| format!("`{a}`")).collect::<Vec<_>>().join(", ")
                    ));
                }
                0 => {}
            }
            // Not a scene path: maybe the name of an entity made by code.
            let suggestion = suggest(world, address);
            one(by_name(world, address), &format!("at `{address}`")).map_err(|e| {
                if suggestion.is_empty() {
                    format!("{e}. Addresses look like `scenes/main.bsn#Enemies/Boss`, `Enemies/Boss`, `name:Boss` or `entity:12v1`")
                } else {
                    format!("{e}{suggestion}")
                }
            })
        }
        0 => Err(format!("there's no entity at `{address}`{}", suggest(world, address))),
        _ => {
            let mut distinct: Vec<&String> = found.iter().map(|(_, a)| a).collect();
            distinct.sort();
            distinct.dedup();
            if distinct.len() > 1 {
                Err(format!(
                    "`{address}` is in several scenes; say which: {}",
                    distinct.iter().map(|a| format!("`{a}`")).collect::<Vec<_>>().join(", ")
                ))
            } else {
                // The same scene file spawned several times (from code): only their ids tell
                // them apart.
                Err(format!(
                    "{} entities are at `{address}` (the same scene file, spawned {} times); say which by id: {}, or give each its own `Name` when spawning it",
                    found.len(),
                    found.len(),
                    found.iter().map(|(e, _)| format!("`entity:{e}`")).collect::<Vec<_>>().join(", ")
                ))
            }
        }
    }
}

/// "; did you mean ..." with the scene addresses closest to `address`.
fn suggest(world: &mut World, address: &str) -> String {
    let wanted = address.rsplit(['#', '/']).next().unwrap_or(address).to_lowercase();
    let mut scene_entities = world.query::<&SceneEntity>();
    let mut close: Vec<(usize, String)> = scene_entities
        .iter(world)
        .map(|s| {
            let last = s.path.rsplit('/').next().unwrap_or(&s.path).to_lowercase();
            (distance(&wanted, &last), s.address())
        })
        .filter(|(d, _)| *d <= 2)
        .collect();
    close.sort();
    close.dedup();
    if close.is_empty() {
        String::new()
    } else {
        format!("; did you mean {}?", close.iter().take(3).map(|(_, a)| format!("`{a}`")).collect::<Vec<_>>().join(" or "))
    }
}

/// How many single-character edits turn `a` into `b`.
pub fn distance(a: &str, b: &str) -> usize {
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

fn by_name(world: &mut World, name: &str) -> Vec<Entity> {
    let mut names = world.query::<(Entity, &Name)>();
    names.iter(world).filter(|(_, n)| n.as_str() == name).map(|(e, _)| e).collect()
}

fn one(found: Vec<Entity>, what: &str) -> Result<Entity, String> {
    match found.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("there's no entity {what}")),
        many => Err(format!("{} entities are {what}; use one's address or `entity:` id", many.len())),
    }
}

/// An entity's address: its scene address, else `name:...` when its name is unique, else
/// `entity:...`.
pub fn address_of(world: &mut World, entity: Entity) -> String {
    if let Some(scene) = world.get::<SceneEntity>(entity) {
        return scene.address();
    }
    if let Some(name) = world.get::<Name>(entity).map(|n| n.as_str().to_string())
        && by_name(world, &name).len() == 1
    {
        return format!("name:{name}");
    }
    format!("entity:{entity}")
}

/// A value as BSN, the way a scene file would write it.
pub fn to_bsn(value: &dyn PartialReflect, registry: &TypeRegistry, world: &World) -> String {
    if let Some(name) = value.try_downcast_ref::<Name>() {
        return format!("Name({:?})", name.as_str());
    }
    if let Some(handle) = handle_to_bsn(value, registry, world) {
        return handle;
    }
    if let Some(entity) = value.try_downcast_ref::<Entity>() {
        return entity_to_bsn(*entity, world);
    }
    let name = || {
        value
            .get_represented_type_info()
            .map(|info| info.type_path_table().ident().unwrap_or(info.type_path_table().short_path()).to_string())
            .unwrap_or_default()
    };
    let join = |items: Vec<String>| items.join(", ");
    match value.reflect_ref() {
        ReflectRef::Struct(s) => {
            let fields: Vec<String> =
                (0..s.field_len()).map(|i| format!("{}: {}", s.name_at(i).unwrap_or("?"), to_bsn(s.field_at(i).expect("in range"), registry, world))).collect();
            if fields.is_empty() { name() } else { format!("{} {{ {} }}", name(), join(fields)) }
        }
        ReflectRef::TupleStruct(t) => {
            let fields: Vec<String> = t.iter_fields().map(|f| to_bsn(f, registry, world)).collect();
            if fields.is_empty() { name() } else { format!("{}({})", name(), join(fields)) }
        }
        ReflectRef::Tuple(t) => format!("({})", join(t.iter_fields().map(|f| to_bsn(f, registry, world)).collect())),
        ReflectRef::List(l) => format!("[{}]", join(l.iter().map(|f| to_bsn(f, registry, world)).collect())),
        ReflectRef::Array(a) => format!("[{}]", join(a.iter().map(|f| to_bsn(f, registry, world)).collect())),
        ReflectRef::Enum(e) => {
            let enum_name = name();
            let is_option = enum_name == "Option";
            let variant = if is_option { e.variant_name().to_string() } else { format!("{enum_name}::{}", e.variant_name()) };
            match e.variant_type() {
                VariantType::Unit => variant,
                VariantType::Tuple => format!("{variant}({})", join(e.iter_fields().map(|f| to_bsn(f.value(), registry, world)).collect())),
                VariantType::Struct => format!(
                    "{variant} {{ {} }}",
                    join(e.iter_fields().map(|f| format!("{}: {}", f.name().unwrap_or("?"), to_bsn(f.value(), registry, world))).collect())
                ),
            }
        }
        ReflectRef::Map(_) | ReflectRef::Set(_) => "/* a map or set */".to_string(),
        ReflectRef::Opaque(opaque) => opaque_to_bsn(opaque),
        #[allow(unreachable_patterns)]
        _ => "/* ? */".to_string(),
    }
}

fn opaque_to_bsn(value: &dyn PartialReflect) -> String {
    macro_rules! numbers {
        ($($t:ty),*) => {$(
            if let Some(n) = value.try_downcast_ref::<$t>() {
                return n.to_string();
            }
        )*};
    }
    numbers!(u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize, bool);
    if let Some(n) = value.try_downcast_ref::<f32>() {
        return float(f64::from(*n), format!("{n}"));
    }
    if let Some(n) = value.try_downcast_ref::<f64>() {
        return float(*n, format!("{n}"));
    }
    if let Some(text) = value.try_downcast_ref::<String>() {
        return format!("{text:?}");
    }
    if let Some(text) = value.try_downcast_ref::<std::borrow::Cow<'static, str>>() {
        return format!("{:?}", text.as_ref());
    }
    if let Some(entity) = value.try_downcast_ref::<Entity>() {
        return format!("/* entity {entity} */");
    }
    format!("/* {} */", value.reflect_short_type_path())
}

/// An entity as BSN: `#Path` from its scene's root (as scene files refer to entities), or
/// `#Name`, or a note with its id.
fn entity_to_bsn(entity: Entity, world: &World) -> String {
    let Ok(found) = world.get_entity(entity) else { return format!("/* entity {entity}, gone */") };
    let name = found.get::<Name>().map(|n| n.as_str().to_string());
    match (found.get::<SceneEntity>(), name) {
        (Some(scene), _) if !scene.path.is_empty() => format!("#{}", scene.path),
        (_, Some(name)) if !name.contains([' ', '/']) => format!("#{name}"),
        _ => format!("/* entity {entity} */"),
    }
}

/// An asset handle as BSN: its path in quotes when the asset came from a file, otherwise
/// a note saying where it was made.
fn handle_to_bsn(value: &dyn PartialReflect, registry: &TypeRegistry, world: &World) -> Option<String> {
    let type_id = value.get_represented_type_info().map(TypeInfo::type_id).unwrap_or(TypeId::of::<()>());
    let handle = registry.get_type_data::<ReflectHandle>(type_id)?;
    let untyped = handle.downcast_handle_untyped(value.try_as_reflect()?.as_any())?;
    Some(match world.resource::<AssetServer>().get_path(untyped.id()) {
        Some(path) if path.label().is_none() => format!("{:?}", path.to_string()),
        Some(path) => format!("/* made in {} */", path.path().display()),
        None => "/* made in code */".to_string(),
    })
}

/// A float written so BSN reads it as one (`1.0`, not `1`).
fn float(n: f64, shortest: String) -> String {
    if n.is_finite() && !shortest.contains(['.', 'e', 'E']) { format!("{shortest}.0") } else { shortest }
}

/// The component type a path names: by short name (one of several generic versions picks
/// Bevy's usual one, as in scene files), or by full path.
pub fn find_type<'a>(registry: &'a TypeRegistry, path: &Path) -> Result<Option<&'a TypeRegistration>, Error> {
    let text = path.to_string();
    if path.segments.len() > 1 {
        return Ok(registry.get_with_type_path(&text).or_else(|| registry.iter().find(|r| r.type_info().type_path().ends_with(&format!("::{text}")))));
    }
    if registry.is_ambiguous(&text) {
        if let Some(ours) = crate::scene::build::z3d_type_named(registry, &text) {
            return Ok(Some(ours));
        }
        let mut paths: Vec<&str> = registry
            .iter()
            .filter(|r| r.type_info().type_path_table().short_path() == text)
            .map(|r| r.type_info().type_path())
            .collect();
        paths.sort();
        return Err(Error::new(format!("several types are called `{text}`"), path.span)
            .with_help(format!("write the full path of the one you mean: {}", paths.join(", "))));
    }
    if let Some(found) = registry.get_with_short_type_path(&text) {
        return Ok(Some(found));
    }
    let prefix = format!("{text}<");
    let generic: Vec<&TypeRegistration> = registry.iter().filter(|r| r.type_info().type_path_table().short_path().starts_with(&prefix)).collect();
    Ok(match generic.len() {
        1 => Some(generic[0]),
        _ => generic.into_iter().find(|r| ["MeshMaterial3d<StandardMaterial>", "MeshMaterial2d<ColorMaterial>"].contains(&r.type_info().type_path_table().short_path())),
    })
}
