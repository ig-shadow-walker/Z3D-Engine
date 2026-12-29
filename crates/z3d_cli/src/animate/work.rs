//! An animation file opened with its model: what the commands, the checks, the pictures and the
//! editor window all work on.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use glam::DVec3;
use serde_json::{Map, Value, json};

use super::clip::{Channel, Clip};
use super::doc::{self, Doc, Prop, Store, Weights};
use super::judge::Check;
use super::moves;
use super::names::plain;
use super::pose::Pose;
use super::props::{self, SWORD, Thing};
use super::rig::{Limb, Rig, slot_name};
use super::scene::Scene;
use super::skin::Skin;

pub struct Work {
    pub project: PathBuf,
    pub doc: Doc,
    pub scene: Scene,
    pub rig: Rig,
    /// The rig's hands and feet, and the file's own limbs.
    pub limbs: Vec<Limb>,
    /// The props' models, by the prop's name.
    pub things: BTreeMap<String, Thing>,
    /// The character's skin, once something asked for it ([`Work::skin`]).
    pub skin: Option<Skin>,
    /// The last check of the weights, and what it was made of.
    pub judged: Option<(String, Check)>,
    /// The troubles a batch of operations names.
    pub asked: Check,
    /// The model's file as it was read.
    stamp: Stamp,
}

/// When a file was written and how long it is.
pub type Stamp = Option<(std::time::SystemTime, u64)>;

pub fn stamp(path: &Path) -> Stamp {
    std::fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())))
}

/// A path in the game, from the game's folder. Refuses one outside it.
pub fn in_project(project: &Path, path: &Path) -> Result<String, String> {
    let full = std::fs::canonicalize(path).map_err(|e| format!("can't find {}: {e}", path.display()))?;
    let home = std::fs::canonicalize(project).map_err(|e| format!("can't find {}: {e}", project.display()))?;
    full.strip_prefix(&home)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .map_err(|_| format!("{} is outside the game: put it in the game first (`z3d zetta import` does, and turns FBX into GLB)", path.display()))
}

/// Finds a file someone names: from the current folder, the game's folder, or its assets.
pub fn find_file(project: &Path, name: &str) -> Result<PathBuf, String> {
    // Inside a list of operations no shell has put the home folder in place of the ~.
    let home = name.strip_prefix("~/").and_then(|rest| Some(PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?).join(rest)));
    let assets = project.join(if crate::threejs::is_game(project) { "public" } else { "assets" });
    home.into_iter().chain([PathBuf::from(name), project.join(name), assets.join(name)]).find(|p| p.is_file()).ok_or_else(|| format!("there's no file {name}, here, in the game or in its assets"))
}

impl Work {
    pub fn open(project: &Path, store: &Store) -> Result<Work, String> {
        Work::with(project, store.load()?)
    }

    pub fn with(project: &Path, doc: Doc) -> Result<Work, String> {
        let stamp = stamp(&project.join(&doc.model));
        let scene = Scene::open(&project.join(&doc.model)).map_err(|e| format!("the character doesn't open: {e}"))?;
        let rig = Rig::build(&scene)?;
        let mut work = Work { project: project.to_path_buf(), doc, scene, rig, limbs: vec![], things: BTreeMap::new(), skin: None, judged: None, asked: Check::default(), stamp };
        work.refresh()?;
        Ok(work)
    }

    /// The same model with another state of the file.
    pub fn set_doc(&mut self, doc: Doc) -> Result<(), String> {
        if doc.model != self.doc.model {
            *self = Work::with(&self.project.clone(), doc)?;
            return Ok(());
        }
        // A prop of the same name may have become another model.
        for p in &self.doc.props {
            if doc.props.iter().find(|q| q.name == p.name).is_none_or(|q| (&q.model, &q.bone) != (&p.model, &p.bone)) {
                self.things.remove(&p.name);
            }
        }
        self.doc = doc;
        self.refresh()
    }

    /// Whether the model's file changed since it was read.
    pub fn stale(&self) -> bool {
        self.stamp != stamp(&self.project.join(&self.doc.model))
    }

