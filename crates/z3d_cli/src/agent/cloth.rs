//! `z3d cloth`: the running game's cloth (what simulates each, how stretched it is, whether it
//! has settled, vertices inside its body), the wind, drawing cloth over the game, the shapes
//! fitted to a cloth's wearer; starting a cloth file; and giving a character's model a cape.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::cape::{CapeOptions, add_cape, cloth_file};
use super::running_game;
use crate::engine::{Project, Result};
use crate::run::emit;

pub enum Action {
    Show { entity: Option<String> },
    New { name: String, kind: String },
    Check,
    Colliders { entity: String, write: bool },
    Reset { entity: String },
    Hold { entity: String, hold: bool },
    Draw { show: bool },
    Wind { direction: Option<String>, speed: Option<f32>, gusts: Option<f32>, gust_seconds: Option<f32>, turbulence: Option<f32>, drift: Option<f32> },
    Cape(Cape),
}

/// What `z3d cloth cape` is asked for.
pub struct Cape {
    /// The character's model: a .glb's path, or its name among the game's assets.
    pub character: String,
    pub length: f64,
    pub width: Option<f64>,
    pub name: String,
    pub spacing: f64,
    pub left: Option<String>,
    pub right: Option<String>,
    /// Where the model with the cape goes; none for `<model>-<name>.glb` beside the model.
    pub out: Option<String>,
    /// Into the model's own file, the model as it was kept beside it.
    pub in_place: bool,
}

/// The starter cloth files `z3d cloth new` writes, by kind: what it's for, and its file.
pub const KINDS: &[(&str, &str, &str)] = &[
    (
        "cape",
        "a cape or cloak on a character, held at the shoulders",
        r#"# A cape. Put it on the character whose model has the cape's mesh:
#   Cloth { file: "cloth/NAME.cloth.toml", mesh: "Cape" }
weight = 0.3           # kilograms a square metre (silk 0.08, cotton 0.2, wool 0.4, leather 0.9)
stretch = 0.005        # how much longer a hanging metre gets under its own weight
bend = 0.6             # 0 stiff as card ... 1 folds freely
damping = 0.4          # how fast it stops swinging
thickness = 0.02       # metres it keeps from the body

[pin]
# The vertices that stay on the body. Name the bones that move the cape's collar
# (`z3d anim show <entity>` lists a model's bones), or hold its top edge instead:
edge = "top"
amount = 0.06          # the share of its height that is held
# bones = ["Spine2", "LeftShoulder", "RightShoulder"]

[collide]
world = true           # the game's physics bodies
body = true            # shapes fitted to the wearer's body (`z3d cloth colliders` shows them)

[wind]
drag = 0.6             # how hard air pushes it: it billows when its wearer runs (1 streams out behind)
lift = 0.2
"#,
    ),
    (
        "skirt",
        "a skirt, coat tail or robe that stays close to the body",
        r#"# A skirt or a coat's tail: held at the waist, never far from where the animation puts it.
#   Cloth { file: "cloth/NAME.cloth.toml", mesh: "Skirt" }
weight = 0.25
stretch = 0.005
bend = 0.5
damping = 0.6
thickness = 0.015

[pin]
edge = "top"
amount = 0.08
# bones = ["Hips"]
reach = 0.25           # metres it may go from where the animation puts it
falloff = 0.4          # metres of cloth from the waist to the full reach

[collide]
world = false          # a skirt rarely needs the world: the legs matter
body = true
backstop = 0.02        # metres it may go behind its animated place (into the body)

[wind]
drag = 0.6
lift = 0.1
"#,
    ),
    (
        "flag",
        "a flag on a pole, held by one side",
        r#"# A flag: a mesh held by the side at the pole. z3d.toml's [wind] blows it.
#   Cloth { file: "cloth/NAME.cloth.toml" }   (on the flag's own mesh)
weight = 0.12
stretch = 0.005
bend = 0.85
damping = 0.15
thickness = 0.01

[pin]
edge = "left"          # the side at the pole: left, right, top, bottom, front or back
amount = 0.03

[collide]
world = false
body = false

[wind]
drag = 1.0
lift = 0.6             # flags flutter with more lift
"#,
    ),
    (
        "curtain",
        "a curtain, banner or tapestry hanging from its top edge",
        r#"# A curtain or a hanging banner: held along its top edge.
#   Cloth { file: "cloth/NAME.cloth.toml" }   (on the curtain's own mesh)
weight = 0.35
stretch = 0.005
bend = 0.4
damping = 0.5
thickness = 0.02

[pin]
edge = "top"
amount = 0.03

[collide]
world = true           # characters and things pushed through it move it
body = false

[wind]
drag = 0.8
lift = 0.2
"#,
    ),
];

