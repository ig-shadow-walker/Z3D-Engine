//! Which of Bevy's types an exported game keeps registered for reflection.
//!
//! Every Bevy type registers itself for reflection (scene files, saves and glTF models find
//! types through it), and registering a type keeps all of its reflection code in the game.
//! Exported games keep only the Bevy types they use: those named in their scene, animation
//! and effect files and in the text of their code, those z3d.toml's `[export] keep_types`
//! lists, and what glTF models need when the game has models. That makes a game about a
//! fifth smaller. The Bevy fork's reflection derive does the rest (`crates/bevy_reflect/
//! derive/src/z3d_keep.rs`): with `--cfg z3d_reflect_trim`, a Bevy type registers itself
//! only when kept with `--cfg z3d_keep="<Type>"` (or `z3d_models` for models). The game's
//! own types, z3d's and the physics engines' always register themselves.
//!
//! `[export] reflection = "all"` keeps every type, as development builds do.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::engine::Project;
use crate::settings::{Reflection, Settings};

/// The compiler flags that keep this game's types (none with `reflection = "all"`).
pub fn rustflags(project: &Project, settings: &Settings) -> Vec<String> {
    if settings.export.reflection == Reflection::All {
        return Vec::new();
    }
    let (names, models) = used(project, settings);
    let mut flags = vec!["--cfg".to_string(), "z3d_reflect_trim".to_string()];
    if models {
        flags.extend(["--cfg".to_string(), "z3d_models".to_string()]);
    }
    for name in names {
        flags.push("--cfg".to_string());
        flags.push(format!("z3d_keep=\"{name}\""));
    }
    flags
}

/// The type names the game may use through reflection, and whether it has glTF models.
pub fn used(project: &Project, settings: &Settings) -> (BTreeSet<String>, bool) {
    let mut names = BTreeSet::new();
    let mut models = false;
    // Scene, animation and effect files: every capitalised word (a type, a variant or a
    // constructor's type; words that aren't types cost nothing).
    walk(&project.dir.join("assets"), &mut |path| {
        let file = path.to_string_lossy();
        if file.ends_with(".glb") || file.ends_with(".gltf") {
            models = true;
        } else if file.ends_with(".bsn") || file.ends_with(".anim.toml") || file.ends_with(".fx.toml") {
            if let Ok(text) = fs::read_to_string(path) {
                names.extend(words(&text));
            }
        }
    });
    // The game's code: the words in its text (tween fields like "Transform.translation.y",
    // type names it looks up), not every type it uses.
    walk(&project.dir.join("src"), &mut |path| {
        if path.extension().is_some_and(|e| e == "rs")
            && let Ok(code) = fs::read_to_string(path)
        {
            for (i, text) in code.split('"').enumerate() {
                if i % 2 == 1 {
                    names.extend(words(text));
                }
            }
        }
    });
    names.extend(settings.export.keep_types.iter().cloned());
    (names, models)
}

/// Words starting with a capital letter.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| w.starts_with(|c: char| c.is_ascii_uppercase()))
        .map(str::to_string)
}

fn walk(dir: &Path, visit: &mut dyn FnMut(&Path)) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, visit);
        } else {
            visit(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_words_and_code_text_are_kept() {
        let dir = std::env::temp_dir().join(format!("z3d-reflection-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("assets/scenes")).unwrap();
        fs::create_dir_all(dir.join("assets/models")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("assets/scenes/main.bsn"), "#Hero\nSprite { color: Color::srgb(1.0, 0.0, 0.0) }\nMesh2d(Circle { radius: 2.0 })\n").unwrap();
        fs::write(dir.join("assets/models/fox.glb"), "").unwrap();
        fs::write(dir.join("src/lib.rs"), "fn x() { tween(\"BackgroundColor.0\"); let c = Camera3d::default(); }").unwrap();
        let project = Project { dir: dir.clone(), name: "test".into() };
        let mut settings = Settings::default();
        settings.export.keep_types = vec!["Skybox".into()];
        let (names, models) = used(&project, &settings);
        for name in ["Hero", "Sprite", "Color", "Mesh2d", "Circle", "BackgroundColor", "Skybox"] {
            assert!(names.contains(name), "{name} in {names:?}");
        }
        assert!(!names.contains("Camera3d"), "code outside text isn't scanned");
        assert!(models);
        let flags = rustflags(&project, &settings);
        assert!(flags.windows(2).any(|w| w == ["--cfg", "z3d_reflect_trim"]) && flags.contains(&"z3d_keep=\"Circle\"".to_string()));
        settings.export.reflection = Reflection::All;
        assert!(rustflags(&project, &settings).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
