//! The state machine an animator runs: each layer's state, its transitions and crossfades,
//! blend spaces' weights, and the events clips reach. It works out what to show (which clips,
//! how much of each, at what time); the model and sprite code shows it.

use std::collections::HashMap;

use bevy::math::Vec2;

use super::def::{AnimDef, Amount, Cond, LayerDef, Motion, Op, Operand, ParamKind};

/// A clip's timing, as the machine needs it.
#[derive(Debug, Clone, Default)]
pub struct ClipTiming {
    /// Seconds.
    pub duration: f32,
    /// Playback speed (the file's `[clips.X] speed`).
    pub speed: f32,
    /// (seconds into the clip, name), in order.
    pub events: Vec<(f32, String)>,
}

/// One state playing.
#[derive(Debug, Clone, PartialEq)]
pub struct StateRun {
    pub state: usize,
    /// How far through: 1 is once through (loops go on past it).
    pub phase: f32,
}

#[derive(Debug, Clone)]
pub struct LayerRun {
    pub current: StateRun,
    /// The current state's weight, rising during a crossfade.
    pub weight: f32,
    rate: f32,
    /// States fading out: (state, weight, how fast it falls).
    pub fading: Vec<(StateRun, f32, f32)>,
}

/// What a layer shows this frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerPose {
    /// The layer's weight over the layers under it (0 when it plays nothing).
    pub weight: f32,
    pub clips: Vec<ClipPose>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClipPose {
    pub clip: String,
    /// Its share of the layer.
    pub weight: f32,
    /// Seconds into the clip.
    pub time: f32,
    /// Seconds into it last frame, and how many times it went round since.
    pub before: f32,
    pub loops: u32,
}

/// An event a clip reached.
#[derive(Debug, Clone, PartialEq)]
pub struct Fired {
    pub layer: usize,
    pub state: usize,
    pub clip: String,
    pub name: String,
}

pub struct Machine {
    pub layers: Vec<LayerRun>,
    pub values: Vec<f32>,
}

impl Machine {
    pub fn new(def: &AnimDef) -> Machine {
        Machine {
            layers: def.layers.iter().map(|l| LayerRun { current: StateRun { state: l.start, phase: 0.0 }, weight: 1.0, rate: 0.0, fading: Vec::new() }).collect(),
            values: def.params.iter().map(|p| p.default).collect(),
        }
    }

    /// Goes to a state now (or over `fade` seconds), whatever the transitions say.
    pub fn go(&mut self, layer: usize, state: usize, fade: f32) {
        let run = &mut self.layers[layer];
        if fade <= 0.0 {
            run.fading.clear();
            run.current = StateRun { state, phase: 0.0 };
            run.weight = 1.0;
            run.rate = 0.0;
            return;
        }
        let old = std::mem::replace(&mut run.current, StateRun { state, phase: 0.0 });
        let w = run.weight;
        if w > 0.0 {
            run.fading.push((old, w, w / fade));
        }
        for (_, weight, rate) in &mut run.fading {
            *rate = rate.max(*weight / fade);
        }
        run.weight = 0.0;
        run.rate = 1.0 / fade;
    }

    /// Runs `dt` seconds (already scaled by the animator's speed): advances every state,
    /// takes transitions, and returns the events reached and the transitions taken (layer,
    /// from, to). Triggers are used up by transitions; the caller clears the rest after.
    pub fn step(&mut self, def: &AnimDef, clips: &HashMap<String, ClipTiming>, dt: f32) -> (Vec<Fired>, Vec<(usize, usize, usize)>) {
        let mut fired = Vec::new();
        let mut taken = Vec::new();
        for (index, layer) in def.layers.iter().enumerate() {
            // Advance: the current state (with its events), then those fading out.
            let values = self.values.clone();
            let run = &mut self.layers[index];
            let before = run.current.clone();
            advance(layer, &values, clips, &mut run.current, dt);
            if let Some((clip, from, to, loops)) = dominant_clip_times(layer, &values, clips, &before, &run.current) {
                for (at, name) in &clips.get(&clip).map(|c| c.events.clone()).unwrap_or_default() {
                    if crossed(*at, from, to, loops) {
                        fired.push(Fired { layer: index, state: run.current.state, clip: clip.clone(), name: name.clone() });
                    }
                }
            }
            for (state, weight, rate) in &mut run.fading {
                advance(layer, &values, clips, state, dt);
                *weight -= *rate * dt;
            }
            run.fading.retain(|(_, w, _)| *w > 0.0);
            if run.rate > 0.0 {
                run.weight = (run.weight + run.rate * dt).min(1.0);
                if run.weight >= 1.0 {
                    run.rate = 0.0;
                    run.fading.clear();
                }
            }

            // Transitions: the first whose condition holds.
            let current = run.current.state;
            let done = run.current.phase >= 1.0;
            let time = run.current.phase;
            let next = layer.transitions.iter().find(|t| {
                let applies = match t.from {
                    Some(from) => from == current,
                    None => t.to != current,
                };
                applies && holds(&t.when, &self.values, done, time)
            });
            if let Some(t) = next {
                let mut triggers = Vec::new();
                t.when.triggers(&def.params, &mut triggers);
                for p in triggers {
                    self.values[p] = 0.0;
                }
                let (to, fade) = (t.to, t.fade);
                self.go(index, to, fade);
                taken.push((index, current, to));
            }
        }
        (fired, taken)
    }

