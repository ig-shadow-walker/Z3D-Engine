//! What z3d needs from the game to change scene files: how each scene last loaded, and the
//! types along a field's path.

use bevy::ecs::reflect::ReflectComponent;
use bevy::prelude::*;
use bevy::reflect::TypeInfo;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};
use z3d_bsn::Path;

use super::query::find_type;
use crate::scene::SceneStatus;

/// `z3d.scene_status`: `{ "file": "scenes/main.bsn" }` → `{ "version": n, "error": ... }`.
/// The version goes up each time the scene loads or fails to.
pub fn scene_status(In(params): In<Option<Value>>, status: Res<SceneStatus>, animators: Query<&crate::animation::AnimatorStatus>) -> BrpResult {
    let describe = |current: &crate::scene::FileStatus| {
        json!({
            "version": current.version,
            "error": current.error.as_ref().map(|e| json!({
                "file": e.file, "line": e.line, "column": e.column, "message": e.message, "help": e.help, "text": e.to_string(),
            })),
        })
    };
    // Without a file: every scene's.
    let Some(file) = params.as_ref().and_then(|p| p["file"].as_str()) else {
        let files: serde_json::Map<String, Value> = status.0.iter().map(|(file, current)| (file.clone(), describe(current))).collect();
        // Animated models still loading (playtests wait for them, so the clips start on the
        // same step every run).
        let loading = animators.iter().filter(|a| !a.ready && a.error.is_none()).count();
        return Ok(json!({ "files": files, "loading_animators": loading }));
    };
    Ok(describe(&status.0.get(file).cloned().unwrap_or_default()))
}

/// `z3d.field_types`: `{ "component": "Transform", "field": "translation.y" }` → the type
/// names along the path, so a field can be written into a scene file as
/// `Transform { translation: Vec3 { y: ... } }`.
pub fn field_types(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let component = params["component"].as_str().ok_or_else(|| BrpError::internal("give a `component`"))?;
    let field = params["field"].as_str().unwrap_or("");
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let path = Path { segments: component.split("::").map(str::to_string).collect(), span: z3d_bsn::Span::default() };
    let registration = find_type(&registry, &path)
        .map_err(|e| BrpError::internal(e.message))?
        .ok_or_else(|| BrpError::internal(format!("there's no component called `{component}`")))?;
    if registration.data::<ReflectComponent>().is_none() {
        return Err(BrpError::internal(format!("`{component}` isn't a component")));
    }
    let mut info = registration.type_info();
    let name = |info: &TypeInfo| info.type_path_table().ident().unwrap_or(info.type_path_table().short_path()).to_string();
    let component_name = name(info);
    let mut levels = Vec::new();
    for segment in field.split('.').filter(|s| !s.is_empty()) {
        let TypeInfo::Struct(structure) = info else {
            return Err(BrpError::internal(format!(
                "`{}` has no named fields, so `{segment}` can't be set on its own; set the whole value",
                name(info)
            )));
        };
        let Some(field_info) = structure.field(segment) else {
            return Err(BrpError::internal(format!(
                "`{}` has no field `{segment}`; its fields are {}",
                name(info),
                structure.field_names().join(", ")
            )));
        };
        info = field_info.type_info().ok_or_else(|| BrpError::internal(format!("`{segment}`'s type isn't known")))?;
        levels.push(json!({ "name": segment, "type": name(info), "has_fields": matches!(info, TypeInfo::Struct(_)) }));
    }
    Ok(json!({ "component": component_name, "fields": levels }))
}

