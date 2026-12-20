//! `z3d new`: creating a game project from the built-in template.
//!
//! The template files are compiled into the `z3d` binary, so an installed CLI can create
//! projects without the engine repository around it.

use std::fs;
use std::path::{Path, PathBuf};

use crate::engine::{Engine, Project, Result};

/// One template file: where it goes in the new project, and its contents with
/// `{{placeholders}}` still in place.
struct TemplateFile {
    path: &'static str,
    contents: &'static str,
}

const TEMPLATE: &[TemplateFile] = &[
    TemplateFile {
        path: "Cargo.toml",
        contents: include_str!("../../../templates/game/Cargo.toml.tmpl"),
    },
    TemplateFile {
        path: ".gitignore",
        contents: include_str!("../../../templates/game/gitignore.tmpl"),
    },
    TemplateFile {
        path: "src/lib.rs",
        contents: include_str!("../../../templates/game/src/lib.rs"),
    },
    TemplateFile {
        path: "src/main.rs",
        contents: include_str!("../../../templates/game/src/main.rs"),
    },
    TemplateFile {
        path: "z3d.toml",
        contents: include_str!("../../../templates/game/z3d.toml.tmpl"),
    },
    TemplateFile {
        path: "assets/scenes/main.bsn",
        contents: include_str!("../../../templates/game/assets/scenes/main.bsn"),
    },
];

/// What `z3d new` created.
pub struct Created {
    pub project: Project,
    pub engine: Engine,
    pub patched_crates: usize,
}

/// Creates a game at `path` (a new folder) and links it to the engine.
/// The game is named after the folder.
pub fn create(path: &Path, physics: Option<crate::physics::PhysicsEngine>, look: z3d_presets::Look, raytracing: bool) -> Result<Created> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} doesn't end in a usable folder name.", path.display()))?
        .to_string();
    check_name(&name)?;
    if path.exists() {
        return Err(format!(
            "{} already exists. Choose another name, or remove that folder first.",
            path.display()
        ));
    }

    // Find the engine before writing anything, so a missing engine leaves no half-made project.
    let engine = Engine::locate()?;

    fs::create_dir_all(path).map_err(|e| format!("Couldn't create {}: {e}", path.display()))?;
    let dir = path
        .canonicalize()
        .map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    if let Err(message) = write_template(&dir, &name, &engine.version, physics, look, raytracing) {
        // Only remove what this command created.
        let _ = fs::remove_dir_all(&dir);
        return Err(message);
    }

    let project = Project { dir, name };
    let patched_crates = project.link(&engine)?.patched;
    Ok(Created { project, engine, patched_crates })
}

/// The starter scene's light: a lamp, or for raytraced lighting (which point lights don't
/// take part in) a sun.
fn light(raytracing: bool) -> &'static str {
    if raytracing {
        "DirectionalLight { illuminance: 8000.0 }\n    Transform::from_xyz(4.0, 8.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y)"
    } else {
        "PointLight { intensity: 2000000.0, shadow_maps_enabled: true }\n    Transform::from_xyz(4.0, 8.0, 4.0)"
    }
}

/// z3d.toml's [render] section for a new game.
fn render_section(look: z3d_presets::Look, raytracing: bool) -> String {
    let mut section = format!(
        "[render]\n\
         # How the game looks: \"pixel\", \"hd2d\", \"toon\", \"realistic\", or a look of\n\
         # your own in assets/looks/ (`z3d look new <name> --from toon` makes one: its own settings,\n\
         # image effects and shaders; `z3d look` lists them). The look sets every render setting;\n\
         # each platform's budget caps the quality (phones \"mobile\", computers\n\
         # \"desktop\"), and the game lowers it while running when frames are slow. Set a setting\n\
         # here to fix it, such as `render_scale = 0.75` or `shadows = {{ map_size = 4096 }}`; set one\n\
         # for a level only in [render.mobile] and the like. `z3d render` lists every setting.\n\
         look = \"{}\"\n\
         # The frame rate: \"display\" (the screen's, 60 on phones: quality adapts to hold it), \"max\"\n\
         # (as fast as the device can, quality as set), or a number (a cap; with vsync = false it\n\
         # can be above the screen's). Pin the quality with level = \"high\" (or another level).\n\
         # target_fps = \"display\"\n",
        look.key()
    );
    if look.is_2d() {
        section.push_str(
            "# A 2D game: 3D drawing (lit 3D materials, 3D lights, glTF models) isn't built in, which\n\
             # makes the game smaller. Set 3d = true to draw 3D things too.\n\
             3d = false\n",
        );
    }
    if raytracing {
        section.push_str(if look.raytraces() {
            "# Raytraced lighting, at the desktop and high levels, on GPUs that can raytrace (elsewhere the\n\
             # game warns once and draws without it). It comes from suns (DirectionalLight), glowing\n\
             # surfaces and environment maps; point and spot lights don't take part.\n\
             raytracing = true\n"
        } else {
            "# Raytraced lighting: this look doesn't draw it (the realistic look does), so the game warns\n\
             # once and draws without it.\n\
             raytracing = true\n"
        });
    } else if look.raytraces() {
        section.push_str(
            "# Raytraced lighting, on GPUs that can raytrace (elsewhere the game warns once and draws\n\
             # without it): lit by suns, glowing surfaces and environment maps, not point lights.\n\
             # raytracing = true\n",
        );
    }
    section
}