pub fn cloth(action: Action, json: bool) -> Result<u8> {
    match &action {
        Action::New { name, kind } => return new(name, kind, json),
        Action::Check => return check(json),
        Action::Cape(asked) => return cape(asked, json),
        _ => {}
    }
    let (_, session) = running_game()?;
    let (method, params) = match &action {
        Action::Show { entity } => ("z3d.cloth", entity.as_ref().map_or(json!({}), |e| json!({ "entity": e }))),
        Action::Colliders { entity, .. } => ("z3d.cloth", json!({ "entity": entity })),
        Action::Reset { entity } => ("z3d.cloth_set", json!({ "entity": entity, "reset": true })),
        Action::Hold { entity, hold } => ("z3d.cloth_set", json!({ "entity": entity, "enabled": !hold })),
        Action::Draw { show } => ("z3d.cloth_set", json!({ "show": show })),
        Action::Wind { direction, speed, gusts, gust_seconds, turbulence, drift } => {
            let mut wind = serde_json::Map::new();
            if let Some(direction) = direction {
                let parts: Vec<f64> = direction.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                if parts.len() != 3 || direction.split(',').count() != 3 {
                    return Err(format!("--direction is x,y,z (where the wind blows to), such as 1,0,0; got `{direction}`."));
                }
                wind.insert("direction".into(), json!(parts));
            }
            for (key, value) in [("speed", speed), ("gusts", gusts), ("gust_seconds", gust_seconds), ("turbulence", turbulence), ("drift", drift)] {
                if let Some(value) = value {
                    wind.insert(key.into(), json!(value));
                }
            }
            if wind.is_empty() { ("z3d.cloth", json!({})) } else { ("z3d.cloth_set", json!({ "wind": wind })) }
        }
        Action::New { .. } | Action::Check | Action::Cape(_) => unreachable!(),
    };
    let result = session.call(method, Some(params))?;
    if let Action::Colliders { entity, write } = &action {
        return colliders(&result, entity, *write, json);
    }
    if json {
        let mut event = result;
        event["event"] = json!("cloth");
        emit(event);
        return Ok(0);
    }
    match &action {
        Action::Wind { .. } => println!("{}", wind_line(&result["wind"])),
        Action::Draw { show } => println!("{}", if *show { "Cloth is drawn over the game: its edges, held vertices (red) and collider shapes (fitted green, listed yellow)." } else { "Cloth is no longer drawn over the game." }),
        _ => print(&result),
    }
    Ok(0)
}

/// Where a game keeps its assets, as the folder's name.
fn assets_root(project: &Project) -> &'static str {
    if crate::threejs::is_game(&project.dir) { "public" } else { "assets" }
}

