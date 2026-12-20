//! The game's physics engine, as z3d.toml's `[physics]` picks it.
//!
//! Only the engine a game picks is built into it: it's a feature of `z3d_engine`
//! (`jolt`, `physx` or `rapier2d`). z3d keeps the game's Cargo.toml in step with z3d.toml
//! before every build, so the game also builds the same way with Cargo alone.

use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::json;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Value};

use crate::download;
use crate::engine::{Engine, Project, Result};
use crate::run::emit;
use crate::settings::Settings;

/// `[physics]` in z3d.toml. The engine reads the same settings
/// (`z3d_physics::PhysicsSettings`); the two must accept the same ones.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(from = "RawSettings")]
pub struct PhysicsSettings {
    /// Left out of z3d.toml, it's Jolt for a 3D game and Rapier for a 2D one.
    pub engine: PhysicsEngine,
    pub dimensions: u8,
    pub gravity: Option<[f32; 3]>,
    pub steps_per_second: u32,
    pub length_unit: f32,
    pub gpu: PhysicsGpu,
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        PhysicsSettings {
            engine: PhysicsEngine::Jolt,
            dimensions: 3,
            gravity: None,
            steps_per_second: 60,
            length_unit: 1.0,
            gpu: PhysicsGpu::Off,
        }
    }
}

/// `[physics]` as it's written: `engine` may be left out.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawSettings {
    engine: Option<PhysicsEngine>,
    dimensions: u8,
    gravity: Option<[f32; 3]>,
    steps_per_second: u32,
    length_unit: f32,
    gpu: PhysicsGpu,
}

impl Default for RawSettings {
    fn default() -> Self {
        let PhysicsSettings { dimensions, gravity, steps_per_second, length_unit, gpu, .. } = PhysicsSettings::default();
        RawSettings { engine: None, dimensions, gravity, steps_per_second, length_unit, gpu }
    }
}

impl From<RawSettings> for PhysicsSettings {
    fn from(raw: RawSettings) -> Self {
        PhysicsSettings {
            engine: raw.engine.unwrap_or(PhysicsEngine::default_for(raw.dimensions)),
            dimensions: raw.dimensions,
            gravity: raw.gravity,
            steps_per_second: raw.steps_per_second,
            length_unit: raw.length_unit,
            gpu: raw.gpu,
        }
    }
}

/// `[physics] gpu`: whether PhysX simulates on an NVIDIA graphics card (the engine's
/// `z3d_physics::PhysicsGpu`). Off unless a game asks.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum PhysicsGpu {
    #[default]
    Off,
    Auto,
    On,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PhysicsEngine {
    Jolt,
    Physx,
    Rapier,
}

impl PhysicsEngine {
    pub fn name(self) -> &'static str {
        match self {
            PhysicsEngine::Jolt => "Jolt",
            PhysicsEngine::Physx => "PhysX",
            PhysicsEngine::Rapier => "Rapier",
        }
    }

    /// The value z3d.toml uses.
    pub fn key(self) -> &'static str {
        match self {
            PhysicsEngine::Jolt => "jolt",
            PhysicsEngine::Physx => "physx",
            PhysicsEngine::Rapier => "rapier",
        }
    }

    /// The engine a game gets when none is named: Jolt in 3D, Rapier in 2D.
    pub fn default_for(dimensions: u8) -> PhysicsEngine {
        if dimensions == 2 { PhysicsEngine::Rapier } else { PhysicsEngine::Jolt }
    }
}

/// `z3d new --physics`: an engine, or none. Left out, a 3D game gets Jolt and a 2D game Rapier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Choice {
    Jolt,
    Physx,
    Rapier,
    None,
}

impl Choice {
    /// The engine picked for a game with these dimensions (`None`: no physics), `choice`
    /// left out meaning the default for them.
    pub fn engine(choice: Option<Choice>, dimensions: u8) -> Option<PhysicsEngine> {
        match choice {
            None => Some(PhysicsEngine::default_for(dimensions)),
            Some(Choice::Jolt) => Some(PhysicsEngine::Jolt),
            Some(Choice::Physx) => Some(PhysicsEngine::Physx),
            Some(Choice::Rapier) => Some(PhysicsEngine::Rapier),
            Some(Choice::None) => None,
        }
    }
}