/// The 2D starter scene, for the 2D looks: sized in pixels for the look's screen (pixel art
/// draws a small canvas scaled up).
const MAIN_2D: &str = include_str!("../../../templates/game/assets/scenes/main_2d.bsn");

/// Pixels in a metre in a new 2D game: what its physics' length unit is.
fn pixels_per_metre(look: z3d_presets::Look) -> f32 {
    if look == z3d_presets::Look::Pixel { 25.0 } else { 100.0 }
}

fn scene_2d(look: z3d_presets::Look) -> String {
    let s = pixels_per_metre(look) / 100.0;
    let n = |v: f32| format!("{:.1}", v * s);
    MAIN_2D
        .replace("{{floor_w}}", &n(600.0))
        .replace("{{floor_h}}", &n(20.0))
        .replace("{{floor_hw}}", &n(300.0))
        .replace("{{floor_hh}}", &n(10.0))
        .replace("{{floor_y}}", &n(-200.0))
        .replace("{{ball_r}}", &n(25.0))
        .replace("{{ball_x}}", &n(150.0))
        .replace("{{ball_y}}", &n(200.0))
        .replace("{{square}}", &n(100.0))
        .replace("{{square_y}}", &n(-110.0))
}

/// A starter scene without physics (`--physics none`): no bodies or colliders, which would
/// load and do nothing, and the ball resting on the floor instead of dropping onto it.
fn without_physics(scene: &str, two_d: bool, look: z3d_presets::Look) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in scene.lines() {
        let trimmed = line.trim();
        // The 3D floor's collider child, comments and all.
        if trimmed == "Children [" && !skipping && out.ends_with("MeshMaterial3d(Color::srgb(0.22, 0.23, 0.26))\n") {
            skipping = true;
            continue;
        }
        if skipping {
            if trimmed == "]" {
                skipping = false;
            }
            continue;
        }
        if ["RigidBody::", "Collider::", "Restitution("].iter().any(|p| trimmed.starts_with(p)) || trimmed.starts_with("// A collider without a RigidBody") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    let resting = if two_d {
        let s = pixels_per_metre(look) / 100.0;
        (format!("Transform::from_xyz({:.1}, {:.1}, 0.0)", 150.0 * s, 200.0 * s), format!("Transform::from_xyz({:.1}, {:.1}, 0.0)", 150.0 * s, -165.0 * s))
    } else {
        ("Transform::from_xyz(1.5, 3.0, 0.8)".to_string(), "Transform::from_xyz(1.5, 0.25, 0.8)".to_string())
    };
    out.replace(&resting.0, &resting.1).replace("and a ball dropping onto it", "and a ball beside it")
}

fn write_template(dir: &Path, name: &str, engine_version: &str, physics: Option<crate::physics::PhysicsEngine>, look: z3d_presets::Look, raytracing: bool) -> Result<()> {
    let two_d = look.is_2d();
    if two_d && let Some(engine @ (crate::physics::PhysicsEngine::Jolt | crate::physics::PhysicsEngine::Physx)) = physics {
        return Err(format!(
            "{} is 3D only, and the {} look makes a 2D game: use --physics rapier (the default for 2D), or a 3D look.",
            engine.name(),
            look.key()
        ));
    }
    if !two_d && physics == Some(crate::physics::PhysicsEngine::Rapier) {
        return Err(format!(
            "Rapier is for 2D games, and the {} look makes a 3D game: use --physics jolt (the default for 3D) or physx, or a 2D look (pixel, hd2d).",
            look.key()
        ));
    }
    let scene_2d = scene_2d(look);
    for file in TEMPLATE {
        let source = if two_d && file.path == "assets/scenes/main.bsn" { scene_2d.as_str() } else { file.contents };
        let source = if physics.is_none() && file.path == "assets/scenes/main.bsn" { without_physics(source, two_d, look) } else { source.to_string() };
        let source = if physics.is_none() { source.replace("and a ball dropping onto it", "and a ball beside it") } else { source };
        let mut contents = source
            .replace("{{summary}}", if two_d { "a square turning above a floor, and a ball dropping onto it" } else { "a lit cube turning on a floor, and a ball dropping onto it" })
            .replace("{{spin_doc}}", if two_d { "around its centre" } else { "around its vertical axis" })
            .replace("{{spin_axis}}", if two_d { "z" } else { "y" })
            .replace("{{name}}", name)
            .replace("{{display_name}}", &crate::export::title_case(name))
            .replace("{{crate_name}}", &name.replace('-', "_"))
            .replace("{{engine_version}}", engine_version)
            .replace("{{physics}}", &crate::physics::template_section(physics, two_d.then(|| pixels_per_metre(look))))
            .replace("{{render}}", render_section(look, raytracing).trim_end())
            .replace("{{light}}", light(raytracing && look.raytraces()));
        if file.path == "Cargo.toml" {
            // The physics engine's feature (and raytracing's), as z3d keeps them in step with
            // z3d.toml.
            let dimensions = if two_d { 2 } else { 3 };
            let mut features: Vec<&str> = physics.map(|engine| crate::physics::PhysicsSettings { engine, dimensions, ..Default::default() }.feature()).into_iter().collect();
            if !two_d {
                features.push(crate::physics::THREE_D);
            }
            if raytracing && look.raytraces() {
                features.push(crate::physics::RAYTRACED);
            }
            if let Some(updated) = crate::physics::with_features(&contents, &features)? {
                contents = updated;
            }
        }
        let target: PathBuf = dir.join(file.path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
        }
        fs::write(&target, contents)
            .map_err(|e| format!("Couldn't write {}: {e}", target.display()))?;
    }
    // The packs' plugins (none yet; `z3d pack add` rewrites it).
    let packs = dir.join(crate::packs::PACKS_RS);
    fs::write(&packs, crate::packs::packs_rs(&[])).map_err(|e| format!("Couldn't write {}: {e}", packs.display()))?;
    // Instructions for coding agents: AGENTS.md and the skills.
    crate::skills::write_new(dir, &crate::export::title_case(name))
}

