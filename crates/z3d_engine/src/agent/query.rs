//! Running queries (see `z3d_bsn::query`) on the game.
//!
//! By default a query looks at the game's own entities: those made by scene files, or with a
//! name or tags. Bevy's internal entities (windows, observers, ...) are left out unless all
//! are asked for.

use bevy::ecs::component::ComponentId;
use bevy::ecs::reflect::ReflectComponent;
use bevy::prelude::*;
use bevy::reflect::{GetPath, PartialReflect, ReflectRef, TypeInfo, TypeRegistration, TypeRegistry};
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value as Json, json};
use z3d_bsn::query::{Compare, Query, matches_pattern};
use z3d_bsn::{Error, Path, Value, ValueKind};

use super::describe::{find_entity, shown_bsn};
pub use crate::scene::text::find_type;
use crate::{SceneEntity, Tags};

/// A query with its names looked up in the game.
enum Compiled {
    All,
    And(Box<Compiled>, Box<Compiled>),
    Or(Box<Compiled>, Box<Compiled>),
    Not(Box<Compiled>),
    Tag(String),
    Prefab(String),
    Name(String),
    In(Entity),
    Has(ComponentId),
    Variant { reflect: ReflectComponent, variant: String },
    Compare { reflect: ReflectComponent, field: String, op: Compare, value: Value, text: String },
    CompareFields { a: (ReflectComponent, String), op: Compare, b: (ReflectComponent, String), text: String, span: z3d_bsn::Span },
    /// A component the game never made: nothing has it.
    Nothing,
}

/// `z3d.query`: `{ "query": "...", "show": ["Health.current"], "all": false }` → the
/// matching entities' addresses, with the values asked for.
pub fn query(In(params): In<Option<Json>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Json::Null);
    let text = params["query"].as_str().unwrap_or("").to_string();
    let all = params["all"] == json!(true);
    let show: Vec<String> = params["show"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    let fail = |error: Error| BrpError::internal(error.display("query", &text));

    let parsed = z3d_bsn::parse_query(&text).map_err(fail)?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let compiled = compile(&parsed, &registry, world).map_err(fail)?;
    let shown: Vec<(String, ReflectComponent, String)> = show
        .iter()
        .map(|spec| {
            let (component, field) = spec.split_once('.').unwrap_or((spec, ""));
            let path = Path { segments: component.split("::").map(str::to_string).collect(), span: z3d_bsn::Span::default() };
            let registration = find_type(&registry, &path)
                .map_err(|e| BrpError::internal(format!("--show {spec}: {}", e.message)))?
                .ok_or_else(|| BrpError::internal(format!("--show {spec}: there's no component called `{component}`")))?;
            let reflect = registration.data::<ReflectComponent>().cloned().ok_or_else(|| BrpError::internal(format!("--show {spec}: `{component}` isn't a component")))?;
            Ok((spec.clone(), reflect, field.to_string()))
        })
        .collect::<Result<_, BrpError>>()?;

    // The game's own entities: made by scene files, tagged, or named and placed in the world
    // or the UI (Bevy names a few internal entities too, which have neither).
    let mut entities = world.query::<(Entity, Has<SceneEntity>, Has<Tags>, Has<Name>, Has<Transform>, Has<bevy::ui::Node>)>();
    let candidates: Vec<Entity> = entities
        .iter(world)
        .filter(|(_, scene, tags, name, transform, node)| all || *scene || *tags || (*name && (*transform || *node)))
        .map(|(e, ..)| e)
        .collect();
    let mut found = Vec::new();
    for entity in candidates {
        if matches(&compiled, world, entity).map_err(fail)? {
            found.push(entity);
        }
    }
    // Addresses, worked out once: an entity's name counts as its address only when no other
    // entity has it, so count names once rather than per result.
    let mut name_counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut names = world.query::<&Name>();
    for name in names.iter(world) {
        *name_counts.entry(name.as_str().to_string()).or_default() += 1;
    }
    let address = |world: &World, entity: Entity| -> String {
        if let Some(scene) = world.get::<SceneEntity>(entity) {
            return scene.address();
        }
        match world.get::<Name>(entity) {
            Some(name) if name_counts.get(name.as_str()) == Some(&1) => format!("name:{}", name.as_str()),
            _ => format!("entity:{entity}"),
        }
    };
    let mut found: Vec<(String, Entity)> = found.into_iter().map(|e| (address(world, e), e)).collect();
    found.sort();
    let results: Vec<Json> = found
        .into_iter()
        .map(|(address, entity)| {
            let values: serde_json::Map<String, Json> = shown
                .iter()
                .map(|(spec, reflect, field)| {
                    let value = reflect.reflect(world.entity(entity)).and_then(|component| {
                        let target = if field.is_empty() { Some(component.as_partial_reflect()) } else { field_of(component, field).ok() };
                        target.map(|v| shown_bsn(v, &registry, world))
                    });
                    (spec.clone(), value.map_or(Json::Null, Json::String))
                })
                .collect();
            json!({ "address": address, "entity": entity.to_string(), "values": values })
        })
        .collect();
    Ok(json!({ "query": text, "count": results.len(), "entities": results }))
}

