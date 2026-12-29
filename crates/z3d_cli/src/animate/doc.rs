//! The file an animation is made in: `animations/<name>.moves.json` in the game's folder, with
//! every key and pin still editable. The game itself plays the GLB made from it.
//!
//! Agents and the editor window change the same file, so each sees the other's work. A change is
//! written whole or not at all, one at a time, and every state is kept in `.z3d/animate/<name>/`
//! for undo.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use super::skin::{Change, Held};
use super::clip::{Clip, Fit, Hold, Id, Picture, Pin};
use super::curve::{Ease, Key, Track};

/// Something the character holds or wears. It hangs on one bone and follows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Prop {
    pub name: String,
    pub bone: String,
    /// `sword` for the built-in one, or a model in the game.
    pub model: String,
    /// Metres from where it sits by itself.
    pub at: [f64; 3],
    /// Degrees: pitch, yaw, roll about the same directions.
    pub turn: [f64; 3],
    pub size: f64,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Doc {
    /// The character, from the game's folder: `assets/models/hero.glb`.
    pub model: String,
    /// Where the game's GLB goes after every change. None: only when asked.
    pub out: Option<String>,
    /// Bones made into the tip of a limb of their own.
    pub limbs: Vec<String>,
    pub props: Vec<Prop>,
    pub clips: Vec<Clip>,
}

fn round(v: f64) -> f64 {
    (v * 1e6).round() / 1e6 + 0.0
}

fn numbers(v: &[f64]) -> Value {
    Value::Array(v.iter().map(|x| number(*x)).collect())
}

/// Whole numbers without their `.0`.
fn number(v: f64) -> Value {
    let v = round(v);
    if v.fract() == 0.0 && v.abs() < 1e15 { json!(v as i64) } else { json!(v) }
}

fn fixed<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let list: Vec<f64> = v.as_array()?.iter().filter_map(Value::as_f64).collect();
    list.try_into().ok()
}

fn whole(v: &Value) -> Option<i32> {
    v.as_f64().map(|f| f.round() as i32)
}

impl Clip {
    /// All but the keys.
    pub fn head(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("name".into(), json!(self.name));
        m.insert("fps".into(), json!(self.fps));
        m.insert("length".into(), json!(self.length));
        m.insert("loop".into(), json!(self.looping));
        if !self.pins.is_empty() {
            let pins = self.pins.iter().map(|p| json!({ "limb": p.limb, "from": p.start, "to": p.end, "pos": numbers(&p.pos), "rot": numbers(&p.rot), "hold_angle": p.hold_angle, "ease": p.ease }));
            m.insert("pins".into(), pins.collect());
        }
        if !self.holds.is_empty() {
            m.insert("holds".into(), self.holds.iter().map(|h| json!({ "prop": h.prop, "from": h.f, "bone": h.bone, "at": numbers(&h.at), "turn": numbers(&h.turn) })).collect());
        }
        if !self.pictures.is_empty() {
            let pictures = self.pictures.iter().map(|p| {
                let mut v = json!({ "frame": p.f, "file": p.file, "view": number(p.view), "points": p.points.iter().map(|(k, v)| (k.clone(), numbers(v))).collect::<Map<_, _>>() });
                if let Some(f) = p.fit {
                    v["fit"] = json!({ "view": f.view, "scale": f.scale, "x": f.x, "y": f.y });
                }
                v
            });
            m.insert("pictures".into(), pictures.collect());
        }
        m
    }

    pub fn key_json(k: &Key) -> Value {
        let mut v = vec![json!(k.f)];
        v.extend(k.v.iter().map(|x| number(*x)));
        if k.e != Ease::Auto {
            v.push(json!(k.e.name()));
        }
        Value::Array(v)
    }

    #[cfg(test)]
    pub fn json(&self) -> Value {
        let mut m = self.head();
        m.insert("tracks".into(), Value::Object(self.tracks.iter().map(|(id, t)| (id.to_string(), t.iter().map(Clip::key_json).collect())).collect()));
        Value::Object(m)
    }