fn new(name: &str, kind: &str, json: bool) -> Result<u8> {
    let Some((_, _, text)) = KINDS.iter().find(|(k, ..)| *k == kind) else {
        let kinds: Vec<String> = KINDS.iter().map(|(k, what, _)| format!("{k} ({what})")).collect();
        return Err(format!("There's no cloth kind `{kind}`; they're: {}.", kinds.join("; ")));
    };
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("A cloth's name is letters, digits, `_` and `-`; got `{name}`."));
    }
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let root = assets_root(&project);
    let path = format!("cloth/{name}.cloth.toml");
    let file = project.dir.join(root).join(&path);
    if file.exists() {
        return Err(format!("{root}/{path} is there already."));
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
    }
    let threejs = crate::threejs::is_game(&project.dir);
    let text = if threejs { for_threejs(text) } else { text.to_string() };
    std::fs::write(&file, text.replace("NAME", name)).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    let added_table = if threejs { false } else { add_cloth_table(&project.dir)? };
    if json {
        emit(json!({ "event": "cloth_new", "file": format!("{root}/{path}"), "kind": kind, "added_cloth_table": added_table }));
    } else {
        println!("Wrote {root}/{path} (a {kind}).");
        // The mesh a worn cloth's starter file names; sheets sit on their own mesh.
        let worn = match kind {
            "cape" => Some("Cape"),
            "skirt" => Some("Skirt"),
            _ => None,
        };
        if added_table {
            println!("Added a [cloth] table to z3d.toml (the game builds cloth in).");
        }
        if threejs {
            match worn {
                Some(mesh) => println!("Use it in the game (import {{ Cloth }} from \"../z3d/cloth\"; `physics` is the game's `await Physics.create(game)`), on the character whose model has the mesh:\n  await Cloth.add(physics, hero, {{ file: \"{path}\", mesh: \"{mesh}\" }});"),
                None => println!("Use it in the game (import {{ Cloth }} from \"../z3d/cloth\"; `physics` is the game's `await Physics.create(game)`), on the mesh itself or its model:\n  await Cloth.add(physics, sheet, {{ file: \"{path}\" }});"),
            }
        } else {
            match worn {
                Some(mesh) => println!("Use it in a scene, on the character whose model has the mesh:\n  Cloth {{ file: \"{path}\", mesh: \"{mesh}\" }}"),
                None => println!("Use it in a scene, on the entity that has the mesh:\n  Cloth {{ file: \"{path}\" }}"),
            }
        }
        println!("Next: run the game, then `z3d cloth` shows how it hangs; `z3d cloth draw` draws what holds it and what it collides with.");
    }
    Ok(0)
}

/// Every .glb under `dir`, as paths from `root`.
fn models(dir: &Path, root: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            models(&path, root, found);
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb")) {
            found.push(path.strip_prefix(root).map_or(path.clone(), Path::to_path_buf));
        }
    }
}

/// The model a character is named by: its path (from here, the game's folder or its
/// assets), or the name of one .glb among the game's assets.
fn model_file(character: &str, cwd: &Path, project: &Project, root: &str) -> Result<PathBuf> {
    let assets = project.dir.join(root);
    let asked = Path::new(character);
    if asked.extension().is_some() || asked.components().count() > 1 {
        if asked.extension().is_some_and(|e| e.eq_ignore_ascii_case("gltf")) {
            return Err(format!("{character} is a .gltf: a cape goes into a .glb (one file with the model's data in it). Export the model as .glb."));
        }
        return [cwd.join(asked), project.dir.join(asked), assets.join(asked)].into_iter().find(|path| path.is_file()).ok_or_else(|| format!("There's no model at {character} (looked from here, the game's folder and {root}/)."));
    }
    let mut all = Vec::new();
    models(&assets, &assets, &mut all);
    all.sort();
    let named: Vec<&PathBuf> = all.iter().filter(|path| path.file_stem().is_some_and(|stem| stem.eq_ignore_ascii_case(character))).collect();
    let list = |paths: &[&PathBuf]| paths.iter().take(30).map(|path| path.display().to_string()).collect::<Vec<_>>().join(", ");
    match named.as_slice() {
        [one] => Ok(assets.join(one)),
        [] if all.is_empty() => Err(format!("There's no .glb model in {root}/ to give a cape.")),
        [] => Err(format!("There's no model named `{character}` in {root}/; its .glb models: {}.", list(&all.iter().collect::<Vec<_>>()))),
        several => Err(format!("{root}/ has several models named `{character}`: {}. Give the path of one.", list(several))),
    }
}

