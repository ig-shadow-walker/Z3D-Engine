//! The weight operations as `do` takes them, and the weights' side of a batch: what it's measured
//! against, and taking it back when the character moves worse than before.

use glam::DVec3;
use serde_json::{Value, json};

use super::joints::Joints;
use super::judge::{self, Check, Kind};
use super::mend::{self, Brush, Tool, Where};
use super::ops::{Args, Cursor};
use super::skin::Held;
use super::stances;
use super::work::Work;

/// Weights this much worse than before are taken back.
const WORSE: f32 = 1.02;

/// What a batch started from.
pub struct Before {
    held: Vec<Held>,
    text: String,
    check: Check,
    keep: bool,
}

fn is(op: &Value) -> bool {
    op["op"].as_str().is_some_and(|n| n.starts_with("weights-"))
}

/// Opens the skin when a batch changes weights, and measures it unless it only paints.
pub fn begin(work: &mut Work, list: &[Value]) -> Result<Option<Before>, String> {
    if !list.iter().any(is) {
        return Ok(None);
    }
    if !work.doc.model.to_lowercase().ends_with(".glb") {
        return Err(format!(
            "skin weights are kept in the character's own file, and only a GLB can be changed. `z3d zetta import {}` makes one of it; then {{\"op\":\"file\",\"model\":\"<that GLB>\"}} uses it here",
            work.doc.model
        ));
    }
    let painted = list.iter().filter(|o| is(o)).all(|o| o["op"] == "weights-paint");
    work.skin()?;
    let check = if painted { Check::default() } else { work.judge()? };
    work.asked = check.clone();
    Ok(Some(Before { held: work.skin()?.held.clone(), text: work.doc.write(), check, keep: painted || list.iter().any(|o| is(o) && o["keep"] == true) }))
}

/// Measures again, takes a change for the worse back, and says how it stands.
pub fn finish(work: &mut Work, before: Before, list: &[Value], out: &mut [Value]) -> Result<(), String> {
    let painted = list.iter().filter(|o| is(o)).all(|o| o["op"] == "weights-paint");
    if painted {
        return Ok(());
    }
    // Animations changed in the same batch: the old weights are measured on the new ones.
    let was = if work.doc.write() == before.text {
        before.check
    } else {
        let now = std::mem::replace(&mut work.skin()?.held, before.held);
        let check = work.judge()?;
        work.skin()?.held = now;
        check
    };
    let now = work.judge()?;
    if !before.keep && now.score() > was.score() * WORSE + 1e-4 {
        return Err(format!("the character would move worse with that (score {} instead of {}, less is better), so the weights are as they were. \"keep\": true keeps it all the same", mend::tidy(now.score()), mend::tidy(was.score())));
    }
    let v = summary(work, &now, 8)?;
    if let Some((_, last)) = list.iter().zip(out).rfind(|(o, _)| is(o)) {
        last["score_before"] = json!(mend::tidy(was.score()));
        last["now"] = v;
    }
    Ok(())
}

/// How the weights stand: the score, and the first of the troubles.
pub fn summary(work: &mut Work, check: &Check, most: usize) -> Result<Value, String> {
    work.skin()?;
    let joints = Joints::new(&work.rig);
    let skin = work.skin.as_ref().unwrap();
    let mut v = json!({
        "score": mend::tidy(check.score()),
        "bad": check.bad(),
        "troubles": check.troubles.iter().take(most).map(|t| t.tell(skin, &joints)).collect::<Vec<_>>(),
    });
    if check.troubles.len() > most {
        v["more"] = json!(check.troubles.len() - most);
    }
    Ok(v)
}

impl Work {
    /// What's wrong with the weights, in the test poses and every animation.
    pub fn judge(&mut self) -> Result<Check, String> {
        self.skin()?;
        let skin = self.skin.as_ref().unwrap();
        let key = skin.mark() + &self.doc.write();
        if let Some((k, c)) = &self.judged
            && *k == key
        {
            return Ok(c.clone());
        }
        let joints = Joints::new(&self.rig);
        let check = judge::check(skin, &joints, &stances::every(self, &joints, skin.rest.len()));
        self.judged = Some((key, check.clone()));
        Ok(check)
    }
}