    fn read(v: &Value) -> Result<Clip, String> {
        let name = v["name"].as_str().ok_or("a clip has no name")?.to_string();
        let bad = |what: &str| format!("clip \"{name}\": {what}");
        let mut clip = Clip::empty(&name, whole(&v["fps"]).unwrap_or(30).clamp(1, 240), whole(&v["length"]).ok_or_else(|| bad("it has no length"))?.clamp(1, 100_000));
        clip.looping = v["loop"].as_bool().unwrap_or(true);
        for (id, keys) in v["tracks"].as_object().into_iter().flatten() {
            let id_ = Id::parse(id).ok_or_else(|| bad(&format!("no track is called {id}: they're <bone>|q, |p or |s, or <face shape>|w")))?;
            let width = match id_.channel {
                super::clip::Channel::Q => 4,
                super::clip::Channel::W => 1,
                _ => 3,
            };
            let mut track = Track::new();
            for k in keys.as_array().into_iter().flatten() {
                let list = k.as_array().ok_or_else(|| bad(&format!("track {id} has a key that isn't a list")))?;
                let v: Vec<f64> = list.iter().skip(1).filter_map(Value::as_f64).collect();
                let (Some(f), true) = (list.first().and_then(whole), v.len() == width) else {
                    return Err(bad(&format!("track {id} has a key that isn't [frame, {width} numbers]: {k}")));
                };
                let e = match list.last().and_then(Value::as_str) {
                    Some(e) => Ease::parse(e).ok_or_else(|| bad(&format!("no easing is called {e}")))?,
                    None => Ease::Auto,
                };
                // The file's rounded numbers stay as they are, so reading and writing changes nothing.
                let off = id_.turns() && (v.iter().map(|x| x * x).sum::<f64>() - 1.0).abs() > 1e-5;
                super::curve::set_key(&mut track, f, if off { super::curve::normalize_quat(v) } else { v }, Some(e));
            }
            if !track.is_empty() {
                clip.tracks.insert(id_, track);
            }
        }
        for p in v["pins"].as_array().into_iter().flatten() {
            clip.add_pin(Pin {
                limb: p["limb"].as_str().ok_or_else(|| bad("a pin has no limb"))?.into(),
                start: whole(&p["from"]).unwrap_or(0),
                end: whole(&p["to"]),
                pos: fixed(&p["pos"]).ok_or_else(|| bad("a pin has no place"))?,
                rot: fixed(&p["rot"]).unwrap_or([0.0, 0.0, 0.0, 1.0]),
                hold_angle: p["hold_angle"].as_bool().unwrap_or(true),
                ease: whole(&p["ease"]).unwrap_or(0),
            });
        }
        for h in v["holds"].as_array().into_iter().flatten() {
            clip.holds.push(Hold {
                prop: h["prop"].as_str().unwrap_or_default().into(),
                f: whole(&h["from"]).unwrap_or(0),
                bone: h["bone"].as_str().map(str::to_string),
                at: fixed(&h["at"]).unwrap_or_default(),
                turn: fixed(&h["turn"]).unwrap_or_default(),
            });
        }
        for p in v["pictures"].as_array().into_iter().flatten() {
            clip.pictures.push(Picture {
                f: whole(&p["frame"]).unwrap_or(0),
                file: p["file"].as_str().unwrap_or_default().into(),
                view: p["view"].as_f64().unwrap_or(0.0),
                points: p["points"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.as_array().into_iter().flatten().filter_map(Value::as_f64).collect())).collect::<BTreeMap<_, _>>(),
                fit: p["fit"].is_object().then(|| Fit { view: p["fit"]["view"].as_f64().unwrap_or(0.0), scale: p["fit"]["scale"].as_f64().unwrap_or(1.0), x: p["fit"]["x"].as_f64().unwrap_or(0.0), y: p["fit"]["y"].as_f64().unwrap_or(0.0) }),
            });
        }
        Ok(clip)
    }
}

impl Doc {
    pub fn clip(&self, name: &str) -> Option<usize> {
        self.clips.iter().position(|c| c.name == name)
    }

    /// A name no other clip has.
    pub fn free_name(&self, wanted: &str) -> String {
        let wanted = if wanted.trim().is_empty() { "Animation" } else { wanted.trim() };
        std::iter::once(wanted.to_string()).chain((2..).map(|n| format!("{wanted} {n}"))).find(|n| self.clip(n).is_none()).unwrap()
    }