fn compile(query: &Query, registry: &TypeRegistry, world: &mut World) -> Result<Compiled, Error> {
    Ok(match query {
        Query::All => Compiled::All,
        Query::And(a, b) => Compiled::And(Box::new(compile(a, registry, world)?), Box::new(compile(b, registry, world)?)),
        Query::Or(a, b) => Compiled::Or(Box::new(compile(a, registry, world)?), Box::new(compile(b, registry, world)?)),
        Query::Not(a) => Compiled::Not(Box::new(compile(a, registry, world)?)),
        Query::Tag(tag) => Compiled::Tag(tag.clone()),
        Query::Prefab(prefab) => Compiled::Prefab(prefab.clone()),
        Query::Name(name) => Compiled::Name(name.clone()),
        Query::In(address) => Compiled::In(find_entity(world, address).map_err(|e| Error::new(format!("in:{address}: {e}"), z3d_bsn::Span::default()))?),
        Query::Has(path) => match find_type(registry, path)? {
            Some(registration) => {
                let Some(id) = world.components().get_id(registration.type_id()) else { return Ok(Compiled::Nothing) };
                Compiled::Has(id)
            }
            None if path.segments.len() >= 2 => {
                // `Visibility::Hidden`: an enum component with that variant.
                let enum_path = Path { segments: path.segments[..path.segments.len() - 1].to_vec(), span: path.span };
                let registration = find_type(registry, &enum_path)?.ok_or_else(|| unknown(path, registry))?;
                let TypeInfo::Enum(info) = registration.type_info() else { return Err(unknown(path, registry)) };
                let variant = path.last().to_string();
                if info.variant(&variant).is_none() {
                    return Err(Error::new(format!("`{}` has no variant `{variant}`", info.type_path_table().short_path()), path.span)
                        .with_help(format!("its variants are {}", info.variant_names().join(", "))));
                }
                let reflect = component_reflect(registration, path)?;
                Compiled::Variant { reflect, variant }
            }
            None => return Err(unknown(path, registry)),
        },
        Query::Compare { component, field, op, value, .. } => {
            let registration = find_type(registry, component)?.ok_or_else(|| unknown(component, registry))?;
            let reflect = component_reflect(registration, component)?;
            let text = format!("{component}{}", field.iter().map(|f| format!(".{f}")).collect::<String>());
            Compiled::Compare { reflect, field: field.join("."), op: *op, value: value.clone(), text }
        }
        Query::CompareFields { component, field, op, other, other_field, span } => {
            let reflect_of = |path: &Path| -> Result<ReflectComponent, Error> {
                let registration = find_type(registry, path)?.ok_or_else(|| unknown(path, registry))?;
                component_reflect(registration, path)
            };
            let text = format!(
                "{component}{} {} {other}{}",
                field.iter().map(|f| format!(".{f}")).collect::<String>(),
                op.symbol(),
                other_field.iter().map(|f| format!(".{f}")).collect::<String>()
            );
            Compiled::CompareFields { a: (reflect_of(component)?, field.join(".")), op: *op, b: (reflect_of(other)?, other_field.join(".")), text, span: *span }
        }
    })
}

fn component_reflect(registration: &TypeRegistration, path: &Path) -> Result<ReflectComponent, Error> {
    registration.data::<ReflectComponent>().cloned().ok_or_else(|| Error::new(format!("`{path}` isn't a component"), path.span))
}

fn unknown(path: &Path, registry: &TypeRegistry) -> Error {
    let wanted = path.last().to_lowercase();
    let mut close: Vec<(usize, &str)> = registry
        .iter()
        .filter(|r| r.data::<ReflectComponent>().is_some())
        .map(|r| r.type_info().type_path_table().short_path())
        .map(|name| (super::describe::distance(&wanted, &name.to_lowercase()), name))
        .filter(|(d, _)| *d <= 2)
        .collect();
    close.sort();
    let error = Error::new(format!("there's no component called `{path}`"), path.span);
    match close.first() {
        Some((_, name)) => error.with_help(format!("did you mean `{name}`?")),
        None => error.with_help("`z3d types` lists the components the game knows"),
    }
}


