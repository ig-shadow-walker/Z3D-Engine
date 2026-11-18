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
];

/// What `z3d new` created.
pub struct Created {
    pub project: Project,
    pub engine: Engine,
    pub patched_crates: usize,
}

/// Creates a game at `path` (a new folder) and links it to the engine.
/// The game is named after the folder.
pub fn create(path: &Path) -> Result<Created> {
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
    if let Err(message) = write_template(&dir, &name, &engine.version) {
        // Only remove what this command created.
        let _ = fs::remove_dir_all(&dir);
        return Err(message);
    }

    let project = Project { dir, name };
    let patched_crates = project.link(&engine)?.patched;
    Ok(Created { project, engine, patched_crates })
}

fn write_template(dir: &Path, name: &str, engine_version: &str) -> Result<()> {
    for file in TEMPLATE {
        let contents = file
            .contents
            .replace("{{name}}", name)
            .replace("{{crate_name}}", &name.replace('-', "_"))
            .replace("{{engine_version}}", engine_version);
        let target: PathBuf = dir.join(file.path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
        }
        fs::write(&target, contents)
            .map_err(|e| format!("Couldn't write {}: {e}", target.display()))?;
    }
    Ok(())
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
                .replace("{{crate_name}}", "x")
                .replace("{{engine_version}}", "0.0.0");
            assert!(!filled.contains("{{"), "{} has an unknown placeholder", file.path);
        }
    }
}