    fn head(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("format".into(), json!("z3d-moves 1"));
        m.insert("model".into(), json!(self.model));
        m.insert("out".into(), json!(self.out));
        m.insert("limbs".into(), json!(self.limbs));
        m.insert("props".into(), self.props.iter().map(|p| json!({ "name": p.name, "bone": p.bone, "model": p.model, "at": numbers(&p.at), "turn": numbers(&p.turn), "size": number(p.size) })).collect());
        m
    }

    #[cfg(test)]
    pub fn json(&self) -> Value {
        let mut m = self.head();
        m.insert("clips".into(), self.clips.iter().map(Clip::json).collect());
        Value::Object(m)
    }

    /// The file's text: one track a line, so a change shows as a few lines in git.
    pub fn write(&self) -> String {
        let field = |k: &str, v: &Value| format!("{}: {v}", json!(k));
        let mut out = String::from("{\n");
        for (k, v) in self.head() {
            out += &format!("  {},\n", field(&k, &v));
        }
        out += "  \"clips\": [";
        for (n, c) in self.clips.iter().enumerate() {
            out += if n == 0 { "\n    {\n" } else { ",\n    {\n" };
            for (k, v) in c.head() {
                match &v {
                    Value::Array(list) => {
                        let lines: Vec<String> = list.iter().map(|v| format!("        {v}")).collect();
                        out += &format!("      {}: [\n{}\n      ],\n", json!(k), lines.join(",\n"));
                    }
                    _ => out += &format!("      {},\n", field(&k, &v)),
                }
            }
            let tracks: Vec<String> = c.tracks.iter().map(|(id, t)| format!("        {}", field(&id.to_string(), &t.iter().map(Clip::key_json).collect()))).collect();
            out += &if tracks.is_empty() { "      \"tracks\": {}\n    }".to_string() } else { format!("      \"tracks\": {{\n{}\n      }}\n    }}", tracks.join(",\n")) };
        }
        out += if self.clips.is_empty() { "]\n}\n" } else { "\n  ]\n}\n" };
        out
    }

    pub fn read(text: &str) -> Result<Doc, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("it isn't JSON: {e}"))?;
        match v["format"].as_str() {
            Some("z3d-moves 1") => {}
            Some(f) if f.starts_with("z3d-moves") => return Err(format!("it was made by a newer z3d ({f})")),
            _ => return Err("it isn't a z3d animation file".into()),
        }
        let mut doc = Doc {
            model: v["model"].as_str().ok_or("it doesn't say which model it's for")?.into(),
            out: v["out"].as_str().map(str::to_string),
            limbs: v["limbs"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(str::to_string)).collect(),
            ..Doc::default()
        };
        for p in v["props"].as_array().into_iter().flatten() {
            doc.props.push(Prop {
                name: p["name"].as_str().unwrap_or("Prop").into(),
                bone: p["bone"].as_str().unwrap_or_default().into(),
                model: p["model"].as_str().unwrap_or("sword").into(),
                at: fixed(&p["at"]).unwrap_or_default(),
                turn: fixed(&p["turn"]).unwrap_or_default(),
                size: p["size"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0),
            });
        }
        for c in v["clips"].as_array().into_iter().flatten() {
            let clip = Clip::read(c)?;
            if doc.clip(&clip.name).is_some() {
                return Err(format!("two clips are called \"{}\"", clip.name));
            }
            doc.clips.push(clip);
        }
        Ok(doc)
    }
}

// ---------- on disk ----------

/// A change to the model's skin weights, as the history keeps it.
pub struct Weights {
    /// The surface it was made on ([`super::skin::Skin::shape`]).
    pub shape: String,
    pub changes: Vec<Change>,
}

impl Weights {
    fn write(&self) -> Vec<u8> {
        let mut out = self.shape.as_bytes().to_vec();
        for c in &self.changes {
            out.extend(c.point.to_le_bytes());
            for h in [c.was, c.now] {
                out.extend(h.bones.iter().flat_map(|b| b.to_le_bytes()));
                out.extend(h.shares.iter().flat_map(|s| s.to_le_bytes()));
            }
        }
        out
    }

