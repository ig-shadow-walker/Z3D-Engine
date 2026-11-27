//! `z3d look`: the game's looks, the built-in ones and its own files in `assets/looks/`
//! (see `z3d_presets::looks`), with their image effects and surface shaders; and the checks
//! `z3d check` runs on them.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use z3d_presets::effects::{EFFECT_KINDS, SURFACE_KINDS, ShaderSource, Shading};
use z3d_presets::looks::{LOOK_EXTENSION, LOOK_FOLDER, look_path};
use z3d_presets::shader::{self, EFFECT_PRELUDE_DOC, SURFACE_PRELUDE_DOC};
use z3d_presets::{Level, Looks, RenderConfig};

use crate::engine::{Project, Result};
use crate::run::emit;
use crate::settings::Settings;

/// The built-in looks and the game's own, read from `assets/looks/*.look.toml`. A file with a
/// mistake is an error naming it.
pub fn read_looks(project_dir: &Path) -> Result<Looks> {
    let mut looks = Looks::presets();
    let dir = project_dir.join("assets").join(LOOK_FOLDER);
    let Ok(entries) = fs::read_dir(&dir) else { return Ok(looks) };
    let mut files: Vec<_> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    files.sort();
    let suffix = format!(".{LOOK_EXTENSION}");
    for file in files {
        let Some(key) = file.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(&suffix)).map(str::to_string) else { continue };
        let shown = format!("assets/{}", look_path(&key));
        let text = fs::read_to_string(&file).map_err(|e| format!("{shown}: {e}"))?;
        looks.add_file(&key, &text).map_err(|e| format!("{shown}: {e}"))?;
    }
    Ok(looks)
}

/// The game's render settings with another look in place of its own.
fn with_look(settings: &Settings, look: &str) -> std::result::Result<RenderConfig, String> {
    let mut config = settings.render_config()?;
    config.switch_look(look, &settings.looks)?;
    Ok(config)
}

/// Whether the game raytraces at any level with the look it starts with or one of its own
/// look files (`raytracing = true` in z3d.toml or the look, with a look that draws it), so
/// the game needs raytracing built in.
pub fn any_raytraces(settings: &Settings) -> bool {
    settings.render_config().is_ok_and(|c| c.raytracing()) || settings.looks.iter().filter(|l| !l.preset).any(|l| with_look(settings, &l.key).is_ok_and(|c| c.raytracing()))
}

/// A problem in a look or one of its shaders.
pub struct LookProblem {
    pub file: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
}

/// Checks every look the game has of its own (and the one it starts with): its settings at
/// every level, and every shader file they name: that it exists, compiles, and takes the
/// values given. Returns the problems, notes (values left at 0), and how many shaders it read.
pub fn check(project: &Project, settings: &Settings) -> (Vec<LookProblem>, Vec<String>, usize) {
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    let mut checked: Vec<String> = Vec::new();
    let start = settings.render_config().ok().map(|c| c.look.clone());
    let mut keys: Vec<String> = settings.looks.iter().filter(|l| !l.preset).map(|l| l.key.clone()).collect();
    if let Some(start) = &start
        && !keys.contains(start)
    {
        keys.push(start.clone());
    }
    for key in keys {
        let file = if settings.looks.get(&key).is_some_and(|l| !l.preset) { format!("assets/{}", look_path(&key)) } else { crate::settings::FILE.to_string() };
        let config = match with_look(settings, &key) {
            Ok(config) => config,
            Err(message) => {
                problems.push(LookProblem { file, line: None, column: None, message });
                continue;
            }
        };
        for level in Level::ALL {
            let Ok(resolved) = config.resolve(level, &toml::Table::new()) else { continue };
            for effect in &resolved.effects {
                if let ShaderSource::File(path) = &effect.shader {
                    check_shader(project, path, false, &effect.values, &format!("effect.{}", effect.name), &file, &mut problems, &mut notes, &mut checked);
                }
            }
            if let Shading::Shader(source @ ShaderSource::File(path)) = &resolved.shading {
                let values = z3d_presets::effects::surface_values(&resolved.settings, source);
                check_shader(project, path, true, &values, "surface", &file, &mut problems, &mut notes, &mut checked);
            }
        }
    }
    notes.sort();
    notes.dedup();
    let count = checked.len();
    (problems, notes, count)
}