/// The points an operation names.
fn place(work: &Work, a: &Args) -> Result<Where, String> {
    let (rig, skin) = (&work.rig, work.skin.as_ref().unwrap());
    let trouble = a
        .text("trouble")
        .map(|t| work.asked.find(t).cloned().ok_or_else(|| format!("there's no trouble {t} now: `z3d animate weights` gives the ones there are, and their numbers change with every mend")))
        .transpose()?;
    let radius = (a.number("radius").unwrap_or(0.1).max(0.001) * rig.metre) as f32;
    let middle = match (a.text("near"), a.spot("at")) {
        (Some(_), Some(_)) => return Err("give \"near\" or \"at\", not both".into()),
        (Some(b), None) => Some(Joints::new(rig).at(work.bone(b)?)),
        (None, at) => at.map(|p| rig.to_scene(p).as_vec3()),
    };
    let high = |k: &str| a.number(k).map(|y| (y * rig.metre) as f32);
    Ok(Where {
        trouble,
        part: a.text("part").map(|p| skin.part(p)).transpose()?,
        near: middle.map(|m| (m, radius)),
        side: a.text("side").map(|s| if s == "left" { 1.0 } else { -1.0 }),
        above: high("above"),
        below: high("below"),
    })
}

fn bones(work: &Work, a: &Args) -> Result<Option<Vec<usize>>, String> {
    a.names("bones").map(|l| l.into_iter().map(|b| work.bone(b)).collect()).transpose()
}

/// Works on the skin with the joints beside it.
fn on<T>(work: &mut Work, act: impl FnOnce(&mut super::skin::Skin, &Joints) -> Result<T, String>) -> Result<T, String> {
    let joints = Joints::new(&work.rig);
    act(work.skin.as_mut().unwrap(), &joints)
}

pub(super) fn take_off(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let (at, bones) = (place(work, a)?, bones(work, a)?);
    on(work, |s, j| mend::take_off(s, j, &at, bones))
}

pub(super) fn give(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let (at, bones, to) = (place(work, a)?, bones(work, a)?, work.bone(a.text("to").unwrap())?);
    let amount = a.number("amount").unwrap_or(1.0).clamp(0.0, 1.0) as f32;
    on(work, |s, j| mend::give(s, j, &at, to, bones, amount))
}

pub(super) fn smooth(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = place(work, a)?;
    let reach = a.number("spread").map(|m| (m * work.rig.metre) as f32);
    let amount = a.number("amount").unwrap_or(0.6).clamp(0.05, 1.0) as f32;
    on(work, |s, j| mend::even(s, j, &at, amount, reach.unwrap_or(0.03 * j.height).clamp(0.002 * j.height, 0.2 * j.height)))
}

pub(super) fn follow(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let t = place(work, a)?.trouble.unwrap();
    let round = t.between.map(|b| b.0).filter(|_| t.kind == Kind::StaysBehind);
    match round {
        None => on(work, |s, j| mend::follow(s, j, &t)),
        Some(b) => better(work, &[("the bones near it", &|s, j| mend::follow(s, j, &t)), ("the body's shape", &|s, j| mend::weigh_from_shape(s, j, Some(t.part), j.region(b)))]),
    }
}

pub(super) fn mirror(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let part = place(work, a)?.part;
    let from = if a.text("from") == Some("left") { 1.0 } else { -1.0 };
    on(work, |s, j| mend::mirror(s, j, from, part))
}

pub(super) fn again(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let part = place(work, a)?.part;
    // Clothes that are parts of their own do well with the first, a dressed body of one mesh with the second.
    better(work, &[("what the parts go round", &|s, j| mend::weigh_again(s, j, part)), ("the body's shape", &|s, j| mend::weigh_from_shape(s, j, part, None))])
}