/// Names that can't be used for a game: Rust keywords, crates every game already depends
/// on or that Rust reserves, and folder names Windows doesn't allow.
const RESERVED: &[&str] = &[
    // Rust keywords, including reserved ones.
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue",
    "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen",
    "if", "impl", "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override",
    "priv", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true",
    "try", "type", "typeof", "unsafe", "unsized", "use", "virtual", "where", "while",
    "yield",
    // Crates Rust reserves, and crates every game depends on.
    "std", "core", "alloc", "proc_macro", "test", "z3d_engine", "bevy",
    // Folder names Windows doesn't allow.
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
    "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Checks that `name` works as both a folder name and a Cargo package name.
pub fn check_name(name: &str) -> Result<()> {
    let explain = "Use letters, digits, `-` and `_`, starting with a letter, for example `my-game`.";
    let Some(first) = name.chars().next() else {
        return Err(format!("The game needs a name. {explain}"));
    };
    if !first.is_ascii_alphabetic() {
        return Err(format!("`{name}` can't be used: it must start with a letter. {explain}"));
    }
    if let Some(bad) = name.chars().find(|c| !(c.is_ascii_alphanumeric() || *c == '-' || *c == '_')) {
        return Err(format!("`{name}` can't be used: it contains `{bad}`. {explain}"));
    }
    if name.len() > 64 {
        return Err(format!("`{name}` is too long: keep it to 64 characters or fewer."));
    }
    let normalized = name.to_ascii_lowercase().replace('-', "_");
    if RESERVED.contains(&normalized.as_str()) {
        return Err(format!(
            "`{name}` can't be used: it's reserved by Rust, by the engine or by Windows. \
             Choose another name, for example `my-{name}`."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_name;

    #[test]
    fn accepts_ordinary_names() {
        for name in ["my-game", "space_shooter", "Game2", "a"] {
            assert!(check_name(name).is_ok(), "{name} should be accepted");
        }
    }

    #[test]
    fn rejects_unusable_names() {
        for name in [
            "", "2game", "-game", "_game", "my game", "my.game", "über", "game/level",
            "self", "Bevy", "z3d-engine", "test", "CON", "nul",
        ] {
            assert!(check_name(name).is_err(), "{name:?} should be rejected");
        }
        assert!(check_name(&"a".repeat(65)).is_err());
    }

    #[test]
    fn template_placeholders_are_known() {
        for file in super::TEMPLATE {
            let filled = file
                .contents
                .replace("{{name}}", "x")
                .replace("{{display_name}}", "X")
                .replace("{{crate_name}}", "x")
                .replace("{{engine_version}}", "0.0.0")
                .replace("{{physics}}", "")
                .replace("{{render}}", "")
                .replace("{{light}}", "")
                .replace("{{summary}}", "")
                .replace("{{spin_doc}}", "")
                .replace("{{spin_axis}}", "y");
            assert!(!filled.contains("{{"), "{} has an unknown placeholder", file.path);
        }
        for look in [z3d_presets::Look::Pixel, z3d_presets::Look::Hd2d] {
            assert!(!super::scene_2d(look).contains("{{"), "the 2D scene has an unknown placeholder");
        }
        // Without physics: no physics components, and both scenes still parse.
        for (scene, two_d) in [(super::TEMPLATE[5].contents.replace("{{light}}", "PointLight"), false), (super::scene_2d(z3d_presets::Look::Hd2d), true)] {
            let bare = super::without_physics(&scene, two_d, z3d_presets::Look::Hd2d);
            assert!(!bare.contains("Collider") && !bare.contains("RigidBody") && !bare.contains("Restitution"), "{bare}");
            assert!(bare.contains("ball beside it") && bare.contains("#Ball"), "{bare}");
            z3d_bsn::parse(&bare).unwrap();
        }
    }
}