#[allow(clippy::too_many_arguments)]
fn check_shader(
    project: &Project,
    path: &str,
    surface: bool,
    values: &toml::Table,
    owner: &str,
    look_file: &str,
    problems: &mut Vec<LookProblem>,
    notes: &mut Vec<String>,
    checked: &mut Vec<String>,
) {
    let shown = format!("assets/{path}");
    let Ok(code) = fs::read_to_string(project.dir.join("assets").join(path)) else {
        if !problems.iter().any(|p| p.file == shown) {
            problems.push(LookProblem {
                file: look_file.to_string(),
                line: None,
                column: None,
                message: format!("{owner} names the shader {shown}, which isn't there (`z3d look shader {path}` makes one)"),
            });
        }
        return;
    };
    let result = if surface { shader::check_surface(&code) } else { shader::check_effect(&code) };
    match result {
        Ok(params) => {
            if !checked.contains(&path.to_string()) {
                checked.push(path.to_string());
            }
            match shader::pack(&params, values, owner, &[]) {
                Ok((_, more)) => notes.extend(more.into_iter().map(|n| format!("{look_file}: {n}"))),
                Err(message) => problems.push(LookProblem { file: look_file.to_string(), line: None, column: None, message }),
            }
        }
        Err(error) => {
            if !problems.iter().any(|p| p.file == shown) {
                problems.push(LookProblem { file: shown, line: error.line, column: error.column, message: error.message });
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// `z3d look`

/// What `z3d look` was asked to do.
pub enum Action {
    List,
    Show { look: Option<String>, level: String },
    New { look: String, from: String, start: bool },
    Effects,
    Shader { path: String, surface: bool, from: Option<String> },
    Use { look: String, start: bool },
    Save { look: Option<String> },
}

pub fn look(action: Action, json: bool) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    match action {
        Action::List => list(&project, json),
        Action::Show { look, level } => show(&project, look, &level, json),
        Action::New { look, from, start } => new(&project, &look, &from, start, json),
        Action::Effects => effects(json),
        Action::Shader { path, surface, from } => new_shader(&project, &path, surface, from.as_deref(), json),
        Action::Use { look, start } => use_look(&project, &look, start, json),
        Action::Save { look } => save(&project, look, json),
    }
}

fn list(project: &Project, json: bool) -> Result<u8> {
    let settings = Settings::read(project)?;
    let start = settings.render_config()?.look;
    let looks: Vec<Value> = settings
        .looks
        .iter()
        .map(|l| {
            json!({
                "look": l.key,
                "name": l.title(),
                "about": l.about,
                "base": l.base,
                "built_in": l.preset,
                "file": (!l.preset).then(|| format!("assets/{}", look_path(&l.key))),
                "start": l.key == start,
            })
        })
        .collect();
    if json {
        emit(json!({ "event": "looks", "start": start, "looks": looks }));
        return Ok(0);
    }
    for look in &looks {
        let mark = if look["start"] == json!(true) { "*" } else { " " };
        let kind = match look["file"].as_str() {
            Some(file) => file.to_string(),
            None => "built in".into(),
        };
        let base = look["base"].as_str().map(|b| format!(", on {b}")).unwrap_or_default();
        println!("{mark} {:12} {} ({kind}{base})", look["look"].as_str().unwrap_or(""), look["about"].as_str().unwrap_or(look["name"].as_str().unwrap_or("")));
    }
    eprintln!("* the look the game starts with ([render] look in z3d.toml). Make your own: z3d look new <name> --from <look>.");
    Ok(0)
}

fn show(project: &Project, look: Option<String>, level: &str, json: bool) -> Result<u8> {
    let settings = Settings::read(project)?;
    let level = Level::parse(level).ok_or_else(|| format!("`{level}` isn't a level: mobile, handheld, desktop or high"))?;
    let look = match look {
        Some(look) => look,
        None => settings.render_config()?.look,
    };
    let config = with_look(&settings, &look)?;
    let resolved = config.resolve(level, &toml::Table::new())?;
    let chain: Vec<&str> = config.look_chain().iter().map(|l| l.key.as_str()).collect();
    let values: Vec<Value> = z3d_presets::SETTINGS
        .iter()
        .map(|(path, about)| {
            let value = resolved.value(path).map(|v| v.to_string()).unwrap_or_default();
            let source = resolved.source(path).or_else(|| resolved.sources.iter().filter(|(p, _)| p.starts_with(&format!("{path}."))).map(|(_, s)| *s).next_back());
            json!({ "path": path, "value": value, "source": source.map(|s| s.to_string()), "about": about })
        })
        .collect();
    let effects: Vec<Value> = resolved.effects.iter().map(|e| json!({ "name": e.name, "shader": e.shader.describe(), "stage": e.stage.key(), "values": toml::to_string(&e.values).unwrap_or_default() })).collect();
    if json {
        emit(json!({ "event": "look", "look": look, "level": level.key(), "builds_on": chain, "dimensions": config.dimensions(), "settings": values, "effects": effects }));
        return Ok(0);
    }
    println!("The {look} look at the {} level ({}D; builds on {}).", level.key(), config.dimensions(), chain.join(" → "));
    let width = values.iter().map(|v| v["path"].as_str().unwrap_or("").len()).max().unwrap_or(0);
    for value in &values {
        let text = value["value"].as_str().unwrap_or("");
        if matches!(value["path"].as_str(), Some("effect" | "surface")) && (text == "{}" || text.is_empty()) {
            continue;
        }
        println!("  {:width$}  {}  ({})", value["path"].as_str().unwrap_or(""), text, value["source"].as_str().unwrap_or(""));
    }
    if resolved.effects.is_empty() {
        println!("No image effects.");
    }
    for effect in &resolved.effects {
        println!("Effect {} ({}, {} stage):", effect.name, effect.shader.describe(), effect.stage.key());
        if let ShaderSource::Builtin(key, _) = &effect.shader {
            for param in z3d_presets::effects::builtin_params(key) {
                let value = effect.values.get(&param.name).map(|v| v.to_string()).unwrap_or_else(|| default_text(&param.default));
                println!("    {} = {value}", param.name);
            }
        } else {
            for (name, value) in &effect.values {
                println!("    {name} = {value}");
            }
        }
    }
    Ok(0)
}

fn default_text(default: &Option<Vec<f32>>) -> String {
    match default {
        Some(d) if d.len() == 1 => format!("{}", d[0]),
        Some(d) => format!("[{}]", d.iter().map(|n| format!("{n}")).collect::<Vec<_>>().join(", ")),
        None => "0".into(),
    }
}

fn new(project: &Project, look: &str, from: &str, start: bool, json: bool) -> Result<u8> {
    z3d_presets::looks::check_key(look)?;
    let settings = Settings::read(project)?;
    if settings.looks.get(look).is_some_and(|l| l.preset) {
        return Err(format!("`{look}` is a built-in look; name yours differently (it can build on {look} with --from {look})"));
    }
    let file = project.dir.join("assets").join(look_path(look));
    if file.exists() {
        return Err(format!("assets/{} is there already", look_path(look)));
    }
    if !settings.looks.contains(from) {
        return Err(format!("--from {from}: there's no look `{from}` (`z3d look` lists them)"));
    }
    let title: String = look.split(['-', '_']).filter(|w| !w.is_empty()).map(|w| w[..1].to_uppercase() + &w[1..]).collect::<Vec<_>>().join(" ");
    let text = format!(
        r#"# The {title} look: the {from} look with your own changes. The game starts with it when
# z3d.toml's [render] says look = "{look}", and switches to it while running with
# RenderPresets::switch_look("{look}") (or `z3d look use {look}`). It reloads while the game runs.
# `z3d look show {look}` lists every setting with its value; `z3d look effects` the effects.
name = "{title}"
base = "{from}"

# Any render setting, such as:
# bloom = 0.2
# shading = "toon"           # "standard", "toon", "unlit", or your own .wgsl in assets/

# Image effects, in the order they run (built-in ones, or your own shader files):
# effects = ["color_grade", "vignette", "ink"]
#
# [effect.color_grade]
# saturation = 0.6
#
# [effect.ink]               # your own: `z3d look shader looks/{look}/ink.wgsl` makes one
# shader = "looks/{look}/ink.wgsl"

# Values for one level only: [mobile], [handheld], [desktop] or [high].
# [mobile]
# effect.vignette.enabled = false
"#
    );
    fs::create_dir_all(file.parent().expect("in assets/looks")).map_err(|e| format!("Couldn't make {}: {e}", file.display()))?;
    fs::write(&file, text).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    if start {
        set_start_look(project, look)?;
    }
    if json {
        emit(json!({ "event": "look_made", "look": look, "file": format!("assets/{}", look_path(look)), "base": from, "start": start }));
    } else {
        println!("Made assets/{} (builds on {from}).", look_path(look));
        if start {
            println!("The game starts with it now ([render] look = \"{look}\" in z3d.toml).");
        } else {
            println!("Try it while the game runs: z3d look use {look} (add --start to make it the look the game starts with).");
        }
    }
    Ok(0)
}

/// Writes `look = "<look>"` into z3d.toml's [render], keeping the rest as it is.
fn set_start_look(project: &Project, look: &str) -> Result<()> {
    let path = project.dir.join(crate::settings::FILE);
    let text = fs::read_to_string(&path).unwrap_or_default();
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{}: {e}", path.display()))?;
    if !doc.contains_key("render") {
        doc["render"] = toml_edit::table();
    }
    doc["render"]["look"] = toml_edit::value(look);
    fs::write(&path, doc.to_string()).map_err(|e| format!("Couldn't write {}: {e}", path.display()))
}

fn effects(json: bool) -> Result<u8> {
    let params = |key: &str| -> Vec<Value> {
        z3d_presets::effects::builtin_params(key)
            .iter()
            .map(|p| json!({ "name": p.name, "type": p.ty.wgsl(), "default": default_text(&p.default), "about": p.about }))
            .collect()
    };
    let effects: Vec<Value> = EFFECT_KINDS.iter().map(|k| json!({ "effect": k.key, "about": k.about, "stage": k.stage.key(), "values": params(k.key) })).collect();
    let surfaces: Vec<Value> = SURFACE_KINDS.iter().map(|k| json!({ "shading": k.key, "about": k.about, "values": params(k.key) })).collect();
    if json {
        emit(json!({ "event": "look_effects", "effects": effects, "shading": surfaces, "effect_shaders": EFFECT_PRELUDE_DOC, "surface_shaders": SURFACE_PRELUDE_DOC }));
        return Ok(0);
    }
    println!("Image effects (effects = [...], values in [effect.<name>]; `kind` picks one under another name):");
    for effect in &effects {
        println!("\n{} ({} stage): {}", effect["effect"].as_str().unwrap_or(""), effect["stage"].as_str().unwrap_or(""), effect["about"].as_str().unwrap_or(""));
        print_values(&effect["values"]);
    }
    println!("\nSurface lighting (shading = \"...\"; also \"standard\", or your own .wgsl with values in [surface]):");
    for surface in &surfaces {
        println!("\n{}: {}", surface["shading"].as_str().unwrap_or(""), surface["about"].as_str().unwrap_or(""));
        print_values(&surface["values"]);
    }
    println!("\nYour own image effect (a .wgsl file in assets/, `z3d look shader <path>` makes one):\n{EFFECT_PRELUDE_DOC}");
    println!("\nYour own surface lighting (`z3d look shader <path> --surface`):\n{SURFACE_PRELUDE_DOC}");
    Ok(0)
}

fn print_values(values: &Value) {
    for value in values.as_array().into_iter().flatten() {
        println!(
            "    {} = {}  ({})  {}",
            value["name"].as_str().unwrap_or(""),
            value["default"].as_str().unwrap_or(""),
            value["type"].as_str().unwrap_or(""),
            value["about"].as_str().unwrap_or("")
        );
    }
}

const EFFECT_TEMPLATE: &str = r#"// An image effect: `effect` returns the colour of one pixel of the picture. The look runs it
// with `effects = ["NAME"]` and `[effect.NAME] shader = "PATH"`; its values go in that table.
// `z3d look effects` lists what an effect can call; `z3d check` compiles it.
struct Params {
    strength: f32,       // = 0.5  How much of the effect, 0 to 1.
    tint: vec3<f32>,     // = [1.0, 0.85, 0.6]  The colour it tints towards (sRGB).
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let here = color_at(pixel.uv);
    let tinted = to_linear(params.tint) * luminance(here.rgb);
    return vec4<f32>(mix(here.rgb, tinted, params.strength), here.a);
}
"#;

const SURFACE_TEMPLATE: &str = r#"// Surface lighting: `shade` returns the colour of one pixel of a mesh (every mesh with a
// StandardMaterial). The look uses it with `shading = "PATH"`; its values go in [surface].
// `z3d look effects` lists what it gets; `z3d check` compiles it.
struct Params {
    rim: f32,            // = 0.6  Light along the edges facing away from the camera.
    softness: f32,       // = 0.5  How gently light turns to shade, 0 to 1.
}

fn shade(surface: Surface) -> vec4<f32> {
    let lit = smoothstep(0.5 - params.softness * 0.5, 0.5 + params.softness * 0.5, luminance(surface.light));
    let edge = pow(1.0 - max(dot(surface.normal, surface.view), 0.0), 3.0) * params.rim;
    let color = surface.color.rgb * (0.25 + 0.75 * lit) + edge + surface.glow;
    return vec4<f32>(color, surface.color.a);
}
"#;

fn new_shader(project: &Project, path: &str, surface: bool, from: Option<&str>, json: bool) -> Result<u8> {
    if !path.ends_with(".wgsl") {
        return Err(format!("{path}: shader files end in .wgsl (a path in assets/, such as looks/mine/ink.wgsl)"));
    }
    let file = project.dir.join("assets").join(path);
    if file.exists() {
        return Err(format!("assets/{path} is there already"));
    }
    let (code, surface) = match from {
        Some(key) => match (z3d_presets::effects::effect_kind(key), z3d_presets::effects::surface_kind(key)) {
            (Some(kind), _) => (kind.source.to_string(), false),
            (None, Some(kind)) => (kind.source.to_string(), true),
            _ => return Err(format!("--from {key}: there's no built-in effect or surface style of that name (`z3d look effects` lists them)")),
        },
        None if surface => (SURFACE_TEMPLATE.replace("PATH", path), true),
        None => {
            let name = Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("mine").to_string();
            (EFFECT_TEMPLATE.replace("NAME", &name).replace("PATH", path), false)
        }
    };
    fs::create_dir_all(file.parent().expect("in assets/")).map_err(|e| format!("Couldn't make {}: {e}", file.display()))?;
    fs::write(&file, &code).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    let kind = if surface { "surface shader" } else { "image effect" };
    if json {
        emit(json!({ "event": "shader_made", "file": format!("assets/{path}"), "kind": if surface { "surface" } else { "effect" } }));
    } else {
        println!("Made assets/{path}, {kind}.", kind = if surface { "a surface shader" } else { "an image effect" });
        if surface {
            println!("Use it in a look: shading = \"{path}\" (values in [surface]).");
        } else {
            let name = Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("mine");
            println!("Use it in a look: effects = [\"{name}\"] and [effect.{name}] shader = \"{path}\".");
        }
    }
    Ok(0)
}

fn use_look(project: &Project, look: &str, start: bool, json: bool) -> Result<u8> {
    z3d_presets::looks::check_key(look)?;
    let settings = Settings::read(project)?;
    // Checked here first, so a mistake shows with the file it's in.
    with_look(&settings, look)?;
    if start {
        set_start_look(project, look)?;
    }
    let (_, session) = crate::agent::running_game()?;
    session.call("z3d.render_set", Some(json!({ "look": look })))?;
    let started = Instant::now();
    let result = loop {
        let now = session.call("z3d.render", Some(json!({})))?;
        if now["pending_look"].is_null() {
            break now;
        }
        if started.elapsed() > Duration::from_secs(10) {
            return Err(format!("The game hasn't switched to the {look} look after 10 seconds."));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if result["look"].as_str() != Some(look) {
        let why = result["look_errors"][look].as_str().unwrap_or("the game's log says why");
        return Err(format!("The game stayed with the {} look: {why}", result["look"].as_str().unwrap_or("?")));
    }
    if json {
        emit(json!({ "event": "look_used", "look": look, "start": start }));
    } else {
        println!("The game uses the {look} look now{}.", if start { ", and starts with it" } else { "" });
    }
    Ok(0)
}

fn save(project: &Project, look: Option<String>, json: bool) -> Result<u8> {
    let (_, session) = crate::agent::running_game()?;
    let now = session.call("z3d.render", Some(json!({})))?;
    let look = look.or_else(|| now["look"].as_str().map(str::to_string)).ok_or("The game didn't say its look.")?;
    let settings = Settings::read(project)?;
    if settings.looks.get(&look).is_some_and(|l| l.preset) {
        return Err(format!(
            "{look} is a built-in look, which can't change. Make your own on it first (z3d look new mine --from {look} --start, then z3d look use mine) and save into that."
        ));
    }
    let runtime: toml::Table = now["runtime"].as_str().unwrap_or("").parse().map_err(|e| format!("The game's changes: {e}"))?;
    if runtime.is_empty() {
        return Err("There are no changes to save: change settings with `z3d render set <setting> <value>` while the game runs, then save them.".into());
    }
    let relative = format!("assets/{}", look_path(&look));
    let file = project.dir.join(&relative);
    let text = fs::read_to_string(&file).map_err(|_| format!("There's no {relative} (`z3d look new {look}` makes it)."))?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{relative}: {e}"))?;
    let mut written = Vec::new();
    write_values(doc.as_table_mut(), &runtime, "", &mut written);
    // The file must still be a look.
    z3d_presets::LookDef::parse(&look, &doc.to_string()).map_err(|e| format!("{relative} wouldn't be a valid look: {e}"))?;
    let reads = now["look_reads"].as_u64().unwrap_or(0);
    fs::write(&file, doc.to_string()).map_err(|e| format!("Couldn't write {relative}: {e}"))?;
    // The game reads the file again (within a second or so); then the changes are in it.
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        let after = session.call("z3d.render", Some(json!({})))?;
        if after["look_reads"].as_u64().unwrap_or(0) > reads {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // The file has them now: drop them as changes.
    for key in runtime.keys() {
        let _ = session.call("z3d.render_set", Some(json!({ "reset": key })));
    }
    if json {
        emit(json!({ "event": "look_saved", "look": look, "file": relative, "values": written }));
    } else {
        println!("Wrote {} into {relative}:", written.len());
        for line in &written {
            println!("  {line}");
        }
    }
    Ok(0)
}

/// Puts `values` into a look file's table, by path, keeping its comments and layout.
fn write_values(table: &mut toml_edit::Table, values: &toml::Table, prefix: &str, written: &mut Vec<String>) {
    for (key, value) in values {
        let path = if prefix.is_empty() { key.clone() } else { format!("{prefix}.{key}") };
        match value {
            toml::Value::Table(inner) => {
                if !table.get(key).is_some_and(|i| i.is_table_like()) {
                    let mut new = toml_edit::Table::new();
                    new.set_implicit(true);
                    table.insert(key, toml_edit::Item::Table(new));
                }
                match table.get_mut(key) {
                    Some(toml_edit::Item::Table(inner_table)) => write_values(inner_table, inner, &path, written),
                    Some(item) => {
                        if let Some(inline) = item.as_inline_table_mut() {
                            for (k, v) in inner {
                                if let Ok(parsed) = v.to_string().parse::<toml_edit::Value>() {
                                    inline.insert(k, parsed);
                                    written.push(format!("{path}.{k} = {v}"));
                                }
                            }
                        }
                    }
                    None => {}
                }
            }
            other => {
                if let Ok(v) = other.to_string().parse::<toml_edit::Value>() {
                    table.insert(key, toml_edit::Item::Value(v));
                    written.push(format!("{path} = {other}"));
                }
            }
        }
    }
}
