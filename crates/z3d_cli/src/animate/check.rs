//! Looks for the mistakes that make an animation feel wrong, frame by frame. (From Neko
//! Animator, MIT: see NOTICE.md.)

use std::collections::BTreeMap;

use glam::DVec3;
use serde_json::{Value, json};

use super::clip::Clip;
use super::moves::spans;
use super::names::{Part, SIDES, Side};
use super::pose::Pose;
use super::rig::{Limb, LimbKind, Rig};

struct Finding {
    what: &'static str,
    at: String,
    frames: (i32, i32),
    centimetres: Option<f64>,
    fix: &'static str,
}

/// What's wrong with a clip, and how to fix each thing.
pub fn check(rig: &Rig, clip: &Clip, limbs: &[Limb]) -> Value {
    let h = rig.height;
    let mut watched: BTreeMap<usize, Vec<DVec3>> = limbs.iter().map(|l| (l.end, vec![])).collect();
    for i in [rig.hips(), rig.slot(Side::Center, Part::Head)].into_iter().chain(SIDES.map(|s| rig.slot(s, Part::Toes))).flatten() {
        watched.entry(i).or_default();
    }
    let mut missed: BTreeMap<String, Vec<i32>> = BTreeMap::new();
    for f in 0..=clip.length {
        let (pose, out) = Pose::of(rig, clip, f as f64, limbs);
        for id in out {
            missed.entry(id).or_default().push(f);
        }
        for (i, path) in &mut watched {
            path.push(pose.at(*i));
        }
    }
    let label = |i: usize| rig.nodes[i].label.clone();
    let cm = |x: f64| Some((x / rig.metre * 1000.0).round() / 10.0);
    let mut found: Vec<Finding> = Vec::new();
    for (id, hit) in &missed {
        for frames in spans(hit) {
            found.push(Finding { what: "a pin is out of reach, so it pulls loose", at: id.clone(), frames, centimetres: None, fix: "move the body closer to it there, or unpin it" });
        }
    }
    let legs: Vec<&Limb> = limbs.iter().filter(|l| l.kind == LimbKind::Leg).collect();
    let feet: Vec<usize> = watched.keys().copied().filter(|i| legs.iter().any(|l| l.end == *i || rig.nodes[*i].up == Some(l.end))).collect();
    for i in feet {
        let (rest, path) = (rig.nodes[i].rest_p.y, &watched[&i]);
        let low: Vec<i32> = (0..path.len()).filter(|f| path[*f].y < rest - h * 0.006).map(|f| f as i32).collect();
        for s in spans(&low) {
            let deepest = path[s.0 as usize..=s.1 as usize].iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
            found.push(Finding { what: "goes below the floor", at: label(i), frames: s, centimetres: cm(rest - deepest), fix: "raise the hips, or bend that leg more with reach" });
        }
    }
    // Walking on the spot slides backwards under the body all the time, and has to.
    let on_the_spot = clip.looping && rig.hips().is_some_and(|h_| watched[&h_].iter().all(|p| (*p - watched[&h_][0]).with_y(0.0).length() < h * 0.12));
    let mut treadmill = Vec::new();
    for l in legs {
        let (rest, path) = (rig.nodes[l.end].rest_p.y, &watched[&l.end]);
        // On the floor in both frames, yet it moved sideways.
        let step = |f: usize| (path[f].x - path[f - 1].x).hypot(path[f].z - path[f - 1].z);
        let on = |f: usize| path[f].y < rest + h * 0.008;
        let slid: Vec<i32> = (1..path.len()).filter(|f| on(*f) && on(*f - 1) && step(*f) > h * 0.0006).map(|f| f as i32).collect();
        for s in spans(&slid) {
            let far: f64 = (s.0..=s.1).map(|f| step(f as usize)).sum();
            if on_the_spot && far > h * 0.08 {
                treadmill.push(l.id.as_str());
            } else if far > h * 0.006 {
                found.push(Finding { what: "slides along the floor", at: l.id.clone(), frames: (s.0 - 1, s.1), centimetres: cm(far), fix: "pin it there" });
            }
        }
    }
    for (&i, p) in &watched {
        for f in 2..p.len().saturating_sub(1) {
            let now = p[f].distance(p[f - 1]);
            if now > h * 0.05 && now > 4.0 * p[f - 1].distance(p[f - 2]).max(p[f + 1].distance(p[f])) {
                found.push(Finding { what: "jumps between two frames", at: label(i), frames: (f as i32 - 1, f as i32), centimetres: cm(now), fix: "take out a key there, or ease the pin" });
            }
        }
        let gap = p[p.len() - 1].distance(p[0]);
        if clip.looping && gap > h * 0.01 {
            found.push(Finding { what: "the loop doesn't meet: the last frame differs from the first", at: label(i), frames: (clip.length, 0), centimetres: cm(gap), fix: "tidy close-loop, tidy in-place for a walk, or set loop to false" });
        }
    }
    let more = found.len().saturating_sub(40);
    let list: Vec<Value> = found
        .into_iter()
        .take(40)
        .map(|f| {
            let mut v = json!({ "what": f.what, "where": f.at, "frames": [f.frames.0, f.frames.1], "fix": f.fix });
            if let Some(c) = f.centimetres {
                v["centimetres"] = json!(c);
            }
            v
        })
        .collect();
    let mut out = json!({ "clip": clip.name, "ok": list.is_empty(), "findings": list });
    if !treadmill.is_empty() {
        treadmill.dedup();
        out["note"] = json!(format!("Walks on the spot: {} moves along the floor, as it should when the game moves the character. Move it as fast as the feet do.", treadmill.join(" and ")));
    }
    if more > 0 {
        out["more"] = json!(more);
    }
    out
}