    fn read(bytes: &[u8]) -> Option<Weights> {
        let (shape, rest) = bytes.split_at_checked(16)?;
        let held = |b: &[u8]| Held { bones: std::array::from_fn(|k| u16::from_le_bytes([b[k * 2], b[k * 2 + 1]])), shares: std::array::from_fn(|k| f32::from_le_bytes(b[8 + k * 4..12 + k * 4].try_into().unwrap())) };
        let changes = rest.chunks_exact(52).map(|b| Change { point: u32::from_le_bytes(b[..4].try_into().unwrap()), was: held(&b[4..28]), now: held(&b[28..]) }).collect();
        Some(Weights { shape: std::str::from_utf8(shape).ok()?.into(), changes })
    }
}

fn pack(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(bytes).and_then(|()| z.finish()).map_err(|e| e.to_string())
}

pub const ENDING: &str = ".moves.json";

/// One change, as the history keeps it.
#[derive(Clone, Debug)]
pub struct Step {
    pub label: String,
    /// `agent` or `person`.
    pub who: String,
    pub time: u64,
    /// The clip and frame the change ended on.
    pub at: Option<(String, i32)>,
    file: String,
    /// The skin weights it changed in the model.
    weights: Option<String>,
}

/// An animation file with its undo history.
pub struct Store {
    pub name: String,
    pub path: PathBuf,
    history: PathBuf,
}

/// How many steps undo goes back.
const KEEP: usize = 100;

pub struct History {
    pub steps: Vec<Step>,
    /// The step the file is at.
    pub at: usize,
}

impl Store {
    pub fn new(project: &Path, name: &str) -> Store {
        Store { name: name.into(), path: project.join("animations").join(format!("{name}{ENDING}")), history: project.join(".z3d").join("animate").join(name) }
    }