fn matches(query: &Compiled, world: &World, entity: Entity) -> Result<bool, Error> {
    Ok(match query {
        Compiled::All => true,
        Compiled::Nothing => false,
        Compiled::And(a, b) => matches(a, world, entity)? && matches(b, world, entity)?,
        Compiled::Or(a, b) => matches(a, world, entity)? || matches(b, world, entity)?,
        Compiled::Not(a) => !matches(a, world, entity)?,
        Compiled::Tag(tag) => world.get::<Tags>(entity).is_some_and(|tags| tags.0.iter().any(|t| matches_pattern(tag, t))),
        Compiled::Name(name) => world.get::<Name>(entity).is_some_and(|n| matches_pattern(name, n.as_str())),
        Compiled::Prefab(wanted) => world.get::<SceneEntity>(entity).and_then(|s| s.prefab.as_deref()).is_some_and(|prefab| prefab_matches(wanted, prefab)),
        Compiled::In(ancestor) => {
            let mut current = entity;
            loop {
                match world.get::<ChildOf>(current) {
                    Some(parent) if parent.parent() == *ancestor => break true,
                    Some(parent) => current = parent.parent(),
                    None => break false,
                }
            }
        }
        Compiled::Has(id) => world.entity(entity).contains_id(*id),
        Compiled::Variant { reflect, variant } => {
            reflect.reflect(world.entity(entity)).is_some_and(|value| match value.reflect_ref() {
                ReflectRef::Enum(e) => e.variant_name() == variant,
                _ => false,
            })
        }
        Compiled::Compare { reflect, field, op, value, text } => {
            let Some(component) = reflect.reflect(world.entity(entity)) else { return Ok(false) };
            let target = if field.is_empty() {
                component.as_partial_reflect()
            } else {
                field_of(component, field).map_err(|e| Error::new(format!("`{text}`: {e}"), value.span))?
            };
            compare(target, *op, value, text)?
        }
        Compiled::CompareFields { a, op, b, text, span } => {
            let value_of = |(reflect, field): &(ReflectComponent, String)| -> Result<Option<Box<dyn PartialReflect>>, Error> {
                let Some(component) = reflect.reflect(world.entity(entity)) else { return Ok(None) };
                let found = if field.is_empty() { component.as_partial_reflect() } else { field_of(component, field).map_err(|e| Error::new(format!("`{text}`: {e}"), *span))? };
                Ok(Some(found.to_dynamic().map_err(|e| Error::new(format!("`{text}`: {e:?}"), *span))?))
            };
            let (Some(left), Some(right)) = (value_of(a)?, value_of(b)?) else { return Ok(false) };
            match (number_of(left.as_ref()), number_of(right.as_ref())) {
                (Some(x), Some(y)) => x.partial_cmp(&y).is_some_and(|ordering| match op {
                    Compare::Equal => ordering.is_eq(),
                    Compare::NotEqual => !ordering.is_eq(),
                    Compare::Less => ordering.is_lt(),
                    Compare::LessOrEqual => ordering.is_le(),
                    Compare::Greater => ordering.is_gt(),
                    Compare::GreaterOrEqual => ordering.is_ge(),
                }),
                _ => match op {
                    Compare::Equal | Compare::NotEqual => left.reflect_partial_eq(right.as_ref()).unwrap_or(false) == (*op == Compare::Equal),
                    _ => return Err(Error::new(format!("`{text}`: only numbers compare with < <= > >=; other values with == or !="), *span)),
                },
            }
        }
    })
}

/// A field of a component by its path. A component holding one value, like
/// `LinearVelocity(Vec3)`, also takes the value's own fields: `LinearVelocity.y` for
/// `LinearVelocity.0.y`.
fn field_of<'a>(component: &'a dyn Reflect, field: &str) -> Result<&'a dyn PartialReflect, String> {
    match component.reflect_path(field) {
        Ok(found) => Ok(found),
        Err(error) => {
            if let ReflectRef::TupleStruct(tuple) = component.reflect_ref()
                && tuple.field_len() == 1
                && !field.starts_with('0')
                && let Ok(found) = component.reflect_path(format!("0.{field}").as_str())
            {
                return Ok(found);
            }
            Err(error.to_string())
        }
    }
}