/// Every `z3d_engine` feature that picks a physics engine.
pub const FEATURES: [&str; 3] = ["jolt", "physx", "rapier2d"];

/// The `z3d_engine` feature for 3D drawing, on unless z3d.toml's [render] says `3d = false`.
pub const THREE_D: &str = "3d";

/// The `z3d_engine` feature for raytraced lighting (`raytracing = true` in `[render]` or one of the
/// game's looks).
pub const RAYTRACED: &str = "raytraced";

/// The `z3d_engine` feature for word lists for line breaks in scripts written without spaces.
pub const COMPLEX_SCRIPTS: &str = "complex_scripts";

/// The `z3d_engine` feature for navigation (Recast and Detour).
pub const NAVIGATION: &str = "navigation";

/// The `z3d_engine` feature for terrain (the Terrain3D port).
pub const TERRAIN: &str = "terrain";

/// The `z3d_engine` feature for cloth.
pub const CLOTH: &str = "cloth";

/// The `z3d_engine` features z3d.toml picks: the physics engine's, 3D drawing (unless
/// `[render] 3d = false`), raytracing when `[render]` or one of the game's looks turns it on, and word lists for
/// `[text] complex_scripts`.
pub fn wanted_features(settings: &Settings) -> Vec<&'static str> {
    let mut wanted: Vec<&'static str> = settings.physics.as_ref().map(PhysicsSettings::feature).into_iter().collect();
    if settings.render_config().map_or(true, |render| !render.without_3d) {
        wanted.push(THREE_D);
    }
    if crate::looks::any_raytraces(settings) {
        wanted.push(RAYTRACED);
    }
    if settings.text.as_ref().and_then(|t| t.get("complex_scripts")).and_then(toml::Value::as_bool) == Some(true) {
        wanted.push(COMPLEX_SCRIPTS);
    }
    if settings.navigation.is_some() {
        wanted.push(NAVIGATION);
    }
    if settings.terrain.is_some() {
        wanted.push(TERRAIN);
    }
    if settings.cloth.is_some() {
        wanted.push(CLOTH);
    }
    wanted
}

/// Shown whenever a game picks PhysX.
pub const PHYSX_NOTICE: &str = "PhysX is NVIDIA's physics engine. Its GPU features (GPU rigid bodies, cloth, soft bodies \
     and fluids) need an NVIDIA graphics card with CUDA, on Windows or Linux; everywhere else PhysX runs on the CPU only, \
     where Jolt (the default, engine = \"jolt\") is usually the better choice. NVIDIA supports PhysX officially on Windows and Linux \
     only; z3d also builds its CPU part for macOS.";

impl PhysicsSettings {
    /// Whether the settings make sense, saying what's wrong when they don't.
    pub fn check(&self) -> std::result::Result<(), String> {
        if !matches!(self.dimensions, 2 | 3) {
            return Err(format!("[physics] dimensions is {}; it's 2 or 3.", self.dimensions));
        }
        if self.dimensions == 2 && matches!(self.engine, PhysicsEngine::Jolt | PhysicsEngine::Physx) {
            return Err(format!("[physics] {} is 3D only; 2D games use engine = \"rapier\".", self.engine.name()));
        }
        if self.dimensions == 3 && self.engine == PhysicsEngine::Rapier {
            return Err("[physics] Rapier is for 2D games (dimensions = 2); 3D games use engine = \"jolt\" or \"physx\".".into());
        }
        if !(1..=1000).contains(&self.steps_per_second) {
            return Err(format!("[physics] steps_per_second is {}; it's from 1 to 1000.", self.steps_per_second));
        }
        if !(self.length_unit > 0.0 && self.length_unit.is_finite()) {
            return Err("[physics] length_unit must be more than 0.".into());
        }
        if self.gpu == PhysicsGpu::On && self.engine != PhysicsEngine::Physx {
            return Err(format!(
                "[physics] gpu = \"on\" is for engine = \"physx\": {} runs on the CPU. Take the line out, or pick PhysX.",
                self.engine.name()
            ));
        }
        Ok(())
    }

    /// The `z3d_engine` feature that builds this engine in.
    pub fn feature(&self) -> &'static str {
        match self.engine {
            PhysicsEngine::Jolt => "jolt",
            PhysicsEngine::Physx => "physx",
            PhysicsEngine::Rapier => "rapier2d",
        }
    }
}

