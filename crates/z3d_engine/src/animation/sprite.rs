//! 2D: a sprite sheet's frames, shown as the state machine says (the clip with the most
//! weight; sprites don't blend).

use std::collections::HashMap;

use bevy::asset::LoadState;
use bevy::prelude::*;

use super::def::AnimDef;
use super::machine::{ClipTiming, LayerPose};
use super::{AnimatorRun, Rig};

pub struct SpriteRig {
    /// Each clip's frames and frames per second.
    clips: HashMap<String, (Vec<usize>, f32)>,
    shown: Option<usize>,
}

type Prepared = Option<(Rig, HashMap<String, ClipTiming>, Vec<String>)>;

pub fn prepare(world: &mut World, entity: Entity, def: &AnimDef) -> Result<Prepared, String> {
    let sheet = def.sheet.clone().unwrap();
    let assets = world.resource::<AssetServer>().clone();
    let image: Handle<Image> = assets.load(sheet.image.clone());
    world.get_mut::<AnimatorRun>(entity).unwrap().loading = vec![image.clone().untyped()];
    if let Some(LoadState::Failed(error)) = assets.get_load_state(&image) {
        return Err(format!("{} didn't load: {error}", sheet.image));
    }
    let Some(size) = world.resource::<Assets<Image>>().get(&image).map(|i| i.size()) else { return Ok(None) };
    let fits = |whole: u32, offset: u32, frame: u32, padding: u32| (whole.saturating_sub(offset) + padding) / (frame + padding);
    let columns = sheet.columns.unwrap_or_else(|| fits(size.x, sheet.offset.x, sheet.frame.x, sheet.padding.x)).max(1);
    let rows = sheet.rows.unwrap_or_else(|| fits(size.y, sheet.offset.y, sheet.frame.y, sheet.padding.y)).max(1);
    let count = (columns * rows) as usize;
    let mut clips = HashMap::new();
    let mut timings = HashMap::new();
    for (name, clip) in &def.clips {
        if let Some(bad) = clip.frames.iter().find(|f| **f >= count) {
            return Err(format!("[clips.{name}]: frame {bad} isn't on the sheet: it has {count} frames ({columns} × {rows}, numbered from 0)"));
        }
        let duration = clip.frames.len() as f32 / clip.fps;
        // Events are at frames: frame n starts at n / fps.
        let events = clip.events.iter().map(|(frame, name)| (frame / clip.fps, name.clone())).collect();
        timings.insert(name.clone(), ClipTiming { duration, speed: clip.speed, events });
        clips.insert(name.clone(), (clip.frames.clone(), clip.fps));
    }
    let layout = world.resource_mut::<Assets<TextureAtlasLayout>>().add(TextureAtlasLayout::from_grid(sheet.frame, columns, rows, Some(sheet.padding), Some(sheet.offset)));
    let first = def.clips.values().next().and_then(|c| c.frames.first().copied()).unwrap_or(0);
    let atlas = TextureAtlas { layout, index: first };
    match world.get_mut::<Sprite>(entity) {
        Some(mut sprite) => {
            sprite.image = image;
            sprite.texture_atlas = Some(atlas);
        }
        None => {
            world.entity_mut(entity).insert(Sprite::from_atlas_image(image, atlas));
        }
    }
    let names = clips.keys().cloned().collect();
    Ok(Some((Rig::Sprite(SpriteRig { clips, shown: None }), timings, names)))
}

/// Shows the base layer's biggest clip's frame.
pub fn show(rig: &mut SpriteRig, pose: &[LayerPose], _def: &AnimDef, entity: Entity, sprites: &mut Query<&mut Sprite>) {
    let Some(clip) = pose.first().and_then(|p| p.clips.iter().max_by(|a, b| a.weight.total_cmp(&b.weight))) else { return };
    let Some((frames, fps)) = rig.clips.get(&clip.clip) else { return };
    if frames.is_empty() {
        return;
    }
    let frame = frames[((clip.time * fps + 1e-4) as usize).min(frames.len() - 1)];
    if rig.shown == Some(frame) {
        return;
    }
    if let Ok(mut sprite) = sprites.get_mut(entity)
        && let Some(atlas) = &mut sprite.texture_atlas
    {
        atlas.index = frame;
        rig.shown = Some(frame);
    }
}