/// `z3d cloth cape`: a character's model with a cape hung down its back, and the cloth
/// file that simulates it.
fn cape(asked: &Cape, json: bool) -> Result<u8> {
    if asked.name.is_empty() || !asked.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("A cape's mesh is named in letters, digits, `_` and `-`; got `{}`.", asked.name));
    }
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let root = assets_root(&project);
    let assets = project.dir.join(root);
    let model = model_file(&asked.character, &cwd, &project, root)?;
    // A path as the game names it (from its assets), or as it is when it's elsewhere.
    let shown = |path: &Path| match path.strip_prefix(&assets) {
        Ok(inside) => (format!("{root}/{}", inside.display()), Some(inside.display().to_string())),
        Err(_) => (path.display().to_string(), None),
    };
    let bytes = std::fs::read(&model).map_err(|e| format!("Couldn't read {}: {e}", model.display()))?;
    let options = CapeOptions {
        length: asked.length,
        width: asked.width,
        name: asked.name.clone(),
        spacing: asked.spacing,
        left: asked.left.clone(),
        right: asked.right.clone(),
    };
    let (made, info) = add_cape(&bytes, &options).map_err(|e| format!("{}: {e}.", shown(&model).0))?;

    let stem = model.file_stem().and_then(|s| s.to_str()).unwrap_or("model").to_string();
    let lower = asked.name.to_ascii_lowercase();
    let out = match (&asked.out, asked.in_place) {
        (Some(_), true) => return Err("--out and --in-place don't go together.".into()),
        (None, true) => model.clone(),
        (Some(out), false) => cwd.join(out),
        (None, false) => model.with_file_name(format!("{stem}-{lower}.glb")),
    };
    let mut kept = None;
    if asked.in_place {
        // The model as it was, beside it: the first one kept stays (it has no cape at all).
        let backup = model.with_file_name(format!("{stem}.glb.bak"));
        if !backup.exists() {
            std::fs::write(&backup, &bytes).map_err(|e| format!("Couldn't write {}: {e}", backup.display()))?;
        }
        kept = Some(shown(&backup).0);
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
    }
    std::fs::write(&out, made).map_err(|e| format!("Couldn't write {}: {e}", out.display()))?;

    // Its cloth file: left alone when it's there (it may have been changed by hand).
    let threejs = crate::threejs::is_game(&project.dir);
    let cloth_name: String = format!("{stem}-{lower}").chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' }).collect();
    let path = format!("cloth/{cloth_name}.cloth.toml");
    let file = assets.join(&path);
    let wrote_cloth = !file.exists();
    if wrote_cloth {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
        }
        let text = cloth_file(&asked.name, info.edge, info.rows);
        let text = if threejs { for_threejs(&text) } else { text };
        std::fs::write(&file, text.replace("NAME", &cloth_name)).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    }
    let added_table = if threejs { false } else { add_cloth_table(&project.dir)? };

    let (out_shown, out_asset) = shown(&out);
    if json {
        emit(json!({
            "event": "cloth_cape",
            "model": out_shown,
            "from": shown(&model).0,
            "kept": kept,
            "mesh": asked.name,
            "vertices": info.vertices,
            "triangles": info.triangles,
            "columns": info.columns,
            "rows": info.rows,
            "width": info.width,
            "length": info.length,
            "shoulders": [info.shoulders.0, info.shoulders.1],
            "follows": info.follows,
            "body_vertices": info.body,
            "file": format!("{root}/{path}"),
            "wrote_file": wrote_cloth,
            "added_cloth_table": added_table,
        }));
        return Ok(0);
    }
    let what = format!(
        "a mesh `{}` ({} vertices, {:.2} m wide, {:.2} m long) hung between {} and {}, following {}",
        asked.name,
        info.vertices,
        info.width,
        info.length,
        info.shoulders.0,
        info.shoulders.1,
        info.follows.join(", ")
    );
    match &kept {
        Some(kept) => println!("Wrote {out_shown} with {what}. The model as it was is kept at {kept}."),
        None => println!("Wrote {out_shown}: {} with {what}.", shown(&model).0),
    }
    if info.body == 0 {
        println!("The body's vertices couldn't be read (they may be compressed), so it hangs 12 cm behind the shoulders: look at it in a picture.");
    }
    if wrote_cloth {
        println!("Wrote {root}/{path} (held by its top row).");
    } else {
        println!("{root}/{path} is there already and was left as it is (a cape from here is held by `[pin] edge = \"{}\"` with `amount = 0.002`).", info.edge);
    }
    if added_table {
        println!("Added a [cloth] table to z3d.toml (the game builds cloth in).");
    }
    let mesh = &asked.name;
    let model_now = match (&out_asset, asked.in_place) {
        (_, true) => String::new(),
        (Some(asset), false) => format!(" (give it the model {asset})"),
        (None, false) => format!(" (give it the model at {out_shown}, put among the game's {root}/)"),
    };
    if threejs {
        println!("Use it in the game (import {{ Cloth }} from \"../z3d/cloth\"; `physics` is the game's `await Physics.create(game)`), on the character{model_now}:\n  await Cloth.add(physics, hero, {{ file: \"{path}\", mesh: \"{mesh}\" }});");
    } else {
        println!("Use it in a scene, on the character{model_now}:\n  Cloth {{ file: \"{path}\", mesh: \"{mesh}\" }}");
    }
    println!("Next: run the game, then `z3d cloth` shows how it hangs; `z3d cloth draw` draws what holds it and what it collides with. Lengths are the model's own: a character a scene makes bigger has a bigger cape.");
    Ok(0)
}