/// The `[physics]` section `z3d new` writes, for an engine (none: no section).
pub fn template_section(engine: Option<PhysicsEngine>, two_d: Option<f32>) -> String {
    match engine {
        None => "# No physics engine. To add one, add a [physics] section: see z3d new --help.\n".into(),
        Some(engine) => {
            let mut section = format!(
                "[physics]\n\
                 # The physics engine. 3D games: \"jolt\" (the default) or \"physx\". 2D games: \"rapier\".\n\
                 # z3d builds in only the one picked.\n\
                 engine = \"{}\"\n\
                 # 2 or 3.\n\
                 dimensions = {}\n",
                engine.key(),
                if two_d.is_some() { 2 } else { 3 }
            );
            if engine == PhysicsEngine::Physx {
                section.push_str(
                    "# Physics on an NVIDIA graphics card (Windows PCs): \"off\" (the default), \"auto\" (when the PC\n\
                     # has one, otherwise the CPU) or \"on\" (auto, with a warning when it can't). It pays off\n\
                     # with thousands of moving bodies; small scenes are faster on the CPU.\n\
                     # gpu = \"auto\"\n",
                );
            }
            if let Some(unit) = two_d {
                section.push_str(&format!(
                    "# Pixels in a metre: physics' sizes, speeds and gravity (9.81 m/s² down) are in pixels.\n\
                     length_unit = {unit:.1}\n"
                ));
            }
            section
        }
    }
}

/// A library z3d builds from C/C++ source with the game (a physics engine, SDL's controller
/// code): where its source comes from and what of it is kept.
pub struct CppSource {
    /// Its folder in ~/.z3d/<area>.
    pub key: &'static str,
    pub name: &'static str,
    /// The variable telling the engine's build where the source is.
    pub variable: &'static str,
    /// A file that's there once the source is in place.
    pub marker: &'static str,
    /// What's kept from the archive's top folder (the rest, such as samples, goes).
    pub keep: &'static [&'static str],
}

const JOLT_SOURCE: CppSource =
    CppSource { key: "jolt", name: "Jolt Physics", variable: "Z3D_JOLT_DIR", marker: "Jolt/Jolt.h", keep: &["Jolt", "LICENSE"] };
const PHYSX_SOURCE: CppSource = CppSource {
    key: "physx",
    name: "NVIDIA PhysX",
    variable: "Z3D_PHYSX_DIR",
    marker: "physx/include/PxPhysicsAPI.h",
    keep: &["physx/include", "physx/source", "physx/LICENSE.md", "physx/version.txt"],
};

/// Physics engines built from C++ source need it on this computer: downloads it the first time
/// (keeping only what builds need). Returns the environment variable that tells the engine's
/// build where it is.
pub fn ensure_source(engine: &Engine, physics: &PhysicsSettings, json: bool) -> Result<Option<(&'static str, PathBuf)>> {
    let pins = crate::toolchain::Toolchain::load(engine)?;
    let (source, tool) = match physics.engine {
        PhysicsEngine::Jolt => (&JOLT_SOURCE, pins.physics.jolt),
        PhysicsEngine::Physx => (&PHYSX_SOURCE, pins.physics.physx),
        _ => return Ok(None),
    };
    let tool = tool.ok_or_else(|| format!("The engine's toolchain.toml lists no {} version.", source.name))?;
    Ok(Some((source.variable, fetch_source(source, &tool, "physics", json)?)))
}

