//! The animation file (`.anim.toml` in assets/): where the clips come from, the values the
//! game sets, the states, the transitions between them, layers, root motion and retargeting.
//!
//! ```toml
//! model = "models/hero.glb"            # 3D: the clips in the model (and its look, if the entity has none)
//! clips = ["animations/dance.glb"]     # more clip files; other skeletons are retargeted
//! start = "idle"
//!
//! [params]                             # what the game sets: Animator::set / trigger
//! speed = 0.0
//! grounded = true
//! jump = "trigger"
//!
//! [clips.Run]                          # options for a clip
//! speed = 1.2
//! events = { "0.25" = "footstep", "0.75" = "footstep" }   # at seconds (frames for sprites)
//!
//! [states]
//! idle = "Idle"                        # a state playing one clip
//! move = { blend = "speed", clips = { Walk = 1.5, Run = 4.0 } }   # chosen by speed
//! strafe = { blend = ["x", "y"], clips = { Idle = [0, 0], Left = [-1, 0], Right = [1, 0], Fwd = [0, 1] } }
//! jump = { clip = "Jump", loop = false, speed = 1.5 }
//!
//! [[transitions]]
//! from = "idle"
//! to = "move"
//! when = "speed > 0.1"                 # also: "jump", "speed > 2 and grounded", "not grounded",
//! fade = 0.2                           # "done" (played through: the default), "time > 0.8"
//! # from = "any": from every state
//!
//! [layers.upper]                       # more state machines on top, for some bones
//! bones = "spine_01"                   # this bone and everything under it
//! weight = 1.0                         # or a param's name
//! mode = "override"                    # or "additive" (for clips made as additive)
//! start = "none"                       # "none": the layer plays nothing
//! states = { wave = { clip = "Wave", loop = false } }
//! transitions = [ { from = "none", to = "wave", when = "wave" }, { from = "wave", to = "none", when = "done" } ]
//!
//! [root_motion]
//! bone = "root"                        # its movement moves the entity
//! apply = "move"                       # or "report": only RootMotion, for the game (or physics) to use
//!
//! [retarget]
//! bones = { "mixamorig:Hips" = "pelvis" }   # a clip file's bone = the model's; same names match themselves
//!
//! [sheet]                              # 2D: frames from a sprite sheet, instead of a model
//! image = "sprites/hero.png"
//! frame = [32, 32]                     # a frame's size in pixels; columns and rows: as many as fit
//! [clips.run]
//! frames = "8-15"                      # or [8, 9, 12]
//! fps = 12
//! ```

use std::collections::BTreeMap;

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::prelude::*;

/// A loaded animation file.
#[derive(Asset, TypePath, Debug, Clone, PartialEq)]
pub struct AnimFile {
    pub def: AnimDef,
}

