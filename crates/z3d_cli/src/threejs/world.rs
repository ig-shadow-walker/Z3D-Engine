//! z3d's queries, `describe` and playtest snapshots for three.js games: the game's bridge
//! sends its world as plain data (every entity's address, name, tags and components, see
//! templates/threejs/src/z3d/world.ts), and this runs z3d's query language over it, so
//! queries mean the same in both kinds of game.

use serde_json::{Map, Value, json};
use z3d_bsn::query::{Compare, Query, matches_pattern};
use z3d_bsn::{ValueKind, parse_query};

/// One entity as the bridge sends it.
pub struct Entity<'a> {
    pub id: &'a str,
    pub address: &'a str,
    pub name: Option<&'a str>,
    pub tags: Vec<&'a str>,
    pub components: &'a Map<String, Value>,
    pub raw: &'a Value,
}

pub fn entities(world: &Value) -> Vec<Entity<'_>> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    world
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| Entity {
            id: e["id"].as_str().unwrap_or("?"),
            address: e["address"].as_str().unwrap_or("?"),
            name: e["name"].as_str(),
            tags: e["tags"].as_array().into_iter().flatten().filter_map(Value::as_str).collect(),
            components: e["components"].as_object().unwrap_or_else(|| EMPTY.get_or_init(Map::new)),
            raw: e,
        })
        .collect()
}

/// A value written as an enum variant with fields, as physics components are
/// (`{ "Sphere": { "radius": 0.5 } }` for `Collider::Sphere { radius: 0.5 }`): its name and fields.
fn variant(value: &Value) -> Option<(&str, &Value)> {
    let map = value.as_object()?;
    if map.len() != 1 {
        return None;
    }
    let (name, fields) = map.iter().next()?;
    (name.starts_with(|c: char| c.is_ascii_uppercase()) && fields.is_object()).then_some((name.as_str(), fields))
}

/// A field of a component: `["translation", "y"]` of `Transform`. As in Z3D's queries, a
/// variant's fields are reached without naming it (`Collider.radius`), and `.0` is the one
/// value of a component that wraps one (`LinearVelocity.0.y`, `Mass.0`).
fn field<'a>(entity: &'a Entity, component: &str, path: &[String]) -> Option<&'a Value> {
    let mut at = entity.components.get(component)?;
    for part in path {
        at = match at {
            Value::Object(map) => match map.get(part) {
                Some(found) => found,
                None => match variant(at) {
                    Some((_, fields)) => fields.get(part)?,
                    None if part == "0" => at,
                    None => return None,
                },
            },
            Value::Array(list) => list.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(at)
}

/// A value written in a query, as JSON to compare with: numbers, text, true or false, and enum
/// variants (`Phase::Over`) as their last name.
fn literal(value: &z3d_bsn::Value) -> Result<Value, String> {
    Ok(match &value.kind {
        ValueKind::Bool(b) => json!(b),
        ValueKind::Integer(i) => json!(*i as f64),
        ValueKind::Float(f) => json!(f),
        ValueKind::String(s) => json!(s),
        ValueKind::Path(path) => json!(path.last()),
        _ => return Err("three.js games' queries compare with numbers, text, true, false or a name".into()),
    })
}

fn compare(a: &Value, op: Compare, b: &Value) -> bool {
    if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64()) {
        return match op {
            Compare::Equal => (x - y).abs() <= 1e-6 * x.abs().max(y.abs()).max(1.0),
            Compare::NotEqual => (x - y).abs() > 1e-6 * x.abs().max(y.abs()).max(1.0),
            Compare::Less => x < y,
            Compare::LessOrEqual => x <= y,
            Compare::Greater => x > y,
            Compare::GreaterOrEqual => x >= y,
        };
    }
    match op {
        Compare::Equal => a == b,
        Compare::NotEqual => a != b,
        _ => match (a.as_str(), b.as_str()) {
            (Some(x), Some(y)) => match op {
                Compare::Less => x < y,
                Compare::LessOrEqual => x <= y,
                Compare::Greater => x > y,
                _ => x >= y,
            },
            _ => false,
        },
    }
}

/// The entity `address` names: exactly, by the end of its address, or `name:Boss`.
pub fn resolve<'a>(all: &'a [Entity<'a>], address: &str) -> Option<&'a Entity<'a>> {
    if let Some(name) = address.strip_prefix("name:") {
        return all.iter().find(|e| e.name == Some(name));
    }
    if let Some(found) = all.iter().find(|e| e.address == address) {
        return Some(found);
    }
    let ends: Vec<&Entity> = all.iter().filter(|e| e.address.ends_with(&format!("/{address}"))).collect();
    if ends.len() == 1 { Some(ends[0]) } else { None }
}

