//! `z3d save`, `z3d load`, `z3d saves`: save games in the running game.
//!
//! - `z3d.saves` → the folder, the playtime and label the next save gets, and every slot
//!   (label, when, playtime, game version).
//! - `z3d.save` `{ "slot": "1" }` → saves now; `z3d.load` `{ "slot": "1" }` → loads now (with
//!   warnings for what was skipped).
//! - `z3d.saves_show` `{ "slot": "1" }` → the save file's text; `z3d.saves_delete`.

use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};

use crate::saves::{self, Saves};

fn slot(params: &Option<Value>) -> Result<String, BrpError> {
    params.as_ref().and_then(|p| p["slot"].as_str()).map(str::to_string).ok_or_else(|| BrpError::internal("give a `slot`, such as \"1\""))
}

fn describe(world: &World) -> Value {
    let Some(saves) = world.get_resource::<Saves>() else { return json!({ "slots": [] }) };
    let playtime = world.get_resource::<Time<Virtual>>().map_or(0.0, |t| saves.playtime(t));
    let slots: Vec<Value> = saves
        .slots()
        .into_iter()
        .map(|s| json!({ "slot": s.slot, "label": s.label, "saved_at": s.saved_at, "playtime": s.playtime, "game_version": s.game_version }))
        .collect();
    json!({ "folder": saves.folder(), "playtime": (playtime * 10.0).round() / 10.0, "slots": slots })
}

/// `z3d.saves`.
pub fn list(In(_): In<Option<Value>>, world: &mut World) -> BrpResult {
    Ok(describe(world))
}

/// `z3d.save`.
pub fn save(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let slot = slot(&params)?;
    let file = saves::save(world, &slot).map_err(BrpError::internal)?;
    let mut result = describe(world);
    result["saved"] = json!({ "slot": slot, "file": file });
    Ok(result)
}

/// `z3d.load`.
pub fn load(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let slot = slot(&params)?;
    let warnings = saves::load(world, &slot).map_err(BrpError::internal)?;
    let mut result = describe(world);
    result["loaded"] = json!({ "slot": slot, "warnings": warnings });
    Ok(result)
}

/// `z3d.saves_show`.
pub fn show(In(params): In<Option<Value>>, saves: Res<Saves>) -> BrpResult {
    let slot = slot(&params)?;
    Ok(json!({ "slot": slot, "text": saves.read(&slot).map_err(BrpError::internal)? }))
}

/// `z3d.saves_delete`.
pub fn delete(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let slot = slot(&params)?;
    world.resource::<Saves>().delete(&slot).map_err(BrpError::internal)?;
    Ok(describe(world))
}