/// What an animation file says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnimDef {
    pub model: Option<String>,
    pub clip_files: Vec<String>,
    pub sheet: Option<SheetDef>,
    pub clips: BTreeMap<String, ClipDef>,
    pub params: Vec<ParamDef>,
    /// The first is the base layer (the file's own states).
    pub layers: Vec<LayerDef>,
    pub root_motion: Option<RootMotionDef>,
    pub bone_map: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClipDef {
    pub speed: f32,
    /// (seconds, or frame for sprites; event name), in order.
    pub events: Vec<(f32, String)>,
    /// Sprites: the frames, in order.
    pub frames: Vec<usize>,
    pub fps: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SheetDef {
    pub image: String,
    pub frame: UVec2,
    pub columns: Option<u32>,
    pub rows: Option<u32>,
    pub padding: UVec2,
    pub offset: UVec2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    Number,
    Bool,
    Trigger,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamDef {
    pub name: String,
    pub kind: ParamKind,
    pub default: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerMode {
    Override,
    Additive,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Amount {
    Fixed(f32),
    Param(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayerDef {
    pub name: String,
    /// The bone the layer's bones start at (none: every bone).
    pub bones: Option<String>,
    pub mode: LayerMode,
    pub weight: Amount,
    pub start: usize,
    pub states: Vec<StateDef>,
    pub transitions: Vec<TransitionDef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateDef {
    pub name: String,
    pub motion: Motion,
    pub looping: bool,
    /// A number, or a param's value.
    pub speed: Amount,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Motion {
    /// Plays nothing (a layer at rest).
    None,
    Clip(String),
    /// Clips placed along a param's values.
    Blend1 { param: usize, points: Vec<(String, f32)> },
    /// Clips placed on two params' values.
    Blend2 { params: [usize; 2], points: Vec<(String, Vec2)> },
}

impl Motion {
    pub fn clips(&self) -> Vec<&str> {
        match self {
            Motion::None => Vec::new(),
            Motion::Clip(clip) => vec![clip.as_str()],
            Motion::Blend1 { points, .. } => points.iter().map(|(c, _)| c.as_str()).collect(),
            Motion::Blend2 { points, .. } => points.iter().map(|(c, _)| c.as_str()).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TransitionDef {
    /// None: from any state.
    pub from: Option<usize>,
    pub to: usize,
    pub when: Cond,
    pub fade: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootApply {
    Move,
    Report,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RootMotionDef {
    pub bone: String,
    pub apply: RootApply,
}

/// A transition's condition.
#[derive(Debug, Clone, PartialEq)]
pub enum Cond {
    True,
    /// A bool or trigger param is set (a number param: isn't 0).
    Param(usize),
    /// The state has played through once.
    Done,
    Compare(Operand, Op, Operand),
    Not(Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    Or(Box<Cond>, Box<Cond>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    Param(usize),
    /// How far through the state is: 0 to 1 the first time through.
    Time,
    Number(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Less,
    LessEq,
    Greater,
    GreaterEq,
    Equal,
    NotEqual,
}

impl Cond {
    /// The trigger params it reads (consumed when the transition happens).
    pub fn triggers(&self, params: &[ParamDef], out: &mut Vec<usize>) {
        match self {
            Cond::Param(p) if params[*p].kind == ParamKind::Trigger => out.push(*p),
            Cond::Not(c) => c.triggers(params, out),
            Cond::And(a, b) | Cond::Or(a, b) => {
                a.triggers(params, out);
                b.triggers(params, out);
            }
            _ => {}
        }
    }
}

/// The name a layer at rest is in.
pub const NONE_STATE: &str = "none";

impl AnimDef {
    /// The def for an Animator with no file: one clip of a model, looping.
    pub fn just_play(model: &str, clip: &str) -> AnimDef {
        AnimDef {
            model: Some(model.to_string()),
            layers: vec![LayerDef {
                name: "base".into(),
                bones: None,
                mode: LayerMode::Override,
                weight: Amount::Fixed(1.0),
                start: 0,
                states: vec![StateDef {
                    name: if clip.is_empty() { NONE_STATE.into() } else { clip.to_string() },
                    motion: if clip.is_empty() { Motion::None } else { Motion::Clip(clip.to_string()) },
                    looping: true,
                    speed: Amount::Fixed(1.0),
                }],
                transitions: Vec::new(),
            }],
            ..default()
        }
    }

    pub fn param(&self, name: &str) -> Option<usize> {
        self.params.iter().position(|p| p.name == name)
    }

    /// Every clip the states play.
    pub fn used_clips(&self) -> Vec<&str> {
        let mut clips: Vec<&str> = self.layers.iter().flat_map(|l| l.states.iter().flat_map(|s| s.motion.clips())).collect();
        clips.sort();
        clips.dedup();
        clips
    }

    pub fn clip(&self, name: &str) -> ClipDef {
        self.clips.get(name).cloned().unwrap_or(ClipDef { speed: 1.0, ..default() })
    }

    /// Reads an animation file's text.
    pub fn parse(text: &str) -> Result<AnimDef, String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
        let mut def = AnimDef::default();
        // Params first: states and transitions name them.
        if let Some(params) = table.get("params") {
            let params = params.as_table().ok_or("[params] is a table: name = default value, or \"trigger\"")?;
            for (name, value) in params {
                let (kind, default) = match value {
                    toml::Value::Float(f) => (ParamKind::Number, *f as f32),
                    toml::Value::Integer(i) => (ParamKind::Number, *i as f32),
                    toml::Value::Boolean(b) => (ParamKind::Bool, if *b { 1.0 } else { 0.0 }),
                    toml::Value::String(s) if s == "trigger" => (ParamKind::Trigger, 0.0),
                    _ => return Err(format!("[params] {name}: a number, true/false, or \"trigger\"")),
                };
                if matches!(name.as_str(), "done" | "time" | "and" | "or" | "not" | "true" | "false") {
                    return Err(format!("[params] {name}: that word means something in conditions; pick another name"));
                }
                def.params.push(ParamDef { name: name.clone(), kind, default });
            }
        }
        for (key, value) in &table {
            match key.as_str() {
                "model" => def.model = Some(string(value, "model")?),
                "clips" if value.is_array() => {
                    def.clip_files = value.as_array().unwrap().iter().map(|v| string(v, "clips")).collect::<Result<_, _>>()?;
                }
                "clips" => {
                    let clips = value.as_table().ok_or("clips is a list of clip files, or [clips.<name>] tables")?;
                    for (name, clip) in clips {
                        def.clips.insert(name.clone(), read_clip(name, clip)?);
                    }
                }
                "sheet" => def.sheet = Some(read_sheet(value)?),
                "params" | "start" | "states" | "transitions" | "layers" => {}
                "root_motion" => {
                    let t = value.as_table().ok_or("[root_motion] is a table: bone, apply")?;
                    let bone = string(t.get("bone").ok_or("[root_motion] needs `bone`: the bone whose movement moves the character")?, "root_motion.bone")?;
                    let apply = match t.get("apply").map(|v| string(v, "root_motion.apply")).transpose()?.as_deref() {
                        None | Some("move") => RootApply::Move,
                        Some("report") => RootApply::Report,
                        Some(other) => return Err(format!("[root_motion] apply is \"move\" or \"report\", not \"{other}\"")),
                    };
                    if let Some(k) = t.keys().find(|k| *k != "bone" && *k != "apply") {
                        return Err(format!("[root_motion] has no `{k}`: it has bone and apply"));
                    }
                    def.root_motion = Some(RootMotionDef { bone, apply });
                }
                "retarget" => {
                    let t = value.as_table().ok_or("[retarget] is a table: bones")?;
                    for (k, v) in t {
                        if k != "bones" {
                            return Err(format!("[retarget] has no `{k}`: it has bones"));
                        }
                        let bones = v.as_table().ok_or("[retarget] bones = { \"their bone\" = \"this model's bone\" }")?;
                        for (from, to) in bones {
                            def.bone_map.insert(from.clone(), string(to, "retarget.bones")?);
                        }
                    }
                }
                other => {
                    return Err(format!(
                        "there's no `{other}` in an animation file: it has model, clips, sheet, params, start, states, transitions, layers, root_motion and retarget"
                    ));
                }
            }
        }
        if def.model.is_some() && def.sheet.is_some() {
            return Err("an animation file has a model (3D) or a sheet (2D), not both".into());
        }
        if def.sheet.is_some() {
            for (name, clip) in &def.clips {
                if clip.frames.is_empty() {
                    return Err(format!("[clips.{name}]: name its frames (frames = \"0-7\")"));
                }
            }
        }
        let base = read_layer(&def, "base", &table, true)?;
        def.layers.push(base);
        if let Some(layers) = table.get("layers") {
            let layers = layers.as_table().ok_or("[layers.<name>] tables")?;
            for (name, layer) in layers {
                let layer = layer.as_table().ok_or(format!("[layers.{name}] is a table"))?;
                let read = read_layer(&def, name, layer, false).map_err(|e| format!("[layers.{name}] {e}"))?;
                def.layers.push(read);
            }
        }
        Ok(def)
    }
}

fn string(value: &toml::Value, what: &str) -> Result<String, String> {
    value.as_str().map(String::from).ok_or_else(|| format!("{what} is text in quotes"))
}

fn number(value: &toml::Value) -> Option<f32> {
    value.as_float().map(|f| f as f32).or_else(|| value.as_integer().map(|i| i as f32))
}

fn read_clip(name: &str, value: &toml::Value) -> Result<ClipDef, String> {
    let t = value.as_table().ok_or(format!("[clips.{name}] is a table: speed, events, frames, fps"))?;
    let mut clip = ClipDef { speed: 1.0, fps: 12.0, ..default() };
    for (key, v) in t {
        match key.as_str() {
            "speed" => clip.speed = number(v).ok_or(format!("[clips.{name}] speed is a number"))?,
            "fps" => clip.fps = number(v).filter(|f| *f > 0.0).ok_or(format!("[clips.{name}] fps is a number above 0"))?,
            "frames" => clip.frames = read_frames(v).map_err(|e| format!("[clips.{name}] frames: {e}"))?,
            "events" => {
                let events = v.as_table().ok_or(format!("[clips.{name}] events = {{ \"0.25\" = \"footstep\" }}"))?;
                for (at, event) in events {
                    let at: f32 = at.parse().map_err(|_| format!("[clips.{name}] events: \"{at}\" isn't a time (or frame)"))?;
                    clip.events.push((at, string(event, "an event")?));
                }
                clip.events.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
            other => return Err(format!("[clips.{name}] has no `{other}`: it has speed, events, frames and fps")),
        }
    }
    Ok(clip)
}

fn read_frames(value: &toml::Value) -> Result<Vec<usize>, String> {
    if let Some(list) = value.as_array() {
        return list.iter().map(|v| v.as_integer().filter(|i| *i >= 0).map(|i| i as usize).ok_or_else(|| "frame numbers".to_string())).collect();
    }
    let text = value.as_str().ok_or("\"first-last\" or a list of frame numbers")?;
    let mut frames = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        let bad = || format!("\"{part}\" isn't a frame or \"first-last\"");
        match part.split_once('-') {
            Some((a, b)) => {
                let (a, b): (usize, usize) = (a.trim().parse().map_err(|_| bad())?, b.trim().parse().map_err(|_| bad())?);
                if a <= b {
                    frames.extend(a..=b);
                } else {
                    frames.extend((b..=a).rev());
                }
            }
            None => frames.push(part.parse().map_err(|_| bad())?),
        }
    }
    Ok(frames)
}

fn read_sheet(value: &toml::Value) -> Result<SheetDef, String> {
    let t = value.as_table().ok_or("[sheet] is a table: image, frame, columns, rows, padding, offset")?;
    let pair = |key: &str| -> Result<Option<UVec2>, String> {
        let Some(v) = t.get(key) else { return Ok(None) };
        let list = v.as_array().filter(|l| l.len() == 2).ok_or(format!("[sheet] {key} = [x, y] in pixels"))?;
        let n = |v: &toml::Value| v.as_integer().filter(|i| *i >= 0).map(|i| i as u32).ok_or(format!("[sheet] {key} = [x, y] in pixels"));
        Ok(Some(UVec2::new(n(&list[0])?, n(&list[1])?)))
    };
    let count = |key: &str| -> Result<Option<u32>, String> {
        t.get(key).map(|v| v.as_integer().filter(|i| *i > 0).map(|i| i as u32).ok_or(format!("[sheet] {key} is a whole number"))).transpose()
    };
    if let Some(k) = t.keys().find(|k| !["image", "frame", "columns", "rows", "padding", "offset"].contains(&k.as_str())) {
        return Err(format!("[sheet] has no `{k}`: it has image, frame, columns, rows, padding and offset"));
    }
    let frame = pair("frame")?.ok_or("[sheet] needs frame = [width, height] in pixels")?;
    if frame.x == 0 || frame.y == 0 {
        return Err("[sheet] frame's width and height are above 0".into());
    }
    Ok(SheetDef {
        image: string(t.get("image").ok_or("[sheet] needs image: the sprite sheet's file")?, "sheet.image")?,
        frame,
        columns: count("columns")?,
        rows: count("rows")?,
        padding: pair("padding")?.unwrap_or(UVec2::ZERO),
        offset: pair("offset")?.unwrap_or(UVec2::ZERO),
    })
}

fn read_layer(def: &AnimDef, name: &str, t: &toml::Table, base: bool) -> Result<LayerDef, String> {
    if !base
        && let Some(k) = t.keys().find(|k| !["bones", "weight", "mode", "start", "states", "transitions"].contains(&k.as_str()))
    {
        return Err(format!("has no `{k}`: a layer has bones, weight, mode, start, states and transitions"));
    }
    let mut states = vec![StateDef { name: NONE_STATE.into(), motion: Motion::None, looping: true, speed: Amount::Fixed(1.0) }];
    if let Some(list) = t.get("states") {
        let list = list.as_table().ok_or("[states] is a table: name = clip, or name = { ... }")?;
        for (state, value) in list {
            if state == NONE_STATE {
                return Err(format!("[states] `{NONE_STATE}` is the state of playing nothing; name yours something else"));
            }
            states.push(read_state(def, state, value).map_err(|e| format!("[states] {state}: {e}"))?);
        }
    }
    if base && states.len() == 1 && (def.model.is_some() || def.sheet.is_some()) && !def.clips.is_empty() {
        // No states: a state for each named clip, so `start` can name one.
        for clip in def.clips.keys() {
            states.push(StateDef { name: clip.clone(), motion: Motion::Clip(clip.clone()), looping: true, speed: Amount::Fixed(1.0) });
        }
    }
    let find = |n: &str| states.iter().position(|s| s.name == n);
    let start = match t.get("start") {
        Some(v) => {
            let s = string(v, "start")?;
            find(&s).ok_or(format!("start: there's no state `{s}`"))?
        }
        None if states.len() > 1 && base => 1,
        None => 0,
    };
    let mut transitions = Vec::new();
    if let Some(list) = t.get("transitions") {
        let list = list.as_array().ok_or("transitions is a list ([[transitions]] tables)")?;
        for (i, tr) in list.iter().enumerate() {
            let tr = tr.as_table().ok_or("each transition is a table: from, to, when, fade")?;
            let place = format!("transition {}", i + 1);
            if let Some(k) = tr.keys().find(|k| !["from", "to", "when", "fade"].contains(&k.as_str())) {
                return Err(format!("{place} has no `{k}`: it has from, to, when and fade"));
            }
            let from = string(tr.get("from").ok_or(format!("{place} needs `from` (a state, or \"any\")"))?, "from")?;
            let from = if from == "any" { None } else { Some(find(&from).ok_or(format!("{place}: there's no state `{from}`"))?) };
            let to = string(tr.get("to").ok_or(format!("{place} needs `to`"))?, "to")?;
            let to = find(&to).ok_or(format!("{place}: there's no state `{to}`"))?;
            let when = match tr.get("when") {
                Some(w) => parse_cond(&string(w, "when")?, &def.params).map_err(|e| format!("{place} when: {e}"))?,
                None => Cond::Done,
            };
            let fade = match tr.get("fade") {
                Some(f) => number(f).filter(|f| *f >= 0.0).ok_or(format!("{place} fade is seconds, 0 or more"))?,
                // Sprites don't blend: they change at once.
                None if def.sheet.is_some() => 0.0,
                None => 0.15,
            };
            transitions.push(TransitionDef { from, to, when, fade });
        }
    }
    let weight = match t.get("weight") {
        None => Amount::Fixed(1.0),
        Some(v) => amount(v, &def.params).map_err(|e| format!("weight: {e}"))?,
    };
    let mode = match t.get("mode").map(|v| string(v, "mode")).transpose()?.as_deref() {
        None | Some("override") => LayerMode::Override,
        Some("additive") => LayerMode::Additive,
        Some(other) => return Err(format!("mode is \"override\" or \"additive\", not \"{other}\"")),
    };
    Ok(LayerDef {
        name: name.to_string(),
        bones: t.get("bones").map(|v| string(v, "bones")).transpose()?,
        mode,
        weight,
        start,
        states,
        transitions,
    })
}

fn amount(value: &toml::Value, params: &[ParamDef]) -> Result<Amount, String> {
    if let Some(n) = number(value) {
        return Ok(Amount::Fixed(n));
    }
    let name = value.as_str().ok_or("a number or a param's name")?;
    params.iter().position(|p| p.name == name).map(Amount::Param).ok_or(format!("there's no param `{name}`"))
}

fn read_state(def: &AnimDef, name: &str, value: &toml::Value) -> Result<StateDef, String> {
    if let Some(clip) = value.as_str() {
        return Ok(StateDef { name: name.into(), motion: Motion::Clip(clip.into()), looping: true, speed: Amount::Fixed(1.0) });
    }
    let t = value.as_table().ok_or("a clip's name, or { clip = ..., loop, speed } or { blend = ..., clips = ... }")?;
    if let Some(k) = t.keys().find(|k| !["clip", "blend", "clips", "loop", "speed"].contains(&k.as_str())) {
        return Err(format!("has no `{k}`: a state has clip (or blend and clips), loop and speed"));
    }
    let param = |n: &toml::Value| -> Result<usize, String> {
        let n = n.as_str().ok_or("blend names a param (or two, in a list)")?;
        def.param(n).ok_or(format!("there's no param `{n}`"))
    };
    let motion = match (t.get("clip"), t.get("blend")) {
        (Some(clip), None) => Motion::Clip(string(clip, "clip")?),
        (None, Some(blend)) => {
            let clips = t.get("clips").and_then(|c| c.as_table()).ok_or("blend needs clips = { Clip = value, ... }")?;
            if clips.is_empty() {
                return Err("blend needs clips = { Clip = value, ... }".into());
            }
            match blend.as_array() {
                None => Motion::Blend1 {
                    param: param(blend)?,
                    points: clips.iter().map(|(c, v)| number(v).map(|v| (c.clone(), v)).ok_or(format!("clips: {c} = a number"))).collect::<Result<_, _>>()?,
                },
                Some(list) if list.len() == 2 => Motion::Blend2 {
                    params: [param(&list[0])?, param(&list[1])?],
                    points: clips
                        .iter()
                        .map(|(c, v)| {
                            let p = v.as_array().filter(|p| p.len() == 2).and_then(|p| Some(Vec2::new(number(&p[0])?, number(&p[1])?)));
                            p.map(|p| (c.clone(), p)).ok_or(format!("clips: {c} = [x, y]"))
                        })
                        .collect::<Result<_, _>>()?,
                },
                Some(_) => return Err("blend names one param, or two in a list".into()),
            }
        }
        (Some(_), Some(_)) => return Err("a state has clip or blend, not both".into()),
        (None, None) => return Err("needs clip (or blend and clips)".into()),
    };
    let looping = match t.get("loop") {
        Some(v) => v.as_bool().ok_or("loop is true or false")?,
        None => true,
    };
    let speed = match t.get("speed") {
        Some(v) => amount(v, &def.params).map_err(|e| format!("speed: {e}"))?,
        None => Amount::Fixed(1.0),
    };
    Ok(StateDef { name: name.into(), motion, looping, speed })
}

/// Parses a condition: params, `done`, `time`, numbers, `< <= > >= == !=`, `not`, `and`, `or`
/// and brackets.
pub fn parse_cond(text: &str, params: &[ParamDef]) -> Result<Cond, String> {
    let tokens = tokenize(text)?;
    let mut p = CondParser { tokens, at: 0, params };
    let cond = p.or()?;
    if p.at < p.tokens.len() {
        return Err(format!("didn't expect `{}`", p.tokens[p.at]));
    }
    Ok(cond)
}

fn tokenize(text: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if "()".contains(c) {
            tokens.push(c.to_string());
            i += 1;
        } else if "<>=!".contains(c) {
            let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
            if ["<=", ">=", "==", "!="].contains(&two.as_str()) {
                tokens.push(two);
                i += 2;
            } else if c == '<' || c == '>' {
                tokens.push(c.to_string());
                i += 1;
            } else {
                return Err(format!("`{c}` on its own isn't anything (== or !=)"));
            }
        } else if c.is_alphanumeric() || c == '_' || c == '.' || c == '-' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.' || (chars[i] == '-' && i == start)) {
                i += 1;
            }
            tokens.push(chars[start..i].iter().collect());
        } else {
            return Err(format!("`{c}` isn't anything in a condition"));
        }
    }
    if tokens.is_empty() {
        return Err("it's empty".into());
    }
    Ok(tokens)
}

struct CondParser<'a> {
    tokens: Vec<String>,
    at: usize,
    params: &'a [ParamDef],
}

impl CondParser<'_> {
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.at).map(String::as_str)
    }
    fn next(&mut self) -> Option<String> {
        let t = self.tokens.get(self.at).cloned();
        self.at += 1;
        t
    }
    fn or(&mut self) -> Result<Cond, String> {
        let mut left = self.and()?;
        while self.peek() == Some("or") {
            self.at += 1;
            left = Cond::Or(Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }
    fn and(&mut self) -> Result<Cond, String> {
        let mut left = self.not()?;
        while self.peek() == Some("and") {
            self.at += 1;
            left = Cond::And(Box::new(left), Box::new(self.not()?));
        }
        Ok(left)
    }
    fn not(&mut self) -> Result<Cond, String> {
        if self.peek() == Some("not") {
            self.at += 1;
            return Ok(Cond::Not(Box::new(self.not()?)));
        }
        self.atom()
    }
    fn operand(&self, token: &str) -> Result<Operand, String> {
        if token == "time" {
            return Ok(Operand::Time);
        }
        if let Ok(n) = token.parse::<f32>() {
            return Ok(Operand::Number(n));
        }
        if token == "true" || token == "false" {
            return Ok(Operand::Number(if token == "true" { 1.0 } else { 0.0 }));
        }
        self.params.iter().position(|p| p.name == token).map(Operand::Param).ok_or_else(|| self.unknown(token))
    }
    fn unknown(&self, token: &str) -> String {
        let names: Vec<&str> = self.params.iter().map(|p| p.name.as_str()).collect();
        format!("there's no param `{token}` (params: {}; and done, time)", if names.is_empty() { "none".into() } else { names.join(", ") })
    }
    fn atom(&mut self) -> Result<Cond, String> {
        let token = self.next().ok_or("it ends too soon")?;
        if token == "(" {
            let inner = self.or()?;
            if self.next().as_deref() != Some(")") {
                return Err("a `(` isn't closed".into());
            }
            return Ok(inner);
        }
        let op = match self.peek() {
            Some("<") => Some(Op::Less),
            Some("<=") => Some(Op::LessEq),
            Some(">") => Some(Op::Greater),
            Some(">=") => Some(Op::GreaterEq),
            Some("==") => Some(Op::Equal),
            Some("!=") => Some(Op::NotEqual),
            _ => None,
        };
        if let Some(op) = op {
            self.at += 1;
            let right = self.next().ok_or("it ends after a comparison")?;
            return Ok(Cond::Compare(self.operand(&token)?, op, self.operand(&right)?));
        }
        match token.as_str() {
            "done" => Ok(Cond::Done),
            "true" => Ok(Cond::True),
            "false" => Ok(Cond::Not(Box::new(Cond::True))),
            _ => self.params.iter().position(|p| p.name == token).map(Cond::Param).ok_or_else(|| self.unknown(&token)),
        }
    }
}

/// Loads `.anim.toml` files.
#[derive(Default, TypePath)]
pub struct AnimFileLoader;

impl AssetLoader for AnimFileLoader {
    type Asset = AnimFile;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), context: &mut LoadContext<'_>) -> Result<AnimFile, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = String::from_utf8(bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
        let def = AnimDef::parse(&text).map_err(|e| std::io::Error::other(format!("{}: {e}", context.path())))?;
        Ok(AnimFile { def })
    }

    fn extensions(&self) -> &[&str] {
        &["anim.toml"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERO: &str = r#"
model = "models/hero.glb"
start = "idle"
[params]
speed = 0.0
grounded = true
jump = "trigger"
[clips.Run]
speed = 1.2
events = { "0.25" = "footstep", "0.75" = "footstep" }
[states]
idle = "Idle"
move = { blend = "speed", clips = { Walk = 1.5, Run = 4.0 } }
jump = { clip = "Jump", loop = false }
[[transitions]]
from = "idle"
to = "move"
when = "speed > 0.1 and grounded"
fade = 0.2
[[transitions]]
from = "any"
to = "jump"
when = "jump"
[[transitions]]
from = "jump"
to = "idle"
[layers.upper]
bones = "spine"
weight = 0.5
states = { wave = { clip = "Wave", loop = false } }
transitions = [ { from = "none", to = "wave", when = "not grounded or (speed >= 3 and time < 0.5)" } ]
[root_motion]
bone = "root"
"#;

    #[test]
    fn reads_an_animation_file() {
        let def = AnimDef::parse(HERO).unwrap();
        assert_eq!(def.params.len(), 3);
        let base = &def.layers[0];
        assert_eq!(base.states[base.start].name, "idle");
        assert_eq!(base.transitions.len(), 3);
        assert_eq!(base.transitions[2].when, Cond::Done, "no `when`: when the state is done");
        assert_eq!(base.transitions[1].from, None);
        assert_eq!(def.clips["Run"].events.len(), 2);
        assert_eq!(def.layers[1].states[def.layers[1].start].name, NONE_STATE);
        assert_eq!(def.layers[1].weight, Amount::Fixed(0.5));
        assert_eq!(def.used_clips(), vec!["Idle", "Jump", "Run", "Walk", "Wave"]);
        assert_eq!(def.root_motion.as_ref().unwrap().apply, RootApply::Move);
    }

    #[test]
    fn says_whats_wrong() {
        let error = |text: &str| AnimDef::parse(text).unwrap_err();
        assert!(error("modle = \"x\"").contains("there's no `modle`"));
        assert!(error("[states]\nidle = \"Idle\"\n[[transitions]]\nfrom = \"idle\"\nto = \"walk\"").contains("no state `walk`"));
        assert!(error("[params]\nspeed = 0.0\n[states]\na = \"A\"\nb = \"B\"\n[[transitions]]\nfrom = \"a\"\nto = \"b\"\nwhen = \"sped > 1\"").contains("no param `sped`"));
        assert!(error("[states]\nm = { blend = \"x\", clips = { A = 1 } }").contains("no param `x`"));
        assert!(error("[sheet]\nimage = \"a.png\"").contains("frame"));
    }

    #[test]
    fn reads_sprite_frames() {
        let def = AnimDef::parse("[sheet]\nimage = \"hero.png\"\nframe = [32, 32]\n[clips.run]\nframes = \"8-11, 3\"\nfps = 10\n[clips.idle]\nframes = [0, 1]").unwrap();
        assert_eq!(def.clips["run"].frames, vec![8, 9, 10, 11, 3]);
        // No states: one for each clip.
        assert_eq!(def.layers[0].states.len(), 3);
    }

    #[test]
    fn keeps_the_files_order() {
        // No `start`: the first state as written, not the first by name.
        let def = AnimDef::parse("[states]\nwalk = \"Walk\"\nidle = \"Idle\"\n[layers.zeta]\n[layers.zeta.states]\nwave = \"Wave\"\n[layers.alpha]\n[layers.alpha.states]\nnod = \"Nod\"").unwrap();
        assert_eq!(def.layers[0].states[def.layers[0].start].name, "walk");
        let names: Vec<&str> = def.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names[1..], ["zeta", "alpha"], "layers stack as written");
    }
}