    /// Holds the file for one change; let go when the value is dropped.
    pub fn lock(&self) -> Result<std::fs::File, String> {
        std::fs::create_dir_all(&self.history).map_err(|e| format!("can't make {}: {e}", self.history.display()))?;
        let path = self.history.join("lock");
        let file = std::fs::File::options().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("can't open {}: {e}", path.display()))?;
        file.lock().map_err(|e| format!("can't lock {}: {e}", path.display()))?;
        Ok(file)
    }

    pub fn text(&self) -> Result<String, String> {
        std::fs::read_to_string(&self.path).map_err(|e| format!("can't read {}: {e}", self.path.display()))
    }

    pub fn load(&self) -> Result<Doc, String> {
        Doc::read(&self.text()?).map_err(|e| format!("{}: {e}", self.path.display()))
    }

    pub fn history(&self) -> History {
        let v: Value = std::fs::read(self.history.join("steps.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let steps: Vec<Step> = v["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some(Step { label: s["label"].as_str()?.into(), who: s["who"].as_str()?.into(), time: s["time"].as_u64()?, at: s["clip"].as_str().map(|c| (c.to_string(), s["frame"].as_i64().unwrap_or(0) as i32)), file: s["file"].as_str()?.into(), weights: s["weights"].as_str().map(str::to_string) }))
            .collect();
        History { at: (v["at"].as_u64().unwrap_or(0) as usize).min(steps.len().saturating_sub(1)), steps }
    }

    fn write_history(&self, h: &History) -> Result<(), String> {
        let steps: Vec<Value> = h.steps.iter().map(|s| json!({ "label": s.label, "who": s.who, "time": s.time, "clip": s.at.as_ref().map(|a| &a.0), "frame": s.at.as_ref().map(|a| a.1), "file": s.file, "weights": s.weights })).collect();
        replace(&self.history.join("steps.json"), json!({ "at": h.at, "steps": steps }).to_string().as_bytes())
    }

    fn snapshot(&self, h: &mut History, text: &str, label: &str, who: &str, at: Option<(String, i32)>, weights: Option<&Weights>) -> Result<(), String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let taken: Vec<&str> = h.steps.iter().map(|s| s.file.as_str()).collect();
        let file = (now.as_millis()..).map(|n| format!("{n}.gz")).find(|f| !taken.contains(&f.as_str())).unwrap();
        replace(&self.history.join(&file), &pack(text.as_bytes())?)?;
        let weights = weights.filter(|w| !w.changes.is_empty()).map(|w| {
            let name = format!("{file}.weights");
            replace(&self.history.join(&name), &pack(&w.write())?).map(|()| name)
        });
        let gone: Vec<Step> = if h.steps.is_empty() { vec![] } else { h.steps.split_off(h.at + 1) };
        h.steps.push(Step { label: label.into(), who: who.into(), time: now.as_secs(), at, file, weights: weights.transpose()? });
        let old = h.steps.len().saturating_sub(KEEP);
        for s in gone.into_iter().chain(h.steps.drain(..old)) {
            for f in std::iter::once(s.file).chain(s.weights) {
                let _ = std::fs::remove_file(self.history.join(f));
            }
        }
        h.at = h.steps.len() - 1;
        Ok(())
    }

    fn stored(&self, s: &Step) -> Result<String, String> {
        String::from_utf8(self.unpack(&s.file)?).map_err(|e| e.to_string())
    }

    fn unpack(&self, file: &str) -> Result<Vec<u8>, String> {
        use std::io::Read;
        let file = std::fs::File::open(self.history.join(file)).map_err(|e| format!("that step is no longer there: {e}"))?;
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(file).read_to_end(&mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// Notes a file that was changed by something else (git, a text editor), so undo can return to it.
    fn catch_up(&self, h: &mut History) -> Result<(), String> {
        if let Ok(text) = self.text()
            && h.steps.get(h.at).is_none_or(|s| self.stored(s).ok().as_deref() != Some(&text))
        {
            let label = if h.steps.is_empty() { "Open" } else { "Changed outside" };
            self.snapshot(h, &text, label, "file", None, None)?;
        }
        Ok(())
    }

    /// What the person's window shows now, if one is open: written by the window.
    pub fn seen(&self) -> PathBuf {
        self.history.join("seen.json")
    }

    /// Where files dropped on the window are kept.
    pub fn dropped(&self) -> PathBuf {
        self.history.join("dropped")
    }

    /// Writes a change. The caller holds the lock, and has written the weights to the model.
    pub fn save(&self, doc: &Doc, label: &str, who: &str, at: Option<(String, i32)>, weights: Option<&Weights>) -> Result<(), String> {
        let mut h = self.history();
        self.catch_up(&mut h)?;
        let text = doc.write();
        if self.text().ok().as_deref() == Some(&text) && weights.is_none_or(|w| w.changes.is_empty()) {
            return Ok(());
        }
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder).map_err(|e| format!("can't make {}: {e}", folder.display()))?;
        }
        self.snapshot(&mut h, &text, label, who, at, weights)?;
        replace(&self.path, text.as_bytes())?;
        self.write_history(&h)
    }

    /// The changes to the model's weights that going `steps` back (or forward) makes, in order.
    pub fn weights_between(&self, steps: i32) -> Result<Vec<Weights>, String> {
        let h = self.history();
        let to = (h.at as i32 - steps).clamp(0, h.steps.len().max(1) as i32 - 1) as usize;
        let mut out = Vec::new();
        for s in h.steps.iter().take(to.max(h.at) + 1).skip(to.min(h.at) + 1) {
            if let Some(f) = &s.weights {
                out.push(Weights::read(&self.unpack(f)?).ok_or("that step's weights don't read")?);
            }
        }
        if steps > 0 {
            out.reverse();
            out.iter_mut().flat_map(|w| &mut w.changes).for_each(|c| std::mem::swap(&mut c.was, &mut c.now));
        }
        Ok(out)
    }

    /// Goes `steps` back (or forward when negative). Says what was undone or redone.
    pub fn undo(&self, steps: i32) -> Result<Vec<String>, String> {
        let mut h = self.history();
        self.catch_up(&mut h)?;
        let to = (h.at as i32 - steps).clamp(0, h.steps.len() as i32 - 1) as usize;
        if to == h.at {
            return Err(if steps > 0 { "there's nothing to undo" } else { "there's nothing to redo" }.into());
        }
        let text = self.stored(&h.steps[to])?;
        replace(&self.path, text.as_bytes())?;
        let mut done: Vec<String> = h.steps[to.min(h.at) + 1..=to.max(h.at)].iter().map(|s| s.label.clone()).collect();
        if steps > 0 {
            done.reverse();
        }
        h.at = to;
        self.write_history(&h)?;
        Ok(done)
    }
}

/// Writes a file whole: whoever reads it sees the old one or the new one, never half.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| format!("can't make {}: {e}", folder.display()))?;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let part = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
    std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, path)).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("can't write {}: {e}", path.display())
    })
}