/// `z3d.set_live`: `{ "address", "component", "field", "value" }` → changes the running game
/// only, not the scene file. `value` is BSN, built with the same rules as scene files: a
/// field's new value, or (with no field) a whole component, where `Type { ... }` changes only
/// the fields it lists.
pub fn set_live(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    use crate::scene::build::{Assets, Builder, Files};
    use bevy::reflect::GetPath;
    use bevy::reflect::std_traits::ReflectDefault;

    let params = params.unwrap_or(Value::Null);
    let text = |key: &str| params[key].as_str().unwrap_or("").to_string();
    let (address, component, field, value_text) = (text("address"), text("component"), text("field"), text("value"));
    let entity = super::find_entity(world, &address).map_err(BrpError::internal)?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let inline = world.resource::<crate::scene::InlineAssets>().clone();
    let path = Path { segments: component.split("::").map(str::to_string).collect(), span: z3d_bsn::Span::default() };
    let registration = find_type(&registry, &path)
        .map_err(|e| BrpError::internal(e.message))?
        .ok_or_else(|| BrpError::internal(format!("there's no component called `{component}`")))?;
    let reflect = registration.data::<ReflectComponent>().cloned().ok_or_else(|| BrpError::internal(format!("`{component}` isn't a component")))?;
    let type_id = registration.type_id();

    // The component as it is now, or its default when the entity doesn't have it yet.
    let mut current: Box<dyn bevy::reflect::Reflect> = match reflect.reflect(world.entity(entity)) {
        Some(existing) => existing.reflect_clone().map_err(|e| BrpError::internal(format!("`{component}` can't be copied: {e}")))?,
        None => registration
            .data::<ReflectDefault>()
            .map(|d| d.default())
            .ok_or_else(|| BrpError::internal(format!("the entity has no `{component}`, and it has no default to start from; set the whole component")))?,
    };
    // A whole new value, when the component is replaced rather than changed.
    let mut replacement: Option<Box<dyn bevy::reflect::PartialReflect>> = None;
    // A field's value is read wrapped as `Value(...)`, so its places are 6 characters on.
    let shift = if field.is_empty() { 0 } else { "Value(".len() };
    let source = |mut error: z3d_bsn::Error| {
        error.span = z3d_bsn::Span::new(error.span.start.saturating_sub(shift), error.span.end.saturating_sub(shift));
        BrpError::internal(error.display("value", &value_text))
    };
    let files = Files { files: Vec::new() };
    {
        let mut builder = Builder::new(&registry, Assets::Live(world), &inline, &files);
        if field.is_empty() {
            let value = z3d_bsn::parse_component(&value_text).map_err(|e| BrpError::internal(e.0))?;
            // The type's own fields change the value it has; an enum's variant (`Collider::Circle
            // { .. }`) replaces it.
            let own_type = matches!(&value.kind, z3d_bsn::ValueKind::Struct { .. } | z3d_bsn::ValueKind::Call { .. })
                && !matches!(registration.type_info(), bevy::reflect::TypeInfo::Enum(_))
                && z3d_bsn::component_name(&value).is_some_and(|name| {
                    let short = registration.type_info().type_path_table().ident().unwrap_or_default();
                    name.rsplit("::").next() == Some(short)
                });
            if own_type {
                builder.patch(current.as_partial_reflect_mut(), &value).map_err(source)?;
            } else {
                replacement = Some(builder.build(type_id, &value).map_err(source)?);
            }
        } else {
            let value = z3d_bsn::parse_value(&value_text).map_err(|e| BrpError::internal(e.0))?;
            // A field of a one-value component such as `LinearVelocity(Vec3)`: `LinearVelocity.x`
            // means its value's `x`, as in queries.
            let newtype = matches!(current.reflect_ref(), bevy::reflect::ReflectRef::TupleStruct(t) if t.field_len() == 1)
                && !field.starts_with(|c: char| c.is_ascii_digit());
            let path = if newtype { format!("0.{field}") } else { field.clone() };
            let target = current.reflect_path_mut(path.as_str()).map_err(|e| BrpError::internal(format!("`{component}.{field}`: {e}")))?;
            builder.set(target, &value).map_err(source)?;
        }
    }
    let new_value = replacement.as_deref().unwrap_or(current.as_partial_reflect());
    reflect.insert(&mut world.entity_mut(entity), new_value, &registry);
    let now = reflect.reflect(world.entity(entity)).map(|c| super::describe::shown_bsn(c.as_partial_reflect(), &registry, world));
    Ok(json!({ "address": super::address_of(world, entity), "component": now }))
}

/// `z3d.reload`: `{ "scene": "scenes/main.bsn" }` (or nothing, for every scene) → reloads
/// scenes from their files, dropping live changes to what they made.
pub fn reload(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let scenes: Vec<String> = match params.as_ref().and_then(|p| p["scene"].as_str()) {
        Some(scene) => vec![scene.to_string()],
        None => world.resource::<SceneStatus>().0.keys().cloned().collect(),
    };
    let assets = world.resource::<AssetServer>();
    for scene in &scenes {
        assets.reload(scene.clone());
    }
    Ok(json!({ "reloaded": scenes }))
}

/// `z3d.open_scene`: `{ "scene": "scenes/systems/telekinesis.bsn" }` (or no scene, for the start
/// scene) → replaces the opened scene with that one: its entities go, the new file's are
/// spawned. A system's sandbox scene is opened this way. Returns whether it changed; when it
/// did, the scene statuses start again, so wait for the new file's to appear.
pub fn open_scene(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let start = world.resource::<crate::StartScenePath>().0.clone();
    let scene = match params.as_ref().and_then(|p| p["scene"].as_str()) {
        Some(scene) => scene.trim_start_matches("assets/").to_string(),
        None => start.clone().ok_or_else(|| BrpError::internal("give a `scene`: this game has no start_scene in z3d.toml"))?,
    };
    if !scene.ends_with(".bsn") {
        return Err(BrpError::internal(format!("`{scene}` isn't a scene file (scene files end in .bsn)")));
    }
    let mut roots = world.query::<(Entity, &crate::OpenScene)>();
    let open: Vec<(Entity, String)> = roots.iter(world).map(|(e, o)| (e, o.0.clone())).collect();
    if open.len() == 1 && open[0].1 == scene {
        return Ok(json!({ "scene": scene, "changed": false, "start_scene": start }));
    }
    for (entity, _) in &open {
        world.entity_mut(*entity).despawn();
    }
    world.resource_mut::<SceneStatus>().0.clear();
    let assets = world.resource::<AssetServer>().clone();
    let mut commands = world.commands();
    crate::open_scene_root(&mut commands, &assets, &scene);
    world.flush();
    Ok(json!({ "scene": scene, "changed": true, "closed": open.into_iter().map(|(_, s)| s).collect::<Vec<_>>(), "start_scene": start }))
}