/// A starter cloth file as a three.js game gets it: its comments name the three.js runtime's
/// call where they name Z3D's component.
fn for_threejs(text: &str) -> String {
    text.lines()
        .map(|line| match line.strip_prefix("#   Cloth { ").and_then(|rest| rest.split_once(" }")) {
            Some((fields, after)) => format!("#   await Cloth.add(physics, object, {{ {fields} }}){after}"),
            None => line.replace("(`z3d anim show <entity>` lists a model's bones)", "(name a wrong one and `z3d cloth` lists the bones that move the mesh)").replace("on the entity", "on the object"),
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// Adds `[cloth]` to z3d.toml if it isn't there; whether it did.
fn add_cloth_table(dir: &Path) -> Result<bool> {
    let path = dir.join("z3d.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Couldn't read z3d.toml: {e}"))?;
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| format!("z3d.toml: {}", e.message()))?;
    if table.contains_key("cloth") {
        return Ok(false);
    }
    let mut text = text;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    // A new game's z3d.toml has the table written as a comment: it only needs uncommenting.
    if let Some(at) = text.find("\n# [cloth]\n") {
        text.replace_range(at..at + "\n# [cloth]\n".len(), "\n[cloth]\n");
        std::fs::write(&path, text).map_err(|e| format!("Couldn't write z3d.toml: {e}"))?;
        return Ok(true);
    }
    text.push_str(
        "\n# Cloth: capes, skirts, flags and curtains (`Cloth { file: \"cloth/<name>.cloth.toml\" }` in a scene).\n# `z3d cloth new <name>` starts a cloth file. A [wind] table sets the wind cloth feels:\n# [wind]\n# direction = [1, 0, 0]\n# speed = 4.0\n[cloth]\n",
    );
    std::fs::write(&path, text).map_err(|e| format!("Couldn't write z3d.toml: {e}"))?;
    Ok(true)
}

/// Every `.cloth.toml` under a folder, as (asset path, text).
fn cloth_files(dir: &Path, prefix: &str, found: &mut Vec<(String, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let asset_path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        if entry.path().is_dir() {
            cloth_files(&entry.path(), &asset_path, found);
        } else if name.ends_with(".cloth.toml") {
            found.push((asset_path, std::fs::read_to_string(entry.path()).unwrap_or_else(|_| "\u{0}".into())));
        }
    }
}

/// Reads every cloth file as the running game would.
fn check(json: bool) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let root = assets_root(&project);
    let mut files = Vec::new();
    cloth_files(&project.dir.join(root), "", &mut files);
    if files.is_empty() {
        if json {
            emit(json!({ "event": "cloth_check", "ok": true, "files": [] }));
        } else {
            println!("No cloth files in {root}/ (`z3d cloth new <name>` starts one).");
        }
        return Ok(0);
    }
    let (_, session) = running_game()?;
    let sent: Vec<Value> = files.iter().map(|(path, source)| json!({ "path": path, "source": source })).collect();
    let result = session.call("z3d.cloth_check", Some(json!({ "files": sent })))?;
    let read = result["files"].as_array().cloned().unwrap_or_default();
    let bad = read.iter().filter(|f| f["error"].is_string()).count();
    if json {
        emit(json!({ "event": "cloth_check", "ok": bad == 0, "files": read }));
    } else {
        for file in &read {
            let path = file["path"].as_str().unwrap_or("?");
            match file["error"].as_str() {
                Some(error) => eprintln!("{root}/{path}: {error}"),
                None if file["pins"] == false => println!("ok  {root}/{path} (its [pin] holds nothing: the whole cloth falls free)"),
                None => println!("ok  {root}/{path}"),
            }
        }
    }
    Ok(if bad == 0 { 0 } else { 1 })
}