/// A library's source in ~/.z3d/<area>/<key>/<version>: downloaded the first time (keeping
/// only what builds need).
pub fn fetch_source(source: &CppSource, tool: &crate::toolchain::Tool, area: &str, json: bool) -> Result<PathBuf> {
    let name = source.name;
    let home = download::z3d_home()?.join(area).join(source.key);
    let dir = home.join(&tool.version);
    if dir.join(source.marker).is_file() {
        return Ok(dir);
    }
    let _lock = download::lock(&home, json)?;
    if dir.join(source.marker).is_file() {
        return Ok(dir);
    }
    let what = format!("{name} {}'s source", tool.version);
    if json {
        emit(json!({ "event": "download", "what": what }));
    } else {
        eprintln!("Downloading {what}, once for this version...");
    }
    let download = tool.download().ok_or_else(|| format!("toolchain.toml has no {name} download."))?;
    let archive = download::fetch(&download, &home.join("downloads"), &what, json)?;
    let unpacked = home.join(format!("{}.unpacked", tool.version));
    download::unpack(&archive, &unpacked)?;
    // The archive holds one top folder with samples, tests and more; builds need only part.
    let top = fs::read_dir(&unpacked)
        .map_err(|e| format!("Couldn't read {}: {e}", unpacked.display()))?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.join(source.marker).is_file())
        .ok_or_else(|| format!("{what} isn't laid out as expected (no {}).", source.marker))?;
    let staging = home.join(format!("{}.staging", tool.version));
    let _ = fs::remove_dir_all(&staging);
    for part in source.keep {
        let to = staging.join(part);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
        }
        fs::rename(top.join(part), &to).map_err(|e| format!("Couldn't move {name}'s {part}: {e}"))?;
    }
    let _ = fs::remove_dir_all(&dir);
    fs::rename(&staging, &dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    let _ = fs::remove_dir_all(&unpacked);
    let _ = fs::remove_file(&archive);
    if !json {
        eprintln!("{name}'s source is in {}.", dir.display());
    }
    Ok(dir)
}

/// NVIDIA's GPU library for PhysX, which a PhysX game loads when it starts to run physics on an
/// NVIDIA graphics card (Windows PCs with x86-64 processors; see z3d_physx_sys's build.rs).
pub const PHYSX_GPU_LIBRARY: &str = "PhysXGpu_64.dll";

/// Where z3d keeps NVIDIA's GPU library for the PhysX version the engine uses:
/// `~/.z3d/physics/physx/<version>/gpu/windows-x64/PhysXGpu_64.dll`. `None` when it isn't
/// there (PhysX games then run on the CPU). It's built from PhysX's source with NVIDIA's CUDA
/// toolkit, with the same settings as z3d's PhysX, so the two fit together.
pub fn physx_gpu_library() -> Option<PathBuf> {
    let engine = Engine::find().ok()?;
    let version = crate::toolchain::Toolchain::load(&engine).ok()?.physics.physx?.version;
    let library = download::z3d_home().ok()?.join("physics/physx").join(version).join("gpu/windows-x64").join(PHYSX_GPU_LIBRARY);
    library.is_file().then_some(library)
}

/// Whether a game's settings have PhysX try a graphics card (`[physics] gpu` is "auto" or "on").
pub fn wants_physx_gpu(settings: &Settings) -> bool {
    settings.physics.as_ref().is_some_and(|physics| physics.engine == PhysicsEngine::Physx && physics.gpu != PhysicsGpu::Off)
}

/// `z3d setup jolt` or `z3d setup physx`: the engine's source now, rather than on the first
/// build that needs it.
pub fn setup_source(physics_engine: PhysicsEngine, json: bool) -> Result<u8> {
    let engine = Engine::locate()?;
    let physics = PhysicsSettings { engine: physics_engine, ..Default::default() };
    let (_, dir) = ensure_source(&engine, &physics, json)?.ok_or_else(|| format!("{} isn't built from source.", physics_engine.name()))?;
    if json {
        emit(json!({ "event": "setup", "what": physics_engine.key(), "path": dir }));
    } else {
        println!("{}'s source is ready in {}.", physics_engine.name(), dir.display());
    }
    Ok(0)
}