    /// Clears triggers no transition used.
    pub fn clear_triggers(&mut self, def: &AnimDef) {
        for (value, param) in self.values.iter_mut().zip(&def.params) {
            if param.kind == ParamKind::Trigger {
                *value = 0.0;
            }
        }
    }

    /// What each layer shows now.
    pub fn pose(&self, def: &AnimDef, clips: &HashMap<String, ClipTiming>, last: &[LayerPose]) -> Vec<LayerPose> {
        def.layers
            .iter()
            .enumerate()
            .map(|(index, layer)| {
                let run = &self.layers[index];
                let mut states: Vec<(&StateRun, f32)> = vec![(&run.current, run.weight)];
                states.extend(run.fading.iter().map(|(s, w, _)| (s, *w)));
                let total: f32 = states.iter().map(|(_, w)| w).sum();
                if total <= 1e-6 {
                    states = vec![(&run.current, 1.0)];
                }
                let total: f32 = states.iter().map(|(_, w)| w).sum();
                let mut present = 0.0;
                let mut out: Vec<ClipPose> = Vec::new();
                for (state, weight) in states {
                    let def = &layer.states[state.state];
                    if matches!(def.motion, Motion::None) {
                        continue;
                    }
                    present += weight / total;
                    for (clip, share) in blend_weights(&def.motion, &self.values) {
                        let w = weight / total * share;
                        if w <= 0.0 {
                            continue;
                        }
                        let time = clip_time(clips, &clip, state.phase, def.looping);
                        match out.iter_mut().find(|c| c.clip == clip) {
                            Some(c) => {
                                if w > c.weight {
                                    c.time = time;
                                }
                                c.weight += w;
                            }
                            None => out.push(ClipPose { clip, weight: w, time, before: time, loops: 0 }),
                        }
                    }
                }
                // Where each clip was last frame (for root motion).
                if let Some(last) = last.get(index) {
                    for clip in &mut out {
                        if let Some(old) = last.clips.iter().find(|c| c.clip == clip.clip) {
                            clip.before = old.time;
                            clip.loops = u32::from(clip.time < old.time);
                        }
                    }
                }
                let weight = present * amount(&layer.weight, &self.values).clamp(0.0, 1.0);
                LayerPose { weight: if index == 0 { 1.0 } else { weight }, clips: out }
            })
            .collect()
    }
}

fn amount(amount: &Amount, values: &[f32]) -> f32 {
    match amount {
        Amount::Fixed(n) => *n,
        Amount::Param(p) => values[*p],
    }
}

/// Moves a state on by `dt`: its phase grows by `dt` over the length of what it plays (the
/// blended length, for blend spaces, so their clips keep step).
fn advance(layer: &LayerDef, values: &[f32], clips: &HashMap<String, ClipTiming>, run: &mut StateRun, dt: f32) {
    let state = &layer.states[run.state];
    let speed = amount(&state.speed, values);
    let mut length = 0.0;
    for (clip, share) in blend_weights(&state.motion, values) {
        if let Some(t) = clips.get(&clip) {
            length += share * t.duration / t.speed.max(1e-4);
        }
    }
    run.phase += if length > 1e-6 { dt * speed / length } else { dt * speed };
    // Steps that add up to a whole loop land on it, not a hair short of it.
    if (run.phase - run.phase.round()).abs() < 1e-5 {
        run.phase = run.phase.round();
    }
    if !state.looping {
        run.phase = run.phase.min(1.0);
    }
}

fn clip_time(clips: &HashMap<String, ClipTiming>, clip: &str, phase: f32, looping: bool) -> f32 {
    let duration = clips.get(clip).map_or(0.0, |c| c.duration);
    if looping { phase.fract() * duration } else { phase.min(1.0) * duration }
}