/// A cloth's collider shapes; with `write`, the fitted ones go into its file.
fn colliders(result: &Value, entity: &str, write: bool, json: bool) -> Result<u8> {
    let Some(cloth) = result["cloths"].as_array().and_then(|c| c.first()) else { return Err(format!("{entity} has no Cloth.")) };
    if let Some(error) = cloth["error"].as_str() {
        return Err(format!("{entity}'s cloth can't run: {error}."));
    }
    if cloth["ready"] != true {
        return Err(format!("{entity}'s cloth is still loading; ask again in a moment."));
    }
    let fitted = cloth["fitted_toml"].as_str().unwrap_or("");
    let shapes = cloth["shapes"].as_array().cloned().unwrap_or_default();
    let fitted_count = shapes.iter().filter(|s| s["fitted"] == true).count();
    let mut written = None;
    if write {
        if fitted.is_empty() {
            return Err(format!("{entity}'s cloth has no fitted shapes to write (its file has `[collide] body = false`, or its mesh is worn by no skeleton)."));
        }
        let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
        let project = Project::find(&cwd)?;
        let root = assets_root(&project);
        let path = cloth["file"].as_str().unwrap_or("");
        let file = project.dir.join(root).join(path);
        let text = std::fs::read_to_string(&file).map_err(|e| format!("Couldn't read {root}/{path}: {e}"))?;
        std::fs::write(&file, with_colliders(&text, fitted)?).map_err(|e| format!("Couldn't write {root}/{path}: {e}"))?;
        written = Some(format!("{root}/{path}"));
    }
    if json {
        emit(json!({ "event": "cloth_colliders", "address": cloth["address"], "shapes": shapes, "fitted_toml": fitted, "written": written }));
        return Ok(0);
    }
    if shapes.is_empty() {
        println!("{}'s cloth has no collider shapes of its own.", s(&cloth["address"]));
    }
    for shape in &shapes {
        let what = match shape["shape"].as_str() {
            Some("sphere") => format!("sphere, radius {}", shape["radius"]),
            Some("box") => format!("box, size {}", shape["size"]),
            _ => format!("capsule, radius {}, length {}", shape["radius"], shape["length"]),
        };
        println!("  {}: {what}{}", shape["bone"].as_str().unwrap_or("(the cloth's own entity)"), if shape["fitted"] == true { " (fitted)" } else { "" });
    }
    match written {
        Some(file) => println!("Wrote the {fitted_count} fitted shape{} into {file} as [[collider]]s, with `[collide] body = false`: change them there.", if fitted_count == 1 { "" } else { "s" }),
        None if fitted_count > 0 => println!("`z3d cloth colliders {entity} --write` puts the fitted ones in the cloth's file, to change by hand. As a file's lines:\n\n{fitted}"),
        None => {}
    }
    Ok(0)
}

/// A cloth file's text with fitted colliders written in: `[collide] body = false` (the file's
/// own shapes take their place) and the shapes at its end.
fn with_colliders(text: &str, fitted: &str) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("The cloth file isn't valid TOML: {e}"))?;
    if !doc.contains_key("collide") {
        doc["collide"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    doc["collide"]["body"] = toml_edit::value(false);
    let mut out = doc.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("\n# Fitted to the wearer's body by `z3d cloth colliders --write`.\n");
    out.push_str(fitted);
    Ok(out)
}

fn s(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())
}

fn percent(value: &Value) -> String {
    format!("{:.1}%", value.as_f64().unwrap_or(0.0) * 100.0)
}