fn matches(query: &Query, entity: &Entity, all: &[Entity]) -> Result<bool, String> {
    Ok(match query {
        Query::All => true,
        Query::And(a, b) => matches(a, entity, all)? && matches(b, entity, all)?,
        Query::Or(a, b) => matches(a, entity, all)? || matches(b, entity, all)?,
        Query::Not(q) => !matches(q, entity, all)?,
        Query::Tag(tag) => entity.tags.contains(&tag.as_str()),
        Query::Prefab(_) => false,
        Query::Name(pattern) => entity.name.is_some_and(|name| matches_pattern(pattern, name)),
        Query::In(address) => match resolve(all, address) {
            Some(parent) => entity.address.starts_with(&format!("{}/", parent.address)),
            None => false,
        },
        Query::Has(path) => match path.segments.as_slice() {
            [component] => entity.components.contains_key(component),
            [component, name] => entity.components.get(component).is_some_and(|value| value.as_str() == Some(name.as_str()) || variant(value).is_some_and(|(found, _)| found == name)),
            _ => false,
        },
        Query::Compare { component, field: path, op, value, .. } => match field(entity, component.last(), path) {
            Some(found) => compare(found, *op, &literal(value)?),
            None => false,
        },
        Query::CompareFields { component, field: path, op, other, other_field, .. } => {
            match (field(entity, component.last(), path), field(entity, other.last(), other_field)) {
                (Some(a), Some(b)) => compare(a, *op, b),
                _ => false,
            }
        }
    })
}

/// A value as z3d shows it: numbers with a decimal point, text in quotes, objects as
/// `{ x: 1.0, y: 2.0 }`.
pub fn show(value: &Value) -> String {
    match value {
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0);
            if f.fract() == 0.0 && f.abs() < 1e15 { format!("{f:.1}") } else { format!("{f}") }
        }
        Value::String(s) => format!("{s:?}"),
        Value::Bool(b) => b.to_string(),
        Value::Null => "none".into(),
        Value::Array(list) => format!("[{}]", list.iter().map(show).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => {
            if map.is_empty() {
                return "{}".into();
            }
            format!("{{ {} }}", map.iter().map(|(k, v)| format!("{k}: {}", show(v))).collect::<Vec<_>>().join(", "))
        }
    }
}

/// A component as one line: `Transform { translation: { x: 1.0, ... } }`, `Visibility::Hidden`,
/// `Collider::Sphere { radius: 0.5 }`, or `Mass(2.0)`.
fn component_text(name: &str, value: &Value) -> String {
    match value {
        Value::String(variant) => format!("{name}::{variant}"),
        Value::Object(map) if map.is_empty() => name.to_string(),
        Value::Object(map) if map.len() == 1 && map.contains_key("0") => format!("{name}({})", show(&map["0"])),
        other => match variant(other) {
            Some((found, fields)) if fields.as_object().is_some_and(Map::is_empty) => format!("{name}::{found}"),
            Some((found, fields)) => format!("{name}::{found} {}", show(fields)),
            None => format!("{name} {}", show(other)),
        },
    }
}

/// `z3d.query`'s answer, from the world.
pub fn query(world: &Value, text: &str, show_fields: &[String]) -> Result<Value, String> {
    let parsed = parse_query(text).map_err(|e| e.display("query", text))?;
    let all = entities(world);
    let mut results = Vec::new();
    for entity in &all {
        if !matches(&parsed, entity, &all)? {
            continue;
        }
        let mut values = Map::new();
        for spec in show_fields {
            let mut parts = spec.split('.');
            let component = parts.next().unwrap_or("");
            let path: Vec<String> = parts.map(str::to_string).collect();
            let shown = match field(entity, component, &path) {
                Some(value) if path.is_empty() => component_text(component, value),
                Some(value) => show(value),
                None => "(none)".into(),
            };
            values.insert(spec.clone(), json!(shown));
        }
        results.push(json!({ "address": entity.address, "entity": entity.id, "values": values }));
    }
    Ok(json!({ "query": text, "count": results.len(), "entities": results }))
}

/// `z3d.describe`'s answer, from the world.
pub fn describe(world: &Value, address: &str) -> Result<Value, String> {
    let all = entities(world);
    let entity = resolve(&all, address).ok_or_else(|| {
        let names: Vec<&str> = all.iter().map(|e| e.address).take(30).collect();
        format!("nothing is at `{address}`. Entities: {}", names.join(", "))
    })?;
    let components: Vec<Value> = entity.components.iter().map(|(name, value)| json!({ "name": name, "bsn": component_text(name, value) })).collect();
    Ok(json!({
        "address": entity.address,
        "entity": entity.id,
        "tags": entity.tags,
        "parent": entity.raw["parent"],
        "children": entity.raw["children"],
        "components": components,
    }))
}