/// The current state's biggest clip, with its times before and after this step.
fn dominant_clip_times(layer: &LayerDef, values: &[f32], clips: &HashMap<String, ClipTiming>, before: &StateRun, after: &StateRun) -> Option<(String, f32, f32, u32)> {
    let state = &layer.states[after.state];
    let (clip, _) = blend_weights(&state.motion, values).into_iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    let from = clip_time(clips, &clip, before.phase, state.looping);
    let to = clip_time(clips, &clip, after.phase, state.looping);
    let loops = if state.looping { (after.phase.floor() - before.phase.floor()).max(0.0) as u32 } else { 0 };
    // The very first frame of a state starts at 0, events at 0 included.
    let from = if before.phase == 0.0 && after.phase > 0.0 { -1e-6 } else { from };
    Some((clip, from, to, loops))
}

/// Whether time went past `at` going from `from` to `to`, round `loops` times.
fn crossed(at: f32, from: f32, to: f32, loops: u32) -> bool {
    match loops {
        0 => at > from && at <= to,
        1 => at > from || at <= to,
        _ => true,
    }
}

fn holds(cond: &Cond, values: &[f32], done: bool, time: f32) -> bool {
    match cond {
        Cond::True => true,
        Cond::Param(p) => values[*p] != 0.0,
        Cond::Done => done,
        Cond::Not(c) => !holds(c, values, done, time),
        Cond::And(a, b) => holds(a, values, done, time) && holds(b, values, done, time),
        Cond::Or(a, b) => holds(a, values, done, time) || holds(b, values, done, time),
        Cond::Compare(a, op, b) => {
            let v = |o: &Operand| match o {
                Operand::Param(p) => values[*p],
                Operand::Time => time,
                Operand::Number(n) => *n,
            };
            let (a, b) = (v(a), v(b));
            match op {
                Op::Less => a < b,
                Op::LessEq => a <= b,
                Op::Greater => a > b,
                Op::GreaterEq => a >= b,
                Op::Equal => (a - b).abs() < 1e-6,
                Op::NotEqual => (a - b).abs() >= 1e-6,
            }
        }
    }
}