fn wind_line(wind: &Value) -> String {
    if wind["speed"].as_f64().unwrap_or(0.0) <= 0.0 {
        return "Wind: none (`z3d cloth wind --speed 4` blows; z3d.toml's [wind] sets it for good).".into();
    }
    format!(
        "Wind: {} m/s to {}, gusts {} (about {} s each), turbulence {}.",
        wind["speed"], wind["direction"], wind["gusts"], wind["gust_seconds"], wind["turbulence"]
    )
}

/// What a cloth collides with beside its own shapes, for the line that counts them.
fn meets(cloth: &Value) -> String {
    let mut out = String::from(match cloth["world"].as_bool() {
        Some(true) => "; it meets the game's physics bodies too",
        Some(false) => "; it doesn't meet the game's physics bodies",
        None => "",
    });
    if let Some(distance) = cloth["self_distance"].as_f64().filter(|d| *d > 0.0) {
        out += &format!("; it keeps off itself ({:.1} cm between vertices)", distance * 100.0);
    }
    out
}

/// What a cloth is drawn as when that isn't the mesh that is simulated.
fn drawn(cloth: &Value) -> String {
    match cloth["shown_vertices"].as_u64() {
        Some(shown) if shown > 0 => format!(" simulated, drawing a mesh of {shown}"),
        _ => String::new(),
    }
}