type Try<'a> = &'a dyn Fn(&mut super::skin::Skin, &Joints) -> Result<Value, String>;

/// Does each of these from the same start and keeps the one that moves best. Says which.
fn better(work: &mut Work, tries: &[(&str, Try)]) -> Result<Value, String> {
    let was = work.skin()?.held.clone();
    let mut best: Option<(f32, Value, Vec<Held>)> = None;
    let mut wrong = None;
    for (from, act) in tries {
        match on(work, act) {
            Ok(mut v) => {
                let score = work.judge()?.score();
                if best.as_ref().is_none_or(|b| score < b.0) {
                    v["from"] = json!(from);
                    best = Some((score, v, work.skin()?.held.clone()));
                }
            }
            Err(e) => wrong = wrong.or(Some(e)),
        }
        work.skin()?.held.clone_from(&was);
    }
    let Some((_, v, held)) = best else { return Err(wrong.unwrap_or_default()) };
    work.skin()?.held = held;
    Ok(v)
}

pub(super) fn fix(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = place(work, a)?;
    let most = a.whole("most").unwrap_or(12).clamp(1, 100) as usize;
    let first = work.judge()?;
    let list = {
        let joints = Joints::new(&work.rig);
        stances::every(work, &joints, work.skin.as_ref().unwrap().rest.len())
    };
    on(work, |s, j| {
        let (told, _) = mend::fix(s, j, &list, &first, at.trouble.as_ref(), at.part, most);
        if told["mended"].as_array().is_some_and(Vec::is_empty) {
            return Err(match told.get("not_mended").and_then(Value::as_array).filter(|l| !l.is_empty()) {
                Some(l) => format!("nothing tried made it better: {}. Look at it (`z3d animate look --weights`) and mend it by hand", l.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; ")),
                None => "there's nothing bad to mend".into(),
            });
        }
        Ok(told)
    })
}

/// The brush an operation, or the window's stroke, describes.
pub fn brush(work: &Work, a: &Args) -> Result<Brush, String> {
    let tool = match a.text("tool") {
        Some("remove") => Tool::Remove,
        Some("smooth") => Tool::Smooth,
        _ => Tool::Add,
    };
    let bone = match a.text("bone") {
        Some(b) => work.bone(b)?,
        None if tool == Tool::Smooth => work.rig.bones().next().unwrap_or(0),
        None => return Err("say which \"bone\" to paint (only smooth goes without)".into()),
    };
    Ok(Brush {
        tool,
        bone,
        radius: (a.number("radius").unwrap_or(0.05).max(0.001) * work.rig.metre) as f32,
        strength: a.number("strength").unwrap_or(0.3).clamp(0.01, 1.0) as f32,
        part: a.text("part").map(|p| work.skin.as_ref().unwrap().part(p)).transpose()?,
        mirror: a.yes("mirror").unwrap_or(false),
    })
}

/// Dabs of the brush. Says which points changed.
pub fn strokes(work: &mut Work, a: &Args) -> Result<Vec<usize>, String> {
    let brush = brush(work, a)?;
    let dabs: Vec<DVec3> = a.spots("dabs").unwrap_or_default().into_iter().map(|p| work.rig.to_scene(p)).collect();
    let mut done: Vec<usize> = on(work, |s, j| Ok(dabs.iter().flat_map(|p| mend::dab(s, j, &brush, p.as_vec3())).collect()))?;
    done.sort_unstable();
    done.dedup();
    Ok(done)
}

pub(super) fn paint(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let done = strokes(work, a)?;
    if done.is_empty() { Err("the brush reached nothing that bone can carry".into()) } else { Ok(json!({ "points": done.len() })) }
}

/// The weights as `z3d animate weights` tells them: each part with the bones that carry it.
pub fn parts(work: &mut Work) -> Result<Value, String> {
    let label = |work: &Work, i: usize| Joints::new(&work.rig).name(i);
    let skin = work.skin()?;
    let mut list = Vec::new();
    for (k, p) in skin.parts.iter().enumerate() {
        let mut sum = super::skin::Mix::default();
        skin.points_of(k).for_each(|v| sum.add_all(skin.held[v], 1.0));
        let all = sum.total().max(1e-9);
        sum.0.sort_by(|a, b| b.1.total_cmp(&a.1));
        list.push((p.name.clone(), skin.points_of(k).count(), sum.0.into_iter().map(|(b, w)| (b, w / all)).collect::<Vec<_>>()));
    }
    Ok(list
        .into_iter()
        .map(|(name, points, by)| {
            let most: serde_json::Map<String, Value> = by.iter().take(12).filter(|b| b.1 >= 0.001).map(|(b, w)| (label(work, *b), json!((*w as f64 * 1000.0).round() / 1000.0))).collect();
            json!({ "part": name, "points": points, "bones": by.len(), "held_by": most })
        })
        .collect())
}

impl Work {
    /// The colours that show the weights: every bone's own, or how much one bone holds. For a trouble's
    /// number, the bone behind it, and the trouble.
    pub fn shown(&mut self, what: &str) -> Result<(Vec<[f32; 3]>, Option<judge::Trouble>), String> {
        use super::look::{bone_color, weight_color};
        if what == "all" {
            let rig_bones: Vec<usize> = self.rig.bones().collect();
            let skin = self.skin()?;
            let of = |b: usize| bone_color(rig_bones.iter().position(|r| *r == b).unwrap_or(0));
            let known: std::collections::HashMap<usize, [f32; 3]> = skin.bones().into_iter().map(|b| (b, of(b))).collect();
            let colors = skin.held.iter().map(|h| h.iter().fold([0.0; 3], |sum: [f32; 3], (b, w)| std::array::from_fn(|k| sum[k] + known[&b][k] * w))).collect();
            return Ok((colors, None));
        }
        let number = what.strip_prefix('w').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        let trouble = if number { self.judge()?.find(what).cloned().map_or_else(|| Err(format!("there's no trouble {what}: `z3d animate weights` gives the ones there are")), |t| Ok(Some(t)))? } else { None };
        let bone = match &trouble {
            Some(t) => t.wrong.or(t.between.map(|b| b.0)).ok_or("that trouble has no one bone to show")?,
            None => self.bone(what)?,
        };
        self.skin()?;
        let joints = Joints::new(&self.rig);
        // A trouble's joint with its twist bones and fingers; a bone someone names, only that.
        let counts = |b: usize| b == bone || (number && joints.main(b) == bone);
        let colors = self.skin.as_ref().unwrap().held.iter().map(|h| weight_color(h.iter().filter(|(b, _)| counts(*b)).map(|h| h.1).sum())).collect();
        Ok((colors, trouble))
    }

    /// Test poses by name, or the one a trouble is worst in when that's no clip of the file.
    pub fn stances(&self, names: &[String], worst: Option<&judge::Trouble>) -> Result<Vec<stances::Stance>, String> {
        let joints = Joints::new(&self.rig);
        let mut all = stances::tests(&joints);
        let Some(t) = worst else {
            if names.iter().any(|n| n == "all") {
                return Ok(all);
            }
            let list: Vec<String> = all.iter().map(|s| s.name.clone()).collect();
            return names.iter().map(|n| list.iter().position(|l| l == n.trim()).map(|k| stances::Stance { name: list[k].clone(), frame: None, pose: all[k].pose.clone() }).ok_or_else(|| format!("no test pose is called \"{n}\": there is {}", list.join(", ")))).collect();
        };
        if t.frame.is_none() {
            all.retain(|s| s.name == t.pose);
            return Ok(all);
        }
        // Its own animations stand in while the file has none.
        let take = self.scene.takes().into_iter().find(|k| k.name == t.pose).filter(|_| self.doc.clip(&t.pose).is_none());
        Ok(take.map(|k| super::retarget::import_take(&self.rig, &k)).map(|c| stances::Stance { name: t.pose.clone(), frame: t.frame, pose: self.pose(&c, t.frame.unwrap() as f64) }).into_iter().collect())
    }
}