/// Each clip's share of a state, from the params its blend space reads.
pub fn blend_weights(motion: &Motion, values: &[f32]) -> Vec<(String, f32)> {
    match motion {
        Motion::None => Vec::new(),
        Motion::Clip(clip) => vec![(clip.clone(), 1.0)],
        Motion::Blend1 { param, points } => {
            let v = values[*param];
            let mut sorted: Vec<&(String, f32)> = points.iter().collect();
            sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
            let first = sorted[0];
            let last = sorted[sorted.len() - 1];
            if v <= first.1 {
                return vec![(first.0.clone(), 1.0)];
            }
            if v >= last.1 {
                return vec![(last.0.clone(), 1.0)];
            }
            let i = sorted.windows(2).position(|w| v >= w[0].1 && v <= w[1].1).unwrap_or(0);
            let (a, b) = (sorted[i], sorted[i + 1]);
            let t = if b.1 > a.1 { (v - a.1) / (b.1 - a.1) } else { 0.0 };
            vec![(a.0.clone(), 1.0 - t), (b.0.clone(), t)]
        }
        Motion::Blend2 { params, points } => {
            let p = Vec2::new(values[params[0]], values[params[1]]);
            // Gradient band interpolation: each clip's weight falls off towards every other.
            let mut weights: Vec<f32> = points
                .iter()
                .enumerate()
                .map(|(i, (_, pi))| {
                    points.iter().enumerate().filter(|(j, _)| *j != i).fold(1.0f32, |w, (_, (_, pj))| {
                        let edge = *pj - *pi;
                        let len = edge.length_squared();
                        if len < 1e-9 { w } else { w.min((1.0 - (p - *pi).dot(edge) / len).clamp(0.0, 1.0)) }
                    })
                })
                .collect();
            let total: f32 = weights.iter().sum();
            if total <= 1e-9 {
                // Outside them all: the nearest.
                let nearest = points.iter().enumerate().min_by(|a, b| (a.1.1 - p).length_squared().total_cmp(&(b.1.1 - p).length_squared())).map_or(0, |(i, _)| i);
                weights = (0..points.len()).map(|i| if i == nearest { 1.0 } else { 0.0 }).collect();
            } else {
                for w in &mut weights {
                    *w /= total;
                }
            }
            points.iter().zip(weights).filter(|(_, w)| *w > 0.0).map(|((c, _), w)| (c.clone(), w)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::def::AnimDef;

    fn timings(list: &[(&str, f32)]) -> HashMap<String, ClipTiming> {
        list.iter().map(|(n, d)| (n.to_string(), ClipTiming { duration: *d, speed: 1.0, events: Vec::new() })).collect()
    }

    const FILE: &str = r#"
[params]
speed = 0.0
jump = "trigger"
[states]
idle = "Idle"
move = { blend = "speed", clips = { Walk = 1.0, Run = 3.0 } }
jump = { clip = "Jump", loop = false }
[[transitions]]
from = "idle"
to = "move"
when = "speed > 0.1"
fade = 0.5
[[transitions]]
from = "move"
to = "idle"
when = "speed <= 0.1"
fade = 0.5
[[transitions]]
from = "any"
to = "jump"
when = "jump"
fade = 0
[[transitions]]
from = "jump"
to = "idle"
fade = 0
"#;

    #[test]
    fn transitions_crossfade_and_triggers() {
        let def = AnimDef::parse(FILE).unwrap();
        let clips = timings(&[("Idle", 2.0), ("Walk", 1.0), ("Run", 0.5), ("Jump", 1.0)]);
        let mut m = Machine::new(&def);
        let name = |m: &Machine| def.layers[0].states[m.layers[0].current.state].name.clone();
        assert_eq!(name(&m), "idle");
        let (speed, jump) = (def.param("speed").unwrap(), def.param("jump").unwrap());
        m.values[speed] = 2.0; // between walk and run
        let (_, taken) = m.step(&def, &clips, 0.1);
        assert_eq!(taken.len(), 1);
        assert_eq!(name(&m), "move");
        m.step(&def, &clips, 0.25);
        let pose = m.pose(&def, &clips, &[]);
        let weight = |c: &str| pose[0].clips.iter().find(|p| p.clip == c).map_or(0.0, |p| p.weight);
        assert!((weight("Idle") - 0.5).abs() < 1e-4, "half way through the fade: {pose:?}");
        assert!((weight("Walk") - 0.25).abs() < 1e-4 && (weight("Run") - 0.25).abs() < 1e-4, "{pose:?}");
        m.step(&def, &clips, 0.3);
        assert!(m.layers[0].fading.is_empty(), "the fade is over");

        // A trigger: used by the transition it starts.
        m.values[jump] = 1.0;
        m.step(&def, &clips, 0.01);
        assert_eq!(name(&m), "jump");
        assert_eq!(m.values[jump], 0.0, "used up");
        // Played through: back to idle (`when` left out means done).
        m.step(&def, &clips, 1.0);
        m.values[speed] = 0.0;
        m.step(&def, &clips, 0.01);
        assert_eq!(name(&m), "idle");
    }

    #[test]
    fn events_fire_once_each_time_round() {
        let def = AnimDef::parse("[clips.Walk]\nevents = { \"0.0\" = \"start\", \"0.5\" = \"step\" }\n[states]\nwalk = \"Walk\"").unwrap();
        let mut clips = timings(&[("Walk", 1.0)]);
        clips.get_mut("Walk").unwrap().events = def.clips["Walk"].events.clone();
        let mut m = Machine::new(&def);
        let names = |f: Vec<Fired>| f.into_iter().map(|f| f.name).collect::<Vec<_>>();
        assert_eq!(names(m.step(&def, &clips, 0.4).0), vec!["start"]);
        assert_eq!(names(m.step(&def, &clips, 0.2).0), vec!["step"]);
        assert!(m.step(&def, &clips, 0.2).0.is_empty());
        assert_eq!(names(m.step(&def, &clips, 0.3).0), vec!["start"], "round again");
    }

    #[test]
    fn blend_spaces() {
        let one = Motion::Blend1 { param: 0, points: vec![("A".into(), 0.0), ("B".into(), 2.0)] };
        assert_eq!(blend_weights(&one, &[0.5]), vec![("A".into(), 0.75), ("B".into(), 0.25)]);
        assert_eq!(blend_weights(&one, &[5.0]), vec![("B".into(), 1.0)]);
        let two = Motion::Blend2 {
            params: [0, 1],
            points: vec![("Idle".into(), Vec2::ZERO), ("Left".into(), Vec2::new(-1.0, 0.0)), ("Right".into(), Vec2::X), ("Fwd".into(), Vec2::Y)],
        };
        assert_eq!(blend_weights(&two, &[1.0, 0.0]), vec![("Right".into(), 1.0)], "exactly on a clip");
        let mid = blend_weights(&two, &[0.5, 0.5]);
        let total: f32 = mid.iter().map(|(_, w)| w).sum();
        assert!((total - 1.0).abs() < 1e-5 && mid.iter().all(|(c, _)| c != "Left"), "{mid:?}");
    }
}