/// `prefab:enemy` matches `prefabs/enemy.bsn` by its whole path, its path without `.bsn`, or
/// its file name with or without `.bsn` (each may use `*`).
fn prefab_matches(wanted: &str, prefab: &str) -> bool {
    let without_extension = prefab.strip_suffix(".bsn").unwrap_or(prefab);
    let file = prefab.rsplit('/').next().unwrap_or(prefab);
    let stem = file.strip_suffix(".bsn").unwrap_or(file);
    [prefab, without_extension, file, stem].iter().any(|candidate| matches_pattern(wanted, candidate))
}

/// Compares a value in the game with one written in the query.
fn compare(target: &dyn PartialReflect, op: Compare, value: &Value, text: &str) -> Result<bool, Error> {
    use std::cmp::Ordering;
    let order = |ordering: Ordering| match op {
        Compare::Equal => ordering == Ordering::Equal,
        Compare::NotEqual => ordering != Ordering::Equal,
        Compare::Less => ordering == Ordering::Less,
        Compare::LessOrEqual => ordering != Ordering::Greater,
        Compare::Greater => ordering == Ordering::Greater,
        Compare::GreaterOrEqual => ordering != Ordering::Less,
    };
    let only_equality = |kind: &str| -> Result<bool, Error> {
        Err(Error::new(format!("{kind} can only be compared with `==` or `!=`"), value.span))
    };
    if let Some(number) = number_of(target) {
        let mut wanted = match value.kind {
            ValueKind::Integer(n) => n as f64,
            ValueKind::Float(n) => n,
            _ => return Err(Error::new(format!("`{text}` is a number; compare it with a number"), value.span)),
        };
        // An `f32` field holds the f32 nearest the number written (0.8 is 0.800000011920929),
        // so the query's number is rounded the same way: `speed == 0.8` matches.
        if target.try_downcast_ref::<f32>().is_some() {
            wanted = wanted as f32 as f64;
        }
        return Ok(number.partial_cmp(&wanted).is_some_and(order));
    }
    if let Some(flag) = target.try_downcast_ref::<bool>() {
        let ValueKind::Bool(wanted) = value.kind else {
            return Err(Error::new(format!("`{text}` is `true` or `false`"), value.span));
        };
        return if matches!(op, Compare::Equal | Compare::NotEqual) { Ok((*flag == wanted) == (op == Compare::Equal)) } else { only_equality("`true` and `false`") };
    }
    let text_value = target.try_downcast_ref::<String>().cloned().or_else(|| target.try_downcast_ref::<Name>().map(|n| n.as_str().to_string()));
    if let Some(actual) = text_value {
        let ValueKind::String(wanted) = &value.kind else {
            return Err(Error::new(format!("`{text}` is text; compare it with text in quotes"), value.span));
        };
        if matches!(op, Compare::Equal | Compare::NotEqual) && wanted.contains('*') {
            return Ok(matches_pattern(wanted, &actual) == (op == Compare::Equal));
        }
        return Ok(order(actual.as_str().cmp(wanted.as_str())));
    }
    if let ReflectRef::Enum(e) = target.reflect_ref() {
        let wanted = match &value.kind {
            ValueKind::Path(path) => path.last().to_string(),
            _ => return Err(Error::new(format!("`{text}` is one of several variants; compare it with one, such as `Kind::Variant`"), value.span)),
        };
        return if matches!(op, Compare::Equal | Compare::NotEqual) { Ok((e.variant_name() == wanted) == (op == Compare::Equal)) } else { only_equality("variants") };
    }
    Err(Error::new(
        format!("`{text}` can't be compared yet: queries compare numbers, text, `true`/`false` and enum variants"),
        value.span,
    )
    .with_help("compare one of its fields instead, such as `Transform.translation.y`"))
}

fn number_of(value: &dyn PartialReflect) -> Option<f64> {
    macro_rules! numbers {
        ($($t:ty),*) => {$(
            if let Some(n) = value.try_downcast_ref::<$t>() {
                return Some(*n as f64);
            }
        )*};
    }
    numbers!(f32, f64, u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f32_fields_equal_the_number_written() {
        let value = z3d_bsn::parse_value("0.8").unwrap();
        assert!(compare(&0.8f32, Compare::Equal, &value, "speed").unwrap());
        assert!(!compare(&0.8f32, Compare::Greater, &value, "speed").unwrap());
        assert!(compare(&0.8f64, Compare::Equal, &value, "speed").unwrap());
        assert!(!compare(&0.81f32, Compare::Equal, &value, "speed").unwrap());
    }
}