/// `z3d.seed`: `{ "seed": n }` → restarts the game's random numbers from that seed.
pub fn seed(In(params): In<Option<Value>>, mut random: ResMut<crate::Random>) -> BrpResult {
    let seed = params.as_ref().and_then(|p| p["seed"].as_u64()).ok_or_else(|| BrpError::internal("give a `seed` (a whole number)"))?;
    *random = crate::Random::new(seed);
    Ok(json!({ "seed": seed }))
}

/// `z3d.check`: `{ "files": [{ "path": "scenes/main.bsn", "source": "..." }, ...] }`, every
/// scene file of the game. Builds each one as the game would load it, without loading or
/// spawning anything, so unknown components, fields and values show up. Returns each file's
/// problems (every component or entity with one) and the asset files the scenes name, for
/// z3d to check they exist.
pub fn check(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    use crate::scene::build::{Assets, Builder, CheckReport, Files};
    use crate::scene::{SceneFileError, includes};

    let params = params.unwrap_or(Value::Null);
    let given: Vec<(String, String)> = params["files"]
        .as_array()
        .ok_or_else(|| BrpError::internal("give the scene `files`, each with its `path` and `source`"))?
        .iter()
        .map(|f| (f["path"].as_str().unwrap_or("").to_string(), f["source"].as_str().unwrap_or("").to_string()))
        .collect();
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let inline = world.resource::<crate::scene::InlineAssets>().clone();
    let error_json = |e: SceneFileError| json!({ "file": e.file, "line": e.line, "column": e.column, "message": e.message, "help": e.help, "text": e.to_string() });

    let mut results = Vec::new();
    let mut assets = Vec::new();
    for (path, source) in &given {
        // The file and everything it includes, from the files given.
        let read = |path: &str, source: &str| z3d_bsn::parse(source).map_err(|e| SceneFileError::at(path, source, &e));
        // A missing include is reported, and the file is built on without it, so the rest of
        // it is checked too.
        let mut missing = Vec::new();
        let built: Result<Files, SceneFileError> = (|| {
            let parsed = read(path, source)?;
            let mut pending = includes(&parsed, 0);
            let mut files = Files { files: vec![(path.clone(), source.clone(), parsed)] };
            while let Some((include, span, from)) = pending.pop() {
                if files.files.iter().any(|(p, ..)| *p == include) {
                    continue;
                }
                let Some((_, included)) = given.iter().find(|(p, _)| *p == include) else {
                    let (file, text, _) = &files.files[from];
                    let error = z3d_bsn::Error::new(format!("there's no scene file `{include}` in assets/"), span);
                    missing.push(SceneFileError::at(file, text, &error));
                    let empty = z3d_bsn::parse("").map_err(|e| SceneFileError::file(&include, e.message))?;
                    files.files.push((include, String::new(), empty));
                    continue;
                };
                let parsed = read(&include, included)?;
                pending.extend(includes(&parsed, files.files.len()));
                files.files.push((include, included.clone(), parsed));
            }
            Ok(files)
        })();
        let mut errors: Vec<Value> = missing.into_iter().map(error_json).collect();
        let files = match built {
            Ok(files) => files,
            Err(error) => {
                errors.push(error_json(error));
                results.push(json!({ "path": path, "errors": errors }));
                continue;
            }
        };
        let mut report = CheckReport::default();
        let outcome = {
            let mut builder = Builder::new(&registry, Assets::Check(&mut report), &inline, &files);
            builder.build_root().map(|_| ())
        };
        // Only the file's own asset names; an included file is checked on its own.
        for (asset, file, span) in report.assets {
            let (file_path, text, _) = &files.files[file];
            if file == 0 {
                let place = z3d_bsn::location(text, span.start);
                assets.push(json!({ "path": asset, "file": file_path, "line": place.line, "column": place.column }));
            }
        }
        for e in report.errors.into_iter().chain(outcome.err()) {
            let (file, text, _) = &files.files[e.file];
            errors.push(error_json(SceneFileError::at(file, text, &e.error)));
        }
        results.push(json!({ "path": path, "errors": errors }));
    }
    Ok(json!({ "files": results, "assets": assets }))
}
