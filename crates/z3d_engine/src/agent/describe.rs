//! Finding entities by address and describing them; listing the game's component types.
//!
//! Addresses, in the order they're tried:
//! - `scenes/main.bsn#Enemies/Boss`: an entity a scene file made (see [`SceneEntity`]);
//! - `Enemies/Boss`: the same, when only one spawned scene has that path;
//! - `name:Boss`: the one entity named `Boss`, wherever it came from;
//! - `entity:12v1`: an entity by Bevy's id, which changes between runs.
//!
//! Values are shown in BSN, as scene files write them, so they can be copied into one.


use bevy::ecs::reflect::ReflectComponent;
use bevy::prelude::*;
use bevy::reflect::serde::TypedReflectSerializer;
use bevy::reflect::{PartialReflect, TypeInfo, TypeRegistry};
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::SceneEntity;
pub use crate::scene::text::{address_of, distance, find_entity, to_bsn};







/// A heightfield collider with more samples than this is summed up in descriptions instead of
/// shown whole: terrain has a million or more, which would make a description megabytes long.
const HEIGHTS_SHOWN: usize = 64;

/// A value in BSN as descriptions show it: as [`to_bsn`] writes it, except a big heightfield
/// collider, whose heights and holes are summed up (how many, their range and a checksum, so
/// two snapshots still differ when the ground does).
pub fn shown_bsn(value: &dyn PartialReflect, registry: &TypeRegistry, world: &World) -> String {
    match value.try_downcast_ref::<z3d_physics::Collider>().and_then(heightfield_summary) {
        Some((bsn, _)) => bsn,
        None => to_bsn(value, registry, world),
    }
}