    /// Says one state of the model's file from another.
    pub fn stamped(&self) -> String {
        self.stamp.map(|(t, l)| format!("{}-{l}", t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()))).unwrap_or_default()
    }

    /// Reads the model again when it changed: another animation file, or another program, wrote it.
    pub fn catch_up(&mut self) -> Result<(), String> {
        if self.stale() {
            *self = Work::with(&self.project.clone(), self.doc.clone())?;
        }
        Ok(())
    }

    pub fn skin(&mut self) -> Result<&mut Skin, String> {
        if self.skin.is_none() {
            self.skin = Some(Skin::read(&self.scene, &self.rig)?);
        }
        Ok(self.skin.as_mut().unwrap())
    }

    /// Back to the weights the model's file has.
    pub fn forget_weights(&mut self) {
        if let Some(s) = &mut self.skin {
            s.held.clone_from(&s.saved);
        }
    }

    /// Writes changed weights into the model's file. None when there are none.
    pub fn save_weights(&mut self) -> Result<Option<Weights>, String> {
        let Some(skin) = &mut self.skin else { return Ok(None) };
        let changes = skin.changes();
        if changes.is_empty() {
            return Ok(None);
        }
        skin.write(&mut self.scene, &changes)?;
        let path = self.project.join(&self.doc.model);
        doc::replace(&path, &self.scene.to_glb())?;
        skin.saved.clone_from(&skin.held);
        self.stamp = stamp(&path);
        Ok(Some(Weights { shape: skin.shape(), changes }))
    }

    /// Puts back what a step of the history changed. False when the model is no longer the one it was for.
    pub fn weights_back(&mut self, steps: &[Weights]) -> Result<bool, String> {
        if steps.is_empty() {
            return Ok(true);
        }
        let skin = self.skin()?;
        let shape = skin.shape();
        for w in steps {
            if w.shape != shape || w.changes.iter().any(|c| skin.held.get(c.point as usize).is_none_or(|h| !h.like(c.was))) {
                self.forget_weights();
                return Ok(false);
            }
            w.changes.iter().for_each(|c| skin.held[c.point as usize] = c.now);
        }
        self.save_weights()?;
        Ok(true)
    }

    /// Brings the limbs and the props' models in line with the file.
    pub fn refresh(&mut self) -> Result<(), String> {
        self.limbs = self.rig.limbs.clone();
        self.limbs.extend(self.doc.limbs.iter().filter_map(|k| self.rig.custom_limb(*self.rig.by_key.get(k)?)));
        self.things.retain(|k, _| self.doc.props.iter().any(|p| p.name == *k));
        for p in &self.doc.props {
            if !self.things.contains_key(&p.name) {
                self.things.insert(p.name.clone(), Thing::new(self.prop_scene(p)?, self.stands(p)));
            }
        }
        Ok(())
    }

    pub fn prop_scene(&self, p: &Prop) -> Result<Scene, String> {
        if p.model == SWORD { Scene::from_glb(&props::sword()) } else { Scene::open(&self.project.join(&p.model)) }.map_err(|e| format!("the prop {} doesn't open: {e}", p.name))
    }

    /// Whether a prop's model is stood up to fit in a hand. The built-in sword is made that way.
    pub fn stands(&self, p: &Prop) -> bool {
        p.model != SWORD && self.rig.by_key.get(&p.bone).is_some_and(|i| props::hand_side(&self.rig, *i).is_some())
    }

    pub fn pose(&self, clip: &Clip, frame: f64) -> Pose {
        Pose::of(&self.rig, clip, frame, &self.limbs).0
    }

    // ---------- finding things ----------

    pub fn bone(&self, name: &str) -> Result<usize, String> {
        let rig = &self.rig;
        if let Some(i) = rig.by_key.get(name).copied().filter(|i| rig.nodes[*i].bone).or_else(|| rig.bones().find(|i| rig.nodes[*i].label == name)) {
            return Ok(i);
        }
        let want = plain(name);
        if let Some((_, i)) = rig.human.iter().find(|(slot, _)| plain(&slot_name(**slot)) == want) {
            return Ok(*i);
        }
        // `chest` is the top of the spine on every rig, whatever its bones are called.
        if want == "chest"
            && let Some(i) = rig.spine().last()
        {
            return Ok(*i);
        }
        let same: Vec<usize> = rig.bones().filter(|i| plain(&rig.nodes[*i].label) == want).collect();
        if let [i] = same[..] {
            return Ok(i);
        }
        let near: Vec<&str> = rig.bones().filter(|i| !want.is_empty() && plain(&rig.nodes[*i].label).contains(&want)).take(8).map(|i| rig.nodes[i].key.as_str()).collect();
        Err(format!("no bone is called \"{name}\"{}", if near.is_empty() { ": `z3d animate bones` lists them".into() } else { format!(": did you mean {}?", near.join(", ")) }))
    }

    pub fn limb(&self, name: &str) -> Result<Limb, String> {
        let want = plain(name);
        self.limbs.iter().find(|l| l.id == name || plain(&l.id) == want).cloned().ok_or_else(|| {
            let all: Vec<&str> = self.limbs.iter().map(|l| l.id.as_str()).collect();
            format!("no limb is called \"{name}\": this character has {}", if all.is_empty() { "none (the `limb` op makes one)".into() } else { all.join(", ") })
        })
    }

    pub fn clip(&self, name: &str) -> Result<usize, String> {
        self.doc.clip(name).ok_or_else(|| format!("no clip is called \"{name}\": there is {}", self.clip_names()))
    }

    pub fn clip_names(&self) -> String {
        if self.doc.clips.is_empty() { "none yet".into() } else { self.doc.clips.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ") }
    }

    /// The clip someone means: by name, or the only one.
    pub fn pick(&self, name: Option<&str>) -> Result<usize, String> {
        match (name, self.doc.clips.len()) {
            (Some(n), _) => self.clip(n),
            (None, 1) => Ok(0),
            _ => Err(format!("say which clip: there is {}", self.clip_names())),
        }
    }

    pub fn shape(&self, name: &str) -> Result<usize, String> {
        self.rig.shapes.iter().position(|s| s.name == name).ok_or_else(|| {
            let some: Vec<&str> = self.rig.shapes.iter().take(30).map(|s| s.name.as_str()).collect();
            format!("no face shape is called \"{name}\": {}", if some.is_empty() { "this model has none".into() } else { format!("there is {}", some.join(", ")) })
        })
    }

    // ---------- telling about it ----------

    pub fn clip_info(&self, c: &Clip) -> Value {
        let frames = c.key_frames();
        let mut v = json!({
            "name": c.name, "fps": c.fps, "length": c.length, "seconds": (c.length as f64 / c.fps as f64 * 1000.0).round() / 1000.0, "loop": c.looping, "keys": c.key_count(),
            "key_frames": if frames.len() > 40 { json!(format!("{} of {} frames", frames.len(), c.length + 1)) } else { json!(frames) },
        });
        if !c.pins.is_empty() {
            v["pins"] = c.pins.iter().map(|p| json!({ "limb": p.limb, "from": p.start, "to": p.end, "ease": p.ease, "hold_angle": p.hold_angle, "at": self.rig.from_scene(DVec3::from_array(p.pos)) })).collect();
        }
        if !c.holds.is_empty() {
            v["props_move"] = c.holds.iter().map(|h| json!({ "prop": h.prop, "from": h.f, "bone": h.bone })).collect();
        }
        if !c.pictures.is_empty() {
            v["pictures"] = c.pictures.iter().map(|p| json!({ "frame": p.f, "file": p.file, "posed": p.fit.is_some() })).collect();
        }
        v
    }

    pub fn info(&self) -> Value {
        let rest = Pose::rest(&self.rig);
        let mut v = json!({
            "model": self.doc.model,
            "out": self.doc.out,
            "height": (self.rig.height / self.rig.metre * 1000.0).round() / 1000.0,
            "faces": self.rig.faces(),
            "bones": self.rig.bones().count(),
            "face_shapes": self.rig.shapes.len(),
            "limbs": self.limbs.iter().map(|l| json!({ "id": l.id, "rests_at": self.rig.from_scene(rest.at(l.end)) })).collect::<Vec<_>>(),
            "fingers": self.rig.human.keys().any(|(_, p)| matches!(p, super::names::Part::Finger(..))),
            "clips": self.doc.clips.iter().map(|c| self.clip_info(c)).collect::<Vec<_>>(),
        });
        if let Some(h) = self.rig.hips() {
            v["hips_rest_at"] = json!(self.rig.from_scene(rest.at(h)));
        }
        let takes: Vec<&str> = self.scene.json["animations"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
        if !takes.is_empty() {
            v["model_has"] = json!(takes);
        }
        if !self.doc.props.is_empty() {
            v["props"] = self.doc.props.iter().map(|p| self.prop_info(p, &rest)).collect();
        }
        v
    }

    pub fn prop_info(&self, p: &Prop, rest: &Pose) -> Value {
        let mut v = json!({ "name": p.name, "model": p.model, "bone": p.bone, "at": p.at, "turn": { "pitch": p.turn[0], "yaw": p.turn[1], "roll": -p.turn[2] + 0.0 }, "size": p.size });
        if let (Some(t), Some(thing)) = (props::as_child(&self.rig, rest, p), self.things.get(&p.name)) {
            let stand = super::scene::Trs::from_matrix(thing.stand);
            let r = |list: &[f64]| list.iter().map(|x| (x * 1e5).round() / 1e5 + 0.0).collect::<Vec<_>>();
            v["as_child_of_bone"] = json!({ "position": r(&t.p.to_array()), "rotation": r(&(t.q * stand.q).to_array()), "scale": r(&t.s.to_array()) });
        }
        v
    }

    /// The bones, with what they are in a body and where they rest.
    pub fn bone_list(&self, find: Option<&str>, all: bool) -> Vec<Value> {
        let rest = Pose::rest(&self.rig);
        let slots: BTreeMap<usize, String> = self.rig.human.iter().map(|(s, i)| (*i, slot_name(*s))).collect();
        let every = all || find.is_some() || slots.len() < 10;
        let hit = |s: &str| find.is_none_or(|f| s.to_lowercase().contains(&f.to_lowercase()));
        self.rig
            .bones()
            .filter(|i| (every || slots.contains_key(i)) && (hit(&self.rig.nodes[*i].label) || slots.get(i).is_some_and(|s| hit(s))))
            .map(|i| {
                let n = &self.rig.nodes[i];
                let mut m = Map::new();
                m.insert("bone".into(), json!(n.key));
                if let Some(s) = slots.get(&i) {
                    m.insert("body".into(), json!(s));
                }
                m.insert("under".into(), json!(n.up.map(|u| &self.rig.nodes[u].key)));
                m.insert("rests_at".into(), json!(self.rig.from_scene(rest.at(i))));
                Value::Object(m)
            })
            .collect()
    }

    /// Where everything is on a frame: what an agent needs before it moves something.
    pub fn pose_info(&self, clip: &Clip, frame: i32) -> Value {
        let (pose, missed) = Pose::of(&self.rig, clip, frame as f64, &self.limbs);
        let at = |i: usize| json!(self.rig.from_scene(pose.at(i)));
        let mut m = Map::new();
        for (slot, i) in self.rig.human.iter().filter(|((_, p), _)| !matches!(p, super::names::Part::Finger(..))) {
            m.insert(slot_name(*slot), at(*i));
        }
        for l in self.limbs.iter().filter(|l| l.kind == super::rig::LimbKind::Custom) {
            m.insert(l.id.clone(), at(l.end));
        }
        let turns: Map<String, Value> = self.rig.human.iter().filter(|((side, _), _)| *side == super::names::Side::Center).map(|(s, i)| (slot_name(*s), self.turn(&pose, *i))).collect();
        let pinned: Vec<&str> = self.limbs.iter().filter(|l| clip.pin_at(&l.id, frame).is_some()).map(|l| l.id.as_str()).collect();
        json!({ "clip": clip.name, "frame": frame, "places": m, "turns": turns, "pinned": pinned, "out_of_reach": missed, "keyed": clip.key_frames().contains(&frame) })
    }

    /// How a bone is turned from rest, as the turn operation takes it.
    pub fn turn(&self, pose: &Pose, i: usize) -> Value {
        let n = &self.rig.nodes[i];
        let above = n.rest_q * n.rest.q.inverse();
        let q = above * pose.local[i].q * n.rest.q.inverse() * above.inverse();
        // The same three axes as if they were x, y and z: left, up and forward.
        let axes = glam::DMat3::from_cols(self.rig.left, DVec3::Y, self.rig.forward);
        let own = axes.transpose() * glam::DMat3::from_quat(q) * axes;
        let (yaw, pitch, roll) = glam::DQuat::from_mat3(&own).to_euler(glam::EulerRot::YXZ);
        let tidy = |r: f64| (r.to_degrees() * 10.0).round() / 10.0 + 0.0;
        json!({ "pitch": tidy(pitch), "yaw": tidy(yaw), "roll": tidy(-roll) })
    }

    /// Where a bone, or the far end of a prop, is on every frame.
    pub fn path(&self, clip: &Clip, what: &str) -> Result<Vec<DVec3>, String> {
        let prop = self.doc.props.iter().find(|p| p.name == what);
        let bone = if prop.is_none() { self.bone(what)? } else { 0 };
        let mut last = DVec3::ZERO;
        Ok((0..=clip.length)
            .map(|f| {
                let pose = self.pose(clip, f as f64);
                last = match prop {
                    Some(p) => props::place(&self.rig, &pose, p, clip, f as f64).map_or(last, |m| m.transform_point3(self.things[&p.name].tip)),
                    None => pose.at(bone),
                };
                last
            })
            .collect())
    }

    /// How fast it moves: where a hit, a throw or a pause belongs.
    pub fn measure(&self, clip: &Clip, what: &str) -> Result<Value, String> {
        let path = self.path(clip, what)?;
        let s = moves::speeds(&path, clip.fps);
        Ok(json!({
            "clip": clip.name, "of": what, "fastest_frame": s.fastest, "metres_per_second": (s.peak / self.rig.metre * 100.0).round() / 100.0, "fast_frames": s.fast,
            "highest_frame": s.highest, "highest": self.rig.from_scene(path[s.highest as usize]), "lowest_frame": s.lowest, "lowest": self.rig.from_scene(path[s.lowest as usize]),
        }))
    }

    /// Bones whose place is part of a pose, not only their turn.
    pub fn with_moves(&self, clip: &Clip, bones: &[usize]) -> Vec<(usize, Channel)> {
        let rig = &self.rig;
        bones
            .iter()
            .flat_map(|&i| {
                let moves = rig.hips() == Some(i) || rig.nodes[i].up.is_none() || clip.tracks.contains_key(&rig.id(i, Channel::P));
                [Some((i, Channel::Q)), moves.then_some((i, Channel::P))]
            })
            .flatten()
            .collect()
    }
}