/// Makes the game's Cargo.toml turn on the physics engine z3d.toml picks (and no other), and
/// raytracing when `[render]` turns it on. Returns whether it changed the file. Prints the
/// PhysX notice when the game switched to PhysX.
pub fn sync_cargo_features(project: &Project, settings: &Settings, json: bool) -> Result<bool> {
    let path = project.dir.join("Cargo.toml");
    let text = fs::read_to_string(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    let wanted = wanted_features(settings);
    let Some(updated) = with_features(&text, &wanted).map_err(|e| format!("{}: {e}", path.display()))? else {
        return Ok(false);
    };
    fs::write(&path, updated).map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    let mut what = match &settings.physics {
        Some(physics) => format!("the {} physics engine ({}D)", physics.engine.name(), physics.dimensions),
        None => "no physics engine".to_string(),
    };
    what.push_str(if wanted.contains(&THREE_D) { ", 3D drawing" } else { ", 2D drawing only" });
    if wanted.contains(&RAYTRACED) {
        what.push_str(", raytraced lighting");
    }
    if wanted.contains(&COMPLEX_SCRIPTS) {
        what.push_str(", word lists for line breaks");
    }
    if wanted.contains(&NAVIGATION) {
        what.push_str(", navigation");
    }
    if wanted.contains(&TERRAIN) {
        what.push_str(", terrain");
    }
    if wanted.contains(&CLOTH) {
        what.push_str(", cloth");
    }
    if json {
        emit(json!({ "event": "engine_features", "engine": settings.physics.as_ref().map(|p| p.engine.key()), "features": wanted }));
    } else {
        eprintln!("z3d.toml picks {what}: updated z3d_engine's features in Cargo.toml.");
    }
    if let Some(physics) = &settings.physics {
        notices(physics, json);
    }
    Ok(true)
}

/// What a game's physics engine choice means for it, said whenever it matters: PhysX's
/// NVIDIA-only features.
pub fn notices(physics: &PhysicsSettings, json: bool) {
    if physics.engine == PhysicsEngine::Physx {
        if json {
            emit(json!({ "event": "notice", "kind": "physx_nvidia", "message": PHYSX_NOTICE }));
        } else {
            eprintln!("Note: {PHYSX_NOTICE}");
        }
    }
}

/// Cargo.toml's text with the `z3d_engine` features z3d manages (physics engines, raytracing)
/// set to `wanted` (the game's other features kept), or `None` when they already are.
pub fn with_features(text: &str, wanted: &[&str]) -> std::result::Result<Option<String>, String> {
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("isn't valid TOML: {e}"))?;
    let Some(dependency) = doc.get_mut("dependencies").and_then(|d| d.get_mut("z3d_engine")) else {
        return Err("has no z3d_engine dependency".into());
    };
    let current: Vec<String> = features(dependency);
    let managed = |feature: &str| FEATURES.contains(&feature) || [THREE_D, RAYTRACED, COMPLEX_SCRIPTS, NAVIGATION, TERRAIN, CLOTH].contains(&feature);
    let mut new: Vec<String> = current.iter().filter(|f| !managed(f)).cloned().collect();
    new.extend(wanted.iter().map(|f| f.to_string()));
    if new == current {
        return Ok(None);
    }
    let array = Array::from_iter(new.iter().map(String::as_str));
    match dependency {
        Item::Value(Value::String(version)) => {
            let version = version.value().clone();
            if new.is_empty() {
                return Ok(None);
            }
            let mut table = InlineTable::new();
            table.insert("version", version.into());
            table.insert("features", Value::Array(array));
            *dependency = Item::Value(Value::InlineTable(table));
        }
        Item::Value(Value::InlineTable(table)) => {
            if new.is_empty() {
                table.remove("features");
                // Back to the short form when only the version is left.
                if table.len() == 1
                    && let Some(version) = table.get("version").and_then(|v| v.as_str()).map(str::to_string)
                {
                    *dependency = Item::Value(version.into());
                }
            } else {
                table.insert("features", Value::Array(array));
            }
        }
        Item::Table(table) => {
            if new.is_empty() {
                table.remove("features");
            } else {
                table.insert("features", toml_edit::value(array));
            }
        }
        _ => return Err("z3d_engine's dependency isn't in a form z3d can update".into()),
    }
    Ok(Some(doc.to_string()))
}