/// A big heightfield collider summed up, in BSN and as JSON. `None` for other values.
fn heightfield_summary(collider: &z3d_physics::Collider) -> Option<(String, Value)> {
    let z3d_physics::Collider::Heightfield { heights, columns, rows, scale, holes } = collider else { return None };
    if heights.len() <= HEIGHTS_SHOWN {
        return None;
    }
    let (low, high) = heights.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), h| (low.min(*h), high.max(*h)));
    // FNV-1a over the heights' bits and the holes.
    let mut checksum: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in heights.iter().flat_map(|h| h.to_bits().to_le_bytes()).chain(holes.iter().map(|&hole| u8::from(hole))) {
        checksum = (checksum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    let holed = holes.iter().filter(|&&hole| hole).count();
    let holes_bsn = if holes.is_empty() { "[]".to_string() } else { format!("[{holed} holes in {} samples]", holes.len()) };
    let bsn = format!(
        "Collider::Heightfield {{ heights: [{} heights from {low:?} to {high:?}, checksum {checksum:016x}], columns: {columns}, rows: {rows}, \
         scale: Vec3 {{ x: {:?}, y: {:?}, z: {:?} }}, holes: {holes_bsn} }}",
        heights.len(),
        scale.x,
        scale.y,
        scale.z
    );
    let json_value = json!({ "Heightfield": {
        "heights": { "count": heights.len(), "min": low, "max": high, "checksum": format!("{checksum:016x}") },
        "columns": columns,
        "rows": rows,
        "scale": [scale.x, scale.y, scale.z],
        "holes": { "count": holed, "samples": holes.len() },
    }});
    Some((bsn, json_value))
}

/// Components z3d keeps for itself, left out of descriptions.
fn is_internal(type_path: &str) -> bool {
    type_path.starts_with("z3d_engine::scene::reload::FromSceneFile")
}

/// The physics engine's own components: z3d's physics components (`RigidBody`, `Collider`,
/// ...) are the ones to read and change, and z3d keeps the engine's in step with them. Left
/// out of descriptions unless all are asked for.
fn is_physics_engine(type_path: &str) -> bool {
    const ENGINES: [&str; 5] = ["avian3d::", "avian2d::", "bevy_rapier3d::", "bevy_rapier2d::", "bevy_transform_interpolation::"];
    ENGINES.iter().any(|engine| type_path.starts_with(engine))
}

/// Components Bevy works out by itself every frame, or that a description shows another way
/// (the name, parent, children and where it's written): left out unless all are asked for.
const COMPUTED: [&str; 16] = [
    // Text layout: glyph places in the font atlas, which depend on the order fonts and
    // glyphs happened to load in, not on the game.
    "TextLayoutInfo",
    "ComputedTextBlock",
    "GlobalTransform",
    "InheritedVisibility",
    "ViewVisibility",
    "TransformTreeChanged",
    "VisibilityClass",
    "Aabb",
    "ChildOf",
    "Children",
    "Name",
    "SceneEntity",
    "Frustum",
    "VisibleEntities",
    "CameraMainTextureUsages",
    "CameraRenderGraph",
];

/// `z3d.describe`: `{ "address": "..." }` → the entity's components (in BSN and as JSON),
/// where it's written, its tags, prefab, parent and children.
pub fn describe(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let address = params.as_ref().and_then(|p| p["address"].as_str()).ok_or_else(|| BrpError::internal("give an `address`"))?;
    let all = params.as_ref().is_some_and(|p| p["all"] == json!(true));
    let entity = find_entity(world, address).map_err(BrpError::internal)?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();

    let mut components = Vec::new();
    let mut engine_components = 0;
    let archetype_components: Vec<_> = world.entity(entity).archetype().iter_components().collect();
    for component_id in archetype_components {
        let Some(type_id) = world.components().get_info(component_id).and_then(|info| info.type_id()) else { continue };
        let Some(registration) = registry.get(type_id) else { continue };
        let type_path = registration.type_info().type_path();
        if is_internal(type_path) || (!all && COMPUTED.contains(&registration.type_info().type_path_table().short_path())) {
            continue;
        }
        if !all && is_physics_engine(type_path) {
            engine_components += 1;
            continue;
        }
        let Some(reflect) = registration.data::<ReflectComponent>() else { continue };
        let Some(value) = reflect.reflect(world.entity(entity)) else { continue };
        let summary = value.downcast_ref::<z3d_physics::Collider>().and_then(heightfield_summary);
        let (bsn, json_value) = summary.unwrap_or_else(|| {
            let bsn = to_bsn(value.as_partial_reflect(), &registry, world);
            (bsn, serde_json::to_value(TypedReflectSerializer::new(value.as_partial_reflect(), &registry)).unwrap_or(Value::Null))
        });
        components.push(json!({
            "type": registration.type_info().type_path_table().short_path(),
            "type_path": type_path,
            "bsn": bsn,
            "value": json_value,
        }));
    }
    components.sort_by(|a, b| a["type"].as_str().cmp(&b["type"].as_str()));

    let children: Vec<Entity> = world.get::<Children>(entity).map(|c| c.iter().collect()).unwrap_or_default();
    let parent = world.get::<ChildOf>(entity).map(ChildOf::parent);
    let scene = world.get::<SceneEntity>(entity).cloned();
    let tags = world.get::<crate::Tags>(entity).map(|t| t.0.clone()).unwrap_or_default();
    let name = world.get::<Name>(entity).map(|n| n.as_str().to_string());
    Ok(json!({
        "address": address_of(world, entity),
        "entity": entity.to_string(),
        "name": name,
        "written_in": scene.as_ref().map(|s| json!({ "file": format!("assets/{}", s.file), "path": s.file_path, "line": s.line })),
        "prefab": scene.as_ref().and_then(|s| s.prefab.clone()),
        "tags": tags,
        "parent": parent.map(|p| address_of(world, p)),
        "children": children.into_iter().map(|c| address_of(world, c)).collect::<Vec<_>>(),
        "components": components,
        "physics_engine_components": engine_components,
    }))
}

/// `z3d.types`: `{ "filter": "light" }` (optional) → every component type scene files and
/// queries can use, with its fields and their types.
pub fn types(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let filter = params.as_ref().and_then(|p| p["filter"].as_str()).map(str::to_lowercase);
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut found: Vec<Value> = registry
        .iter()
        .filter(|r| r.data::<ReflectComponent>().is_some())
        .filter(|r| !is_internal(r.type_info().type_path()))
        .filter(|r| {
            filter.as_ref().is_none_or(|f| r.type_info().type_path().to_lowercase().contains(f.as_str()))
        })
        .map(|r| {
            let info = r.type_info();
            let fields: Vec<Value> = match info {
                TypeInfo::Struct(s) => s.iter().map(|f| json!({ "name": f.name(), "type": short(f.type_path()) })).collect(),
                TypeInfo::TupleStruct(s) => s.iter().map(|f| json!({ "name": f.index().to_string(), "type": short(f.type_path()) })).collect(),
                _ => Vec::new(),
            };
            // Each variant as it's written: `Cylinder { radius: f32, half_height: f32 }`,
            // `Custom(Color)`, `Hidden`.
            let variants: Vec<String> = match info {
                TypeInfo::Enum(e) => e
                    .iter()
                    .map(|variant| match variant {
                        bevy::reflect::enums::VariantInfo::Struct(v) => format!(
                            "{} {{ {} }}",
                            v.name(),
                            v.iter().map(|f| format!("{}: {}", f.name(), short(f.type_path()))).collect::<Vec<_>>().join(", ")
                        ),
                        bevy::reflect::enums::VariantInfo::Tuple(v) => {
                            format!("{}({})", v.name(), v.iter().map(|f| short(f.type_path())).collect::<Vec<_>>().join(", "))
                        }
                        bevy::reflect::enums::VariantInfo::Unit(v) => v.name().to_string(),
                    })
                    .collect(),
                _ => Vec::new(),
            };
            json!({
                "type": info.type_path_table().short_path(),
                "type_path": info.type_path(),
                "kind": match info { TypeInfo::Struct(_) => "struct", TypeInfo::TupleStruct(_) => "tuple struct", TypeInfo::Enum(_) => "enum", _ => "value" },
                "fields": fields,
                "variants": variants,
                "has_default": r.data::<bevy::reflect::std_traits::ReflectDefault>().is_some(),
            })
        })
        .collect();
    found.sort_by(|a, b| a["type"].as_str().cmp(&b["type"].as_str()));
    Ok(json!({ "types": found }))
}

/// `bevy_math::Vec3` → `Vec3`; generic parameters shortened too.
fn short(type_path: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in type_path.chars() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            word.push(c);
        } else {
            out.push_str(word.rsplit("::").next().unwrap_or(&word));
            word.clear();
            out.push(c);
        }
    }
    out.push_str(word.rsplit("::").next().unwrap_or(&word));
    out
}