fn print(result: &Value) {
    let cloths = result["cloths"].as_array().cloned().unwrap_or_default();
    if cloths.is_empty() {
        println!("No cloth (`z3d cloth new <name>` starts a cloth file; Cloth {{ file: \"cloth/<name>.cloth.toml\" }} on a model or a mesh uses it).");
    }
    for c in &cloths {
        print!("{}  ({}", s(&c["address"]), s(&c["file"]));
        if c["mesh"].as_str().is_some_and(|m| !m.is_empty()) {
            print!(", mesh {}", s(&c["mesh"]));
        }
        if c["sim"].as_str().is_some_and(|m| !m.is_empty()) {
            print!(", simulated as {}", s(&c["sim"]));
        }
        if let Some(error) = c["error"].as_str() {
            println!(")\n  can't run: {error}");
            continue;
        }
        if c["ready"] != true {
            println!(")\n  loading");
            continue;
        }
        println!(", on {})", s(&c["solver"]));
        println!(
            "  {} vertices ({} held{}){}, {} triangles, {} m², {} kg, {} collider shape{}{}",
            c["vertices"],
            c["pinned"],
            match c["loose"].as_u64().unwrap_or(0) {
                0 => String::new(),
                1 => ", with 1 loose piece".to_string(),
                n => format!(", with {n} loose pieces"),
            },
            drawn(c),
            c["triangles"],
            c["area"],
            c["weight"],
            c["colliders"],
            if c["colliders"] == 1 { "" } else { "s" },
            meets(c)
        );
        let state = if c["asleep"] == true {
            "asleep (past its file's sleep_distance from the camera: on its animation, not simulated)".to_string()
        } else if c["enabled"] == false {
            "held on its animation".to_string()
        } else if c["settled"] == true {
            "settled".to_string()
        } else {
            format!("moving {} m/s", c["speed"])
        };
        println!(
            "  stretched {} at most ({} on average), {state}, {} vert{} inside its body shapes",
            percent(&c["stretch"]),
            percent(&c["mean_stretch"]),
            c["inside_body"],
            if c["inside_body"] == 1 { "ex" } else { "ices" }
        );
        if c["pinned"] == 0 {
            println!("  nothing holds it: its file's [pin] names no bones, edge or colour");
        }
        for shape in c["shapes"].as_array().into_iter().flatten() {
            let what = match shape["shape"].as_str() {
                Some("sphere") => format!("sphere, radius {}", shape["radius"]),
                Some("box") => format!("box, size {}", shape["size"]),
                _ => format!("capsule, radius {}, length {}", shape["radius"], shape["length"]),
            };
            println!("    {}: {what}{}", shape["bone"].as_str().unwrap_or("(its own entity)"), if shape["fitted"] == true { " (fitted)" } else { "" });
        }
    }
    println!("{}{}", wind_line(&result["wind"]), if result["shown"] == true { " Cloth is drawn over the game." } else { "" });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_is_a_cloth_file_with_its_name() {
        for (kind, _, text) in KINDS {
            let named = text.replace("NAME", "banner");
            let table: toml::Table = named.parse().unwrap_or_else(|e| panic!("{kind}: {e}"));
            assert!(table.contains_key("pin") && table.contains_key("collide"), "{kind}");
            assert!(named.contains("cloth/banner.cloth.toml"), "{kind}");
        }
    }

    #[test]
    fn a_threejs_game_gets_the_runtimes_call_in_its_starter_files() {
        for (kind, _, text) in KINDS {
            let written = for_threejs(text);
            assert!(written.contains("await Cloth.add(physics, object, { file: \"cloth/NAME.cloth.toml\""), "{kind}: {written}");
            assert!(!written.contains("#   Cloth {") && !written.contains("z3d anim"), "{kind}: {written}");
            // Nothing but comments changed.
            let (before, after): (toml::Table, toml::Table) = (text.parse().unwrap(), written.parse().unwrap());
            assert_eq!(before, after, "{kind}");
            assert_eq!(text.lines().count(), written.lines().count(), "{kind}");
        }
    }

    #[test]
    fn fitted_shapes_go_into_the_file_and_turn_fitting_off() {
        let fitted = "[[collider]]\nbone = \"Hips\"\nshape = \"sphere\"\nradius = 0.2\noffset = [0, 0, 0]\n";
        let text = "weight = 0.3 # light\n\n[collide]\nworld = true\nbody = true # fitted\n\n[wind]\ndrag = 1.0\n";
        let out = with_colliders(text, fitted).unwrap();
        let table: toml::Table = out.parse().unwrap();
        assert_eq!(table["collide"]["body"].as_bool(), Some(false));
        assert_eq!(table["collide"]["world"].as_bool(), Some(true));
        assert_eq!(table["collider"].as_array().unwrap().len(), 1);
        assert!(out.contains("weight = 0.3 # light"), "comments stay: {out}");
        // A file without [collide] gets one.
        let out = with_colliders("weight = 0.3\n", fitted).unwrap();
        let table: toml::Table = out.parse().unwrap();
        assert_eq!(table["collide"]["body"].as_bool(), Some(false));
        assert_eq!(table["collider"][0]["bone"].as_str(), Some("Hips"));
    }

    #[test]
    fn a_cloth_says_whether_it_meets_the_games_bodies() {
        assert!(meets(&json!({ "world": true })).contains("meets the game's physics bodies too"));
        assert!(meets(&json!({ "world": false })).contains("doesn't meet"));
        // Not said: nothing is printed rather than a guess.
        assert_eq!(meets(&json!({})), "");
        assert!(meets(&json!({ "world": false, "self_distance": 0.057 })).ends_with("it keeps off itself (5.7 cm between vertices)"));
        assert!(!meets(&json!({ "world": true, "self_distance": 0.0 })).contains("itself"));
        assert_eq!(drawn(&json!({ "shown_vertices": 561 })), " simulated, drawing a mesh of 561");
        assert_eq!(drawn(&json!({ "shown_vertices": 0 })), "");
        assert_eq!(drawn(&json!({})), "");
    }

    #[test]
    fn the_cloth_table_is_added_once() {
        let dir = std::env::temp_dir().join(format!("z3d-cloth-table-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("z3d.toml"), "name = \"game\"\n\n[physics]\nengine = \"jolt\"").unwrap();
        assert!(add_cloth_table(&dir).unwrap());
        assert!(!add_cloth_table(&dir).unwrap());
        let text = std::fs::read_to_string(dir.join("z3d.toml")).unwrap();
        let table: toml::Table = text.parse().unwrap();
        assert!(table.contains_key("cloth") && table.contains_key("physics") && !table.contains_key("wind"));

        // A new game's file has the table as a comment: that line is uncommented, nothing added.
        let written = "name = \"game\"\n\n# Cloth.\n# [cloth]\n# [wind]\n# speed = 4.0\n";
        std::fs::write(dir.join("z3d.toml"), written).unwrap();
        assert!(add_cloth_table(&dir).unwrap());
        let text = std::fs::read_to_string(dir.join("z3d.toml")).unwrap();
        assert_eq!(text, written.replace("# [cloth]", "[cloth]"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