/// `z3d.snapshot`'s answer (for `z3d playtest --twice`), from the world: every entity's
/// components by address.
pub fn snapshot(world: &Value) -> Value {
    let mut out = Map::new();
    for entity in entities(world) {
        let components: Map<String, Value> = entity.components.iter().map(|(name, value)| (name.clone(), json!(component_text(name, value)))).collect();
        out.insert(entity.address.to_string(), Value::Object(components));
    }
    json!({ "entities": out })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> Value {
        json!([
            { "id": "1", "address": "Arena", "name": "Arena", "tags": [], "parent": null, "children": ["Arena/Player"], "components": { "Transform": { "translation": { "x": 0.0, "y": 0.0, "z": 0.0 } }, "Group": {} } },
            { "id": "2", "address": "Arena/Player", "name": "Player", "tags": ["hero"], "parent": "Arena", "children": [], "components": {
                "Transform": { "translation": { "x": 1.0, "y": 2.5, "z": 0.0 } }, "Visibility": "Visible", "Health": { "current": 2, "max": 3 } } },
            { "id": "state:Game", "address": "Game", "name": "Game", "tags": [], "parent": null, "children": [], "components": { "Game": { "phase": "Over", "score": 7 } } },
            { "id": "element:Score", "address": "Score", "name": "Score", "tags": [], "parent": null, "children": [], "components": { "Text": { "0": "Score: 7" } } }
        ])
    }

    fn count(q: &str) -> u64 {
        query(&world(), q, &[]).unwrap()["count"].as_u64().unwrap()
    }

    #[test]
    fn queries_mean_the_same_as_in_z3d_games() {
        assert_eq!(count("Health"), 1);
        assert_eq!(count("name:Player && Transform.translation.y > 2.0"), 1);
        assert_eq!(count("Health.current < Health.max"), 1);
        assert_eq!(count("tag:hero && Visibility::Visible"), 1);
        assert_eq!(count("in:Arena"), 1);
        assert_eq!(count("Game.phase == \"Over\" && Game.score >= 7"), 1);
        assert_eq!(count("Game.phase == Phase::Over"), 1);
        assert_eq!(count("Text.0 == \"Score: 7\""), 1);
        assert_eq!(count("!Health && Transform"), 1);
        assert_eq!(count("name:Pla*"), 1);
        assert_eq!(count(""), 4);
        let shown = query(&world(), "Health", &["Health.current".into(), "Transform".into()]).unwrap();
        assert_eq!(shown["entities"][0]["values"]["Health.current"], "2.0");
        assert!(shown["entities"][0]["values"]["Transform"].as_str().unwrap().starts_with("Transform { translation"));
        assert_eq!(describe(&world(), "Player").unwrap()["address"], "Arena/Player");
        assert!(describe(&world(), "Nobody").is_err());
        assert_eq!(snapshot(&world())["entities"]["Game"]["Game"], "Game { phase: \"Over\", score: 7.0 }");
    }

    #[test]
    fn physics_components_read_as_in_z3d_games() {
        let world = json!([
            { "id": "1", "address": "Ball", "name": "Ball", "tags": [], "parent": null, "children": [], "components": {
                "RigidBody": "Dynamic", "Collider": { "Sphere": { "radius": 0.5 } }, "LinearVelocity": { "x": 0.0, "y": -2.0, "z": 0.0 },
                "Mass": { "0": 2.0 }, "Sensor": {} } },
            { "id": "2", "address": "Level", "name": "Level", "tags": [], "parent": null, "children": [], "components": {
                "Collider": "TriMeshFromMesh", "Joint": { "kind": "Hinge", "limits": { "x": 0.0, "y": 90.0 } } } }
        ]);
        let count = |q: &str| query(&world, q, &[]).unwrap()["count"].as_u64().unwrap();
        assert_eq!(count("RigidBody::Dynamic"), 1);
        assert_eq!(count("Collider::Sphere"), 1);
        assert_eq!(count("Collider::TriMeshFromMesh"), 1);
        assert_eq!(count("Collider::Cuboid"), 0);
        assert_eq!(count("Collider.radius > 0.4"), 1);
        assert_eq!(count("LinearVelocity.0.y < 0.0"), 1);
        assert_eq!(count("LinearVelocity.y < 0.0"), 1);
        assert_eq!(count("Mass.0 == 2.0"), 1);
        assert_eq!(count("Joint.kind == JointKind::Hinge && Joint.limits.y > 45.0"), 1);
        assert_eq!(count("Sensor"), 1);
        let shown = snapshot(&world);
        assert_eq!(shown["entities"]["Ball"]["Collider"], "Collider::Sphere { radius: 0.5 }");
        assert_eq!(shown["entities"]["Ball"]["Mass"], "Mass(2.0)");
        assert_eq!(shown["entities"]["Ball"]["Sensor"], "Sensor");
        assert_eq!(shown["entities"]["Ball"]["RigidBody"], "RigidBody::Dynamic");
        assert_eq!(shown["entities"]["Level"]["Collider"], "Collider::TriMeshFromMesh");
        let radius = query(&world, "Collider", &["Collider.radius".into()]).unwrap();
        assert_eq!(radius["entities"][0]["values"]["Collider.radius"], "0.5");
    }
}
