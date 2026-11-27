//! Telling `z3d run --json` how scene files load: when the game is started with
//! `Z3D_EVENTS` set, each scene file that loads or fails becomes one line on stderr,
//! `z3d:event:` followed by JSON, which `z3d run` turns into an event. Agents can then
//! edit a scene file and see whether it worked, with the file, line and column of a
//! mistake. Without `Z3D_EVENTS`, Bevy's own log line about a failed load is all there is.

use bevy::asset::{AssetLoadError, AssetLoadFailedEvent};
use bevy::prelude::*;
use bevy::scene::ScenePatch;

use super::SceneFileError;

/// The environment variable `z3d run --json` sets to ask for events.
pub const EVENTS_VAR: &str = "Z3D_EVENTS";
/// What each event line starts with.
pub const EVENT_MARKER: &str = "z3d:event:";

/// How each scene file last loaded, by asset path: a count that goes up with every load or
/// failure, and the error if it failed. Lets z3d wait for a changed file to load.
#[derive(Resource, Default, Debug)]
pub struct SceneStatus(pub std::collections::HashMap<String, FileStatus>);

#[derive(Default, Debug, Clone)]
pub struct FileStatus {
    pub version: u64,
    pub error: Option<SceneFileError>,
}

pub fn report_scene_events(
    mut loaded: MessageReader<AssetEvent<ScenePatch>>,
    mut failed: MessageReader<AssetLoadFailedEvent<ScenePatch>>,
    assets: Res<AssetServer>,
    mut status: ResMut<SceneStatus>,
    // The last error reported per file: saving a file can change it twice, and the same
    // error twice says nothing new. Cleared when the file loads.
    mut last_error: Local<std::collections::HashMap<String, String>>,
) {
    let wanted = std::env::var_os(EVENTS_VAR).is_some();
    for event in loaded.read() {
        if let AssetEvent::LoadedWithDependencies { id } = event
            && let Some(path) = assets.get_path(*id)
            && path.path().extension().is_some_and(|e| e == "bsn")
        {
            let file = status.0.entry(path.path().to_string_lossy().into_owned()).or_default();
            file.version += 1;
            file.error = None;
            if !wanted {
                continue;
            }
            last_error.remove(&path.path().to_string_lossy().into_owned());
            emit(&format!("{{\"event\":\"scene_loaded\",\"file\":{}}}", json_string(&path.path().to_string_lossy())));
        }
    }
    for event in failed.read() {
        let error = match &event.error {
            AssetLoadError::AssetLoaderError(loader) => loader.error().downcast_ref::<SceneFileError>().cloned(),
            _ => None,
        }
        .unwrap_or_else(|| SceneFileError::file(&event.path.path().to_string_lossy(), event.error.to_string()));
        let file = status.0.entry(event.path.path().to_string_lossy().into_owned()).or_default();
        file.version += 1;
        file.error = Some(error.clone());
        if !wanted {
            continue;
        }
        let key = event.path.path().to_string_lossy().into_owned();
        if last_error.get(&key) == Some(&error.to_string()) {
            continue;
        }
        last_error.insert(key, error.to_string());
        let number = |n: Option<usize>| n.map_or("null".to_string(), |n| n.to_string());
        emit(&format!(
            "{{\"event\":\"scene_error\",\"file\":{},\"line\":{},\"column\":{},\"message\":{},\"help\":{}}}",
            json_string(&error.file),
            number(error.line),
            number(error.column),
            json_string(&error.message),
            error.help.as_deref().map_or("null".to_string(), json_string),
        ));
    }
}

fn emit(json: &str) {
    eprintln!("{EVENT_MARKER}{json}");
}

/// Tells `z3d run --json` (when it asked for events) that a file in assets/ other than a scene
/// (a look file, a shader) loaded: a `scene_loaded` event, so agents see it worked.
pub(crate) fn report_file_loaded(file: &str) {
    if std::env::var_os(EVENTS_VAR).is_some() {
        emit(&format!("{{\"event\":\"scene_loaded\",\"file\":{}}}", json_string(file)));
    }
}

/// Tells `z3d run --json` that a file in assets/ other than a scene has a mistake: a
/// `scene_error` event with the file, line and column, as for scene files.
pub(crate) fn report_file_error(file: &str, line: Option<usize>, column: Option<usize>, message: &str) {
    if std::env::var_os(EVENTS_VAR).is_some() {
        let number = |n: Option<usize>| n.map_or("null".to_string(), |n| n.to_string());
        emit(&format!(
            "{{\"event\":\"scene_error\",\"file\":{},\"line\":{},\"column\":{},\"message\":{},\"help\":null}}",
            json_string(file),
            number(line),
            number(column),
            json_string(message)
        ));
    }
}

/// Text as a JSON string.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_valid_json_strings() {
        assert_eq!(super::json_string("a \"b\"\n\\c"), r#""a \"b\"\n\\c""#);
    }
}