/// `z3d.snapshot`: every game entity's components (as in `z3d.describe`, without what Bevy
/// works out itself), by address: for comparing two runs of the game.
pub fn snapshot(In(_): In<Option<Value>>, world: &mut World) -> BrpResult {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut scope = world.query::<(Entity, Has<SceneEntity>, Has<crate::Tags>, Has<Name>, Has<Transform>, Has<bevy::ui::Node>)>();
    let entities: Vec<Entity> =
        scope.iter(world).filter(|(_, scene, tags, name, transform, node)| *scene || *tags || (*name && (*transform || *node))).map(|(e, ..)| e).collect();
    // Each entity under a key that's the same in every run: its address, or its name. Entities
    // sharing one (a scene file spawned several times from code) are told apart by what
    // they hold, so two runs that end with the same set of them match, whatever their ids.
    let mut keyed: Vec<(String, serde_json::Map<String, Value>)> = Vec::new();
    for entity in entities {
        let mut components = serde_json::Map::new();
        let ids: Vec<_> = world.entity(entity).archetype().iter_components().collect();
        for id in ids {
            let Some(type_id) = world.components().get_info(id).and_then(|info| info.type_id()) else { continue };
            let Some(registration) = registry.get(type_id) else { continue };
            let short = registration.type_info().type_path_table().short_path();
            if is_internal(registration.type_info().type_path()) || is_physics_engine(registration.type_info().type_path()) || COMPUTED.contains(&short) {
                continue;
            }
            let Some(reflect) = registration.data::<ReflectComponent>() else { continue };
            if let Some(value) = reflect.reflect(world.entity(entity)) {
                components.insert(short.to_string(), Value::String(shown_bsn(value.as_partial_reflect(), &registry, world)));
            }
        }
        let key = match (world.get::<SceneEntity>(entity), world.get::<Name>(entity)) {
            (Some(scene), _) => scene.address(),
            (None, Some(name)) => format!("name:{name}"),
            (None, None) => address_of(world, entity),
        };
        keyed.push((key, components));
    }
    keyed.sort_by(|(a, ca), (b, cb)| a.cmp(b).then_with(|| Value::Object(ca.clone()).to_string().cmp(&Value::Object(cb.clone()).to_string())));
    let mut snapshot = serde_json::Map::new();
    for (i, (key, components)) in keyed.iter().enumerate() {
        let shared = keyed.iter().filter(|(k, _)| k == key).count();
        let key = if shared > 1 {
            let nth = keyed[..i].iter().filter(|(k, _)| k == key).count();
            format!("{key} [{} of {shared}]", nth + 1)
        } else {
            key.clone()
        };
        snapshot.insert(key, Value::Object(components.clone()));
    }
    Ok(json!({ "entities": snapshot }))
}