fn features(dependency: &Item) -> Vec<String> {
    dependency
        .get("features")
        .and_then(|f| f.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jolt_version_matches_the_bindings() {
        let pins = crate::toolchain::Toolchain::parse(include_str!("../../../toolchain.toml")).unwrap();
        let version = pins.physics.jolt.unwrap().version;
        let build = include_str!("../../z3d_jolt_sys/build.rs");
        assert!(build.contains(&format!("const JOLT_VERSION: &str = \"{version}\";")), "toolchain.toml's Jolt {version} isn't the bindings'");
    }

    #[test]
    fn physx_version_matches_the_bindings() {
        let pins = crate::toolchain::Toolchain::parse(include_str!("../../../toolchain.toml")).unwrap();
        let version = pins.physics.physx.unwrap().version;
        let build = include_str!("../../z3d_physx_sys/build.rs");
        assert!(build.contains(&format!("const PHYSX_VERSION: &str = \"{version}\";")), "toolchain.toml's PhysX {version} isn't the bindings'");
    }

    const MANIFEST: &str = "[package]\nname = \"g\"\n\n[dependencies]\n# The engine.\nz3d_engine = \"0.1.0\"\n";

    #[test]
    fn cargo_features_follow_the_physics_engine() {
        let with_jolt = with_features(MANIFEST, &["jolt"]).unwrap().unwrap();
        assert!(with_jolt.contains("z3d_engine = { version = \"0.1.0\", features = [\"jolt\"] }"), "{with_jolt}");
        assert!(with_jolt.contains("# The engine."), "comments stay");
        assert_eq!(with_features(&with_jolt, &["jolt"]).unwrap(), None, "already right");
        let switched = with_features(&with_jolt, &["rapier2d"]).unwrap().unwrap();
        assert!(switched.contains("features = [\"rapier2d\"]") && !switched.contains("jolt"), "{switched}");
        let none = with_features(&switched, &[]).unwrap().unwrap();
        assert!(none.contains("z3d_engine = \"0.1.0\""), "{none}");
        assert_eq!(with_features(MANIFEST, &[]).unwrap(), None);
        let own = "[dependencies]\nz3d_engine = { version = \"0.1.0\", features = [\"dev\", \"jolt\"] }\n";
        let kept = with_features(own, &["physx"]).unwrap().unwrap();
        assert!(kept.contains("features = [\"dev\", \"physx\"]"), "the game's own features stay: {kept}");
        let raytraced = with_features(&kept, &["physx", RAYTRACED]).unwrap().unwrap();
        assert!(raytraced.contains("features = [\"dev\", \"physx\", \"raytraced\"]"), "{raytraced}");
        let not = with_features(&raytraced, &["physx"]).unwrap().unwrap();
        assert!(not.contains("features = [\"dev\", \"physx\"]"), "{not}");
        let words = with_features(&not, &["physx", COMPLEX_SCRIPTS]).unwrap().unwrap();
        assert!(words.contains("\"complex_scripts\"]"), "{words}");
        assert!(with_features(&words, &["physx"]).unwrap().unwrap().contains("features = [\"dev\", \"physx\"]"));
        let terrain = with_features(&words, &["physx", TERRAIN]).unwrap().unwrap();
        assert!(terrain.contains("features = [\"dev\", \"physx\", \"terrain\"]"), "{terrain}");
        assert!(with_features(&terrain, &["physx"]).unwrap().unwrap().contains("features = [\"dev\", \"physx\"]"));
    }

    #[test]
    fn a_terrain_table_turns_terrain_on() {
        let settings: Settings = toml::from_str("[terrain]\n").unwrap();
        assert!(wanted_features(&settings).contains(&TERRAIN));
        let settings: Settings = toml::from_str("[terrain]\ntarget = \"Player\"\n").unwrap();
        assert!(wanted_features(&settings).contains(&TERRAIN));
        let without: Settings = toml::from_str("").unwrap();
        assert!(!wanted_features(&without).contains(&TERRAIN));
    }

    #[test]
    fn settings_are_checked() {
        let read = |text: &str| -> std::result::Result<PhysicsSettings, String> {
            let settings: PhysicsSettings = toml::from_str(text).map_err(|e| e.to_string())?;
            settings.check().map(|()| settings)
        };
        assert_eq!(read("").unwrap().feature(), "jolt");
        assert_eq!(read("dimensions = 2").unwrap().feature(), "rapier2d");
        assert_eq!(read("engine = \"rapier\"\ndimensions = 2").unwrap().feature(), "rapier2d");
        assert!(read("engine = \"rapier\"").unwrap_err().contains("Rapier is for 2D games"));
        assert!(read("engine = \"jolt\"\ndimensions = 2").unwrap_err().contains("3D only"));
        assert_eq!(read("engine = \"physx\"").unwrap().feature(), "physx");
        assert!(read("dimensions = 1").unwrap_err().contains("2 or 3"));
        assert!(read("engine = \"bullet\"").unwrap_err().contains("jolt"));
        assert!(read("engine = \"avian\"").is_err());
    }
}
