//! `z3d animate`: making animations for any character, by agents (commands) and by people (a
//! window in the browser, `z3d animate open`), both on the same file.
//!
//! The file is `animations/<name>.moves.json` in the game's folder ([`doc`]); every change to it is
//! an operation ([`ops`]) and can be undone. What the game plays is the GLB written from it after
//! every change ([`write`]), usually `assets/animations/<name>.glb` (`public/` in a three.js game).
//! Everything runs here in the CLI: no running game, no window and no graphics card needed.
//!
//! The skin's weights belong to it too: [`skin`] reads them from the character's model and writes them
//! back, [`stances`] and [`judge`] find what's wrong as it moves, [`mend`] and [`refine`] change them,
//! [`limbs`] reads off the body's shape which limb each point is part of, and [`weigh`] has the operations. They are the one thing in the model that changes.
//!
//! Its maths come from Neko Animator (MIT: see NOTICE.md).

pub mod check;
pub mod clip;
pub mod curve;
pub mod doc;
pub mod hands;
pub mod joints;
pub mod judge;
pub mod limbs;
pub mod look;
pub mod mend;
pub mod moves;
pub mod names;
pub mod ops;
pub mod points;
pub mod pose;
pub mod props;
pub mod refine;
pub mod retarget;
pub mod rig;
pub mod scene;
pub mod skin;
pub mod stances;
#[cfg(test)]
mod tests;
mod window;
pub mod weigh;
pub mod work;
mod wraps;
pub mod write;

use std::io::Read;
use std::path::{Path, PathBuf};

use clap::Subcommand;
use serde_json::{Value, json};

use crate::engine::Result;
use crate::run::emit;
use doc::{Doc, ENDING, Store};
use look::{Look, View};
use work::{Work, find_file, in_project};

#[derive(Subcommand)]
pub enum AnimateCommand {
    /// Start an animation file for a character: `z3d animate new hero --model models/hero.glb`.
    New {
        /// Its name: the file is animations/<name>.moves.json.
        name: String,
        /// The character: a GLB, glTF or FBX in the game.
        #[arg(long)]
        model: String,
        /// Bring the animations the model already has in as clips, to edit them.
        #[arg(long)]
        takes: bool,
        /// Where the game's GLB is written after every change (animations/<name>.glb in assets/ or public/), or `none`.
        #[arg(long)]
        out: Option<String>,
    },
    /// What's in an animation file; with --frame, where every part of the body is on that frame.
    /// With no name, the game's animation files.
    Info {
        name: Option<String>,
        #[arg(long)]
        clip: Option<String>,
        #[arg(long)]
        frame: Option<i32>,
    },
    /// The character's bones: their names, what they are in a body and where they rest.
    Bones {
        name: Option<String>,
        /// Only those with this in their name (all bones, not only the body's).
        #[arg(long)]
        find: Option<String>,
        /// Every bone.
        #[arg(long)]
        all: bool,
        /// The face shapes instead.
        #[arg(long)]
        face: bool,
    },
    /// Change an animation: one operation or a list of them, done in order, all or nothing, and
    /// undone as one. `z3d animate do hero '[{"op":"new-clip","name":"Wave"}, ...]'`.
    Do {
        name: String,
        /// The operations as JSON, @file, or - to read them from stdin.
        ops: String,
        /// Also draw the clip that was worked on (as `look` does) into this picture.
        #[arg(long, value_name = "PNG")]
        look: Option<PathBuf>,
    },
    /// The operations `do` takes, with every field and an example. Name one to see only that.
    Ops { op: Option<String> },
    /// Draw the character on some frames, from some sides, on one picture with a grid of half a
    /// metre. Look at it after every change.
    Look {
        name: Option<String>,
        #[arg(long)]
        clip: Option<String>,
        /// Frames, like 0,8,16 (spread over the clip when left out).
        #[arg(long, value_delimiter = ',')]
        frames: Vec<i32>,
        /// How many frames to spread over the clip.
        #[arg(long, default_value_t = 8, conflicts_with = "frames")]
        count: i32,
        /// Sides: front, left, right, back, corner, top, or degrees round to the character's left.
        #[arg(long, value_delimiter = ',', default_value = "front,left", allow_hyphen_values = true)]
        sides: Vec<String>,
        /// Draw the bones too: the character's left is blue, its right red.
        #[arg(long)]
        bones: bool,
        /// Draw the way of a bone or prop through the whole clip.
        #[arg(long)]
        trail: Option<String>,
        /// Look closely at one bone, like "left hand".
        #[arg(long)]
        near: Option<String>,
        /// With --near, or a trouble of the weights: metres shown round it.
        #[arg(long)]
        round: Option<f64>,
        /// Show the skin's weights: `all` (a colour for every bone), a bone (blue a little, green half,
        /// red all, grey not at all), or a trouble like w1 (its bone, close up, in the pose it's worst in).
        #[arg(long, value_name = "WHAT")]
        weights: Option<String>,
        /// The test poses instead of a clip: `all`, or some, like "arms up,squat".
        #[arg(long, value_delimiter = ',', conflicts_with_all = ["clip", "frames", "count"])]
        poses: Vec<String>,
        /// Keep the character in the middle (true) or show it travel (false). Left out: true when it goes far.
        #[arg(long)]
        follow: Option<bool>,
        /// Pixels of one picture on the sheet.
        #[arg(long, default_value = "240x300")]
        size: String,
        /// The picture on this frame with pixel numbers over it, to read off where its joints are
        /// (`pose-from`); once posed, the character's own points beside it.
        #[arg(long, value_name = "FRAME")]
        reference: Option<i32>,
        /// Where the PNG goes (.z3d/animate/<name>/look.png).
        #[arg(long)]
        to: Option<PathBuf>,
    },
    /// Find what's wrong with a clip: feet that slide or go through the floor, jumps, loops that
    /// don't close, places out of reach.
    Check {
        name: Option<String>,
        /// Only this clip (all).
        #[arg(long)]
        clip: Option<String>,
    },
    /// Find what's wrong with the skin's weights: the character is put through test poses and all its
    /// animations, and it says where the surface is pulled apart, what comes away, and which bone holds
    /// something it shouldn't. `do` mends them (weights-fix, and the operations beside it).
    Weights {
        name: Option<String>,
        /// Also the model's parts, with the bones that carry each.
        #[arg(long)]
        parts: bool,
        /// How many troubles to tell.
        #[arg(long, default_value_t = 12)]
        most: usize,
    },
    /// How fast a hand, foot, bone or prop moves: where a hit or a throw belongs.
    Measure {
        name: String,
        /// A bone, or a prop (its far end, like the point of a sword).
        of: String,
        #[arg(long)]
        clip: Option<String>,
    },
    /// Bring in animations from GLB, glTF or FBX files, also ones made for another skeleton.
    Import {
        name: String,
        #[arg(required = true)]
        files: Vec<String>,
        /// Take out the travel along the floor.
        #[arg(long)]
        in_place: bool,
        /// Keep only the keys the motion needs, so it can be edited by hand.
        #[arg(long)]
        simplify: bool,
    },
    /// Write a GLB now: the animations alone, or a copy of the whole model with them inside.
    Export {
        name: Option<String>,
        /// Where (its usual place when left out).
        #[arg(long)]
        to: Option<PathBuf>,
        /// The whole model with the animations and the props in its hands, in one file.
        #[arg(long, requires = "to")]
        with_model: bool,
        /// Only these clips.
        #[arg(long, value_delimiter = ',')]
        clips: Vec<String>,
    },
    /// Take back the last change, or several.
    Undo {
        name: String,
        #[arg(default_value_t = 1)]
        steps: i32,
    },
    /// Do again what was undone.
    Redo {
        name: String,
        #[arg(default_value_t = 1)]
        steps: i32,
    },
    /// Open the editor window in the browser, for a person: watch what agents do as they do it,
    /// and pose, time and change everything by hand. It closes by itself a while after its page is.
    Open {
        name: Option<String>,
        /// Don't open a browser, only say the address.
        #[arg(long)]
        no_browser: bool,
    },
    /// Close the editor window's server now.
    Close,
    /// The window's server itself (`open` starts it).
    #[command(hide = true)]
    Serve,
    /// The changes made so far, by agents and by people.
    History { name: String },
}

/// Where a game's files are.
fn assets(project: &Path) -> &'static str {
    if crate::threejs::is_game(project) { "public" } else { "assets" }
}

/// The game's animation files, by name.
pub fn files(project: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(project.join("animations"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(ENDING).map(str::to_string))
        .collect();
    out.sort();
    out
}

/// The animation file someone means: by name, or the only one.
pub fn store(project: &Path, name: Option<&str>) -> Result<Store> {
    let all = files(project);
    let list = || if all.is_empty() { "there are none yet (`z3d animate new <name> --model <file>` starts one)".to_string() } else { format!("there is {}", all.join(", ")) };
    match name {
        Some(n) => {
            let n = n.strip_prefix("animations/").unwrap_or(n);
            let n = n.strip_suffix(ENDING).unwrap_or(n);
            if all.iter().any(|a| a == n) { Ok(Store::new(project, n)) } else { Err(format!("no animation file is called \"{n}\": {}", list())) }
        }
        None if all.len() == 1 => Ok(Store::new(project, &all[0])),
        None => Err(format!("say which animation file: {}", list())),
    }
}

/// Writes the GLB the game plays, when the file says where.
pub fn publish(work: &Work) -> Result<Option<String>> {
    let Some(out) = &work.doc.out else { return Ok(None) };
    doc::replace(&work.project.join(out), &write::motion_glb(&work.rig, &work.scene, &work.doc.clips, &work.limbs))?;
    Ok(Some(out.clone()))
}

/// One change to a file, start to finish: what `do` and the editor window both call. The caller's
/// `work` may be older than the file; it's brought up to date first.
pub fn change(store: &Store, work: &mut Work, cursor: &mut ops::Cursor, list: &[Value], who: &str) -> Result<Vec<Value>> {
    let _lock = store.lock()?;
    let _model = lock_model(&work.project, list)?;
    let now = store.load()?;
    if now != work.doc {
        work.set_doc(now)?;
    }
    work.catch_up()?;
    let before = work.doc.clone();
    let out = ops::run(work, cursor, list)?;
    let weights = work.save_weights()?;
    if work.doc != before || weights.is_some() {
        store.save(&work.doc, &ops::label(list), who, cursor.clip.clone().map(|c| (c, cursor.frame)), weights.as_ref())?;
    }
    if work.doc != before {
        publish(work)?;
    }
    Ok(out)
}

/// Two animation files can be of one character: only one at a time changes its weights.
fn lock_model(project: &Path, list: &[Value]) -> Result<Option<std::fs::File>> {
    if !list.iter().any(|o| o["op"].as_str().is_some_and(|n| n.starts_with("weights-"))) {
        return Ok(None);
    }
    let path = project.join(".z3d/animate/models.lock");
    let file = std::fs::File::options().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("can't open {}: {e}", path.display()))?;
    file.lock().map_err(|e| format!("can't lock {}: {e}", path.display()))?;
    Ok(Some(file))
}

/// Goes back in the history (or forward when negative), the model's weights with it. Says what was
/// undone, and a note when the weights couldn't be.
pub fn step_back(store: &Store, work: &mut Work, steps: i32) -> Result<(Vec<String>, Option<&'static str>)> {
    let _lock = store.lock()?;
    let weights = store.weights_between(steps)?;
    work.catch_up()?;
    let back = work.weights_back(&weights)?;
    let done = store.undo(steps)?;
    work.set_doc(store.load()?)?;
    publish(work)?;
    Ok((done, (!back).then_some("The model's file was changed by something else since, so its skin weights were left as they are.")))
}

/// Starts an animation file for a model.
pub fn create(project: &Path, name: &str, model: &str, takes: bool, out: Option<String>, who: &str) -> Result<Work> {
    good_name(name)?;
    let store = Store::new(project, name);
    let _lock = store.lock()?;
    if store.path.exists() {
        return Err(format!("animations/{name}{ENDING} exists already: change it with `z3d animate do {name}`, or pick another name"));
    }
    let doc = Doc { model: in_project(project, &find_file(project, model)?)?, out: None, ..Doc::default() };
    let mut work = Work::with(project, doc)?;
    let out = out.unwrap_or_else(|| format!("{}/animations/{name}.glb", assets(project)));
    ops::run(&mut work, &mut ops::Cursor::default(), &[json!({ "op": "file", "out": out })])?;
    if takes {
        for take in work.scene.takes().iter().filter(|t| t.seconds() > 0.0) {
            let mut clip = retarget::import_take(&work.rig, take);
            clip.name = work.doc.free_name(&take.name);
            work.doc.clips.push(clip);
        }
    }
    if let Some(o) = &work.doc.out
        && project.join(o).exists()
    {
        return Err(format!("{o} is there already and would be written over: give another place with --out"));
    }
    store.save(&work.doc, "New", who, None, None)?;
    publish(&work)?;
    Ok(work)
}

fn good_name(name: &str) -> Result<()> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("`{name}` isn't a good name for the file: use letters, digits, - and _."));
    }
    Ok(())
}

/// Prints an answer: one JSON object, or lines a person can read.
fn tell(event: &str, mut v: Value, as_json: bool) {
    if as_json {
        v["event"] = json!(event);
        emit(v);
        return;
    }
    fn plain(v: &Value) -> Option<String> {
        match v {
            Value::String(s) => Some(s.clone()),
            Value::Null => Some("-".into()),
            Value::Array(l) if l.iter().all(|x| !x.is_object() && !x.is_array()) => Some(l.iter().filter_map(plain).collect::<Vec<_>>().join(", ")),
            Value::Array(_) => None,
            Value::Object(m) if m.is_empty() => Some("-".into()),
            Value::Object(_) => None,
            v => Some(v.to_string()),
        }
    }
    fn lines(v: &Value, deep: usize) {
        let pad = "  ".repeat(deep);
        match v {
            Value::Object(m) => {
                for (k, v) in m {
                    let k = k.replace('_', " ");
                    match plain(v) {
                        Some(s) => println!("{pad}{k}: {s}"),
                        None => {
                            println!("{pad}{k}:");
                            lines(v, deep + 1);
                        }
                    }
                }
            }
            Value::Array(l) => {
                for v in l {
                    match (plain(v), v) {
                        (Some(s), _) => println!("{pad}- {s}"),
                        (None, Value::Object(m)) if m.values().all(|v| plain(v).is_some()) => {
                            println!("{pad}- {}", m.iter().map(|(k, v)| format!("{}: {}", k.replace('_', " "), plain(v).unwrap())).collect::<Vec<_>>().join("; "));
                        }
                        _ => {
                            println!("{pad}-");
                            lines(v, deep + 1);
                        }
                    }
                }
            }
            v => println!("{pad}{}", plain(v).unwrap_or_default()),
        }
    }
    lines(&v, 0);
}

/// The operations, as `z3d animate ops` tells them.
pub fn describe(one: Option<&str>) -> Result<Value> {
    if let Some(n) = one
        && !ops::OPS.iter().any(|o| o.name == n)
    {
        return Err(format!("there's no operation called {n}: `z3d animate ops` lists them"));
    }
    let field = |f: &ops::Field| json!({ "name": f.name, "is": f.kind.says(), "needed": f.needed, "about": f.about });
    let list: Vec<Value> = ops::OPS
        .iter()
        .filter(|o| one.is_none_or(|n| n == o.name))
        .map(|o| {
            let mut fields: Vec<Value> = o.fields.iter().map(field).collect();
            if o.frame {
                fields.push(field(&ops::FRAME));
            }
            if o.over {
                fields.extend(ops::OVER.iter().map(field));
            }
            json!({ "op": o.name, "group": o.group, "about": o.about, "fields": fields, "example": serde_json::from_str::<Value>(o.example).unwrap() })
        })
        .collect();
    Ok(json!({ "ops": list, "every_op_takes": field(&ops::CLIP) }))
}

fn print_ops(v: &Value) {
    let mut group = "";
    println!("Places are [left, up, forward] in metres: to the character's own left, up from its floor, and the way it faces.");
    println!("Turns are {{pitch, yaw, roll}} in degrees from the resting pose: pitch + bends forward, yaw + turns to its left, roll + tilts to its left.");
    println!("Every operation takes \"clip\", and remembers it (and the frame) for the ones after it.");
    for o in v["ops"].as_array().unwrap() {
        if o["group"] != group {
            group = o["group"].as_str().unwrap();
            println!("\n== {group} ==");
        }
        println!("\n{}: {}", o["op"].as_str().unwrap(), o["about"].as_str().unwrap());
        for f in o["fields"].as_array().unwrap() {
            println!("  {}{} ({}): {}", f["name"].as_str().unwrap(), if f["needed"] == true { " *" } else { "" }, f["is"].as_str().unwrap(), f["about"].as_str().unwrap());
        }
        println!("  {}", o["example"]);
    }
}

/// Reads the operations someone gave: JSON, @file or - for stdin.
fn read_ops(text: &str) -> Result<Vec<Value>> {
    let text = match text {
        "-" => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).map_err(|e| format!("can't read the operations: {e}"))?;
            s
        }
        t if t.starts_with('@') => std::fs::read_to_string(&t[1..]).map_err(|e| format!("can't read {}: {e}", &t[1..]))?,
        t => t.to_string(),
    };
    match serde_json::from_str(&text).map_err(|e| format!("the operations aren't JSON: {e}"))? {
        Value::Array(l) => Ok(l),
        v @ Value::Object(_) => Ok(vec![v]),
        _ => Err("the operations are one JSON object or a list of them".into()),
    }
}

fn save_picture(img: &image::RgbImage, path: &Path) -> Result<()> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    img.write_to(&mut bytes, image::ImageFormat::Png).map_err(|e| format!("can't make the picture: {e}"))?;
    doc::replace(path, bytes.get_ref())
}

/// The look `do --look` takes, and what `look` starts from.
fn usual_look(clip: &clip::Clip, count: i32) -> Look {
    Look { frames: look::spread_frames(clip.length, clip.looping, count), views: vec![View::Round(0.0), View::Round(90.0)], width: 240, height: 300, bones: false, trail: None, near: None, follow: None, about: None, colors: None, stances: vec![] }
}

pub fn run(action: AnimateCommand, as_json: bool) -> Result<u8> {
    if let AnimateCommand::Ops { op } = &action {
        let v = describe(op.as_deref())?;
        if as_json { tell("animate_ops", v, true) } else { print_ops(&v) }
        return Ok(0);
    }
    let project = crate::terrain::project()?.dir;
    let project = project.as_path();
    let open = |name: Option<&str>| -> Result<(Store, Work)> {
        let store = store(project, name)?;
        let work = Work::open(project, &store)?;
        Ok((store, work))
    };
    match action {
        AnimateCommand::Ops { .. } => unreachable!(),
        AnimateCommand::New { name, model, takes, out } => {
            let work = create(project, &name, &model, takes, out, "agent")?;
            let mut v = work.info();
            v["file"] = json!(format!("animations/{name}{ENDING}"));
            if work.rig.limbs.len() < 4 {
                v["note"] = json!("Not every hand and foot was found by its bones' names. `z3d animate bones` shows what was; the limb operation makes any bone one that reach and pin work on.");
            }
            tell("animate_new", v, as_json);
        }
        AnimateCommand::Info { name: None, frame: None, clip: None } if files(project).len() != 1 => {
            let list: Vec<Value> = files(project).iter().map(|n| match Store::new(project, n).load() {
                Ok(d) => json!({ "name": n, "model": d.model, "out": d.out, "clips": d.clips.iter().map(|c| &c.name).collect::<Vec<_>>() }),
                Err(e) => json!({ "name": n, "broken": e }),
            }).collect();
            if list.is_empty() && !as_json {
                println!("No animation files yet: `z3d animate new <name> --model <file>` starts one.");
            } else {
                tell("animate_files", json!({ "files": list }), as_json);
            }
        }
        AnimateCommand::Info { name, clip, frame } => {
            let (store, work) = open(name.as_deref())?;
            let v = match frame {
                Some(f) => {
                    let c = &work.doc.clips[work.pick(clip.as_deref())?];
                    if !(0..=c.length).contains(&f) {
                        return Err(format!("frame {f} is outside \"{}\" (0 to {})", c.name, c.length));
                    }
                    work.pose_info(c, f)
                }
                None if clip.is_some() => work.clip_info(&work.doc.clips[work.pick(clip.as_deref())?]),
                None => {
                    let mut v = work.info();
                    v["name"] = json!(store.name);
                    if let Some(seen) = window::seeing(project, &store) {
                        v["person_sees"] = seen;
                    }
                    v
                }
            };
            tell("animate_info", v, as_json);
        }
        AnimateCommand::Bones { name, find, all, face } => {
            let (_, work) = open(name.as_deref())?;
            let v = if face { json!({ "face_shapes": work.rig.shapes.iter().map(|s| &s.name).collect::<Vec<_>>() }) } else { json!({ "bones": work.bone_list(find.as_deref(), all) }) };
            tell("animate_bones", v, as_json);
        }
        AnimateCommand::Do { name, ops, look } => {
            let list = read_ops(&ops)?;
            let (store, mut work) = open(Some(&name))?;
            let mut cursor = ops::Cursor::default();
            let done = change(&store, &mut work, &mut cursor, &list, "agent")?;
            let mut v = json!({ "done": list.iter().zip(done).map(|(o, mut r)| { r["op"] = o["op"].clone(); r }).collect::<Vec<_>>(), "wrote": work.doc.out });
            if let Some(to) = look {
                let clip = &work.doc.clips[work.pick(cursor.clip.as_deref())?];
                let (img, _) = look::sheet(&work, clip, &usual_look(clip, 8))?;
                save_picture(&img, &to)?;
                v["picture"] = json!(to);
            }
            tell("animate_do", v, as_json);
        }
        AnimateCommand::Look { name, clip, frames, count, sides, bones, trail, near, round, weights, poses, follow, size, reference, to } => {
            let (store, mut work) = open(name.as_deref())?;
            let shown = weights.map(|w| work.shown(&w)).transpose()?;
            let trouble = shown.as_ref().and_then(|s| s.1.clone());
            // With no clips yet: the character as it rests.
            let rest = clip::Clip::empty("rest", 30, 1);
            // Unless told otherwise, a trouble is shown in the pose it's worst in.
            let asked = clip.is_some() || !frames.is_empty() || !poses.is_empty();
            let worst = trouble.as_ref().filter(|_| !asked);
            let clip = clip.or_else(|| worst.filter(|t| t.frame.is_some()).map(|t| t.pose.clone()).filter(|p| work.doc.clip(p).is_some()));
            let stances = if poses.is_empty() && worst.is_none() { vec![] } else { work.stances(&poses, worst)? };
            let nothing = !stances.is_empty() || (clip.is_none() && work.doc.clips.is_empty());
            let clip = if nothing { &rest } else { &work.doc.clips[work.pick(clip.as_deref())?] };
            let count = if nothing { 1 } else { count };
            let to = to.unwrap_or_else(|| project.join(".z3d/animate").join(&store.name).join("look.png"));
            let (img, mut v) = match reference {
                Some(f) => look::reference(&work, clip, f)?,
                None => {
                    let (width, height) = crate::parse_size(&size)?;
                    if !(32..=2048).contains(&width) || !(32..=2048).contains(&height) {
                        return Err("--size is one picture on the sheet, 32 to 2048 pixels".into());
                    }
                    if let Some(f) = frames.iter().find(|f| !(0..=clip.length).contains(*f)) {
                        return Err(format!("frame {f} is outside \"{}\" (0 to {})", clip.name, clip.length));
                    }
                    let mut o = Look { width, height, bones, trail, near: near.map(|b| (b, round.unwrap_or(0.3).max(0.01))), follow, stances, ..usual_look(clip, count) };
                    if let Some((colors, trouble)) = shown {
                        o.colors = Some(colors);
                        if let Some(t) = trouble.filter(|_| o.near.is_none()) {
                            let round = round.unwrap_or((t.radius as f64 / work.rig.metre * 2.0).clamp(0.12, 0.6));
                            o.about = Some((t.points, round));
                        }
                    }
                    if let Some(f) = worst.and_then(|t| t.frame).filter(|f| !nothing && (0..=clip.length).contains(f)) {
                        o.frames = vec![f];
                    }
                    if !frames.is_empty() {
                        o.frames = frames;
                    }
                    o.views = sides.iter().map(|s| View::parse(s)).collect::<Result<_>>()?;
                    look::sheet(&work, clip, &o)?
                }
            };
            save_picture(&img, &to)?;
            v["picture"] = json!(to);
            tell("animate_look", v, as_json);
        }
        AnimateCommand::Check { name, clip } => {
            let (_, work) = open(name.as_deref())?;
            let which: Vec<usize> = if clip.is_some() { vec![work.pick(clip.as_deref())?] } else { (0..work.doc.clips.len()).collect() };
            let list: Vec<Value> = which.into_iter().map(|c| check::check(&work.rig, &work.doc.clips[c], &work.limbs)).collect();
            tell("animate_check", json!({ "clips": list }), as_json);
        }
        AnimateCommand::Weights { name, parts, most } => {
            let (_, mut work) = open(name.as_deref())?;
            let check = work.judge()?;
            let mut v = weigh::summary(&mut work, &check, most)?;
            v["poses"] = json!(check.poses);
            if parts {
                v["parts"] = weigh::parts(&mut work)?;
            }
            tell("animate_weights", v, as_json);
        }
        AnimateCommand::Measure { name, of, clip } => {
            let (_, work) = open(Some(&name))?;
            tell("animate_measure", work.measure(&work.doc.clips[work.pick(clip.as_deref())?], &of)?, as_json);
        }
        AnimateCommand::Import { name, files, in_place, simplify } => {
            let (store, mut work) = open(Some(&name))?;
            // From where the person is, not only from the game.
            let files: Vec<String> = files.iter().map(|f| std::fs::canonicalize(f).map_or_else(|_| f.clone(), |p| p.to_string_lossy().to_string())).collect();
            let done = change(&store, &mut work, &mut ops::Cursor::default(), &[json!({ "op": "import", "files": files, "in_place": in_place, "simplify": simplify })], "agent")?;
            tell("animate_import", done.into_iter().next().unwrap_or_default(), as_json);
        }
        AnimateCommand::Export { name, to, with_model, clips } => {
            let (_, work) = open(name.as_deref())?;
            let picked: Vec<clip::Clip> = if clips.is_empty() { work.doc.clips.clone() } else { clips.iter().map(|c| work.clip(c).map(|k| work.doc.clips[k].clone())).collect::<Result<_>>()? };
            if picked.is_empty() {
                return Err("there are no clips to write yet".into());
            }
            let to = to.or_else(|| work.doc.out.as_ref().map(|o| project.join(o))).ok_or("say where with --to: this file has no usual place")?;
            let bytes = if with_model {
                if std::fs::canonicalize(&to).ok().is_some_and(|t| Some(t) == std::fs::canonicalize(project.join(&work.doc.model)).ok()) {
                    return Err("that's the model itself: write the copy somewhere else".into());
                }
                let held: Vec<_> = work.doc.props.iter().map(|p| Ok((p.clone(), props::Thing::new(work.prop_scene(p)?, work.stands(p))))).collect::<Result<_>>()?;
                write::model_glb(&work.rig, &work.scene, &picked, &work.limbs, &held)?
            } else {
                write::motion_glb(&work.rig, &work.scene, &picked, &work.limbs)
            };
            doc::replace(&to, &bytes)?;
            tell("animate_export", json!({ "wrote": to, "bytes": bytes.len(), "clips": picked.iter().map(|c| &c.name).collect::<Vec<_>>() }), as_json);
        }
        AnimateCommand::Open { name, no_browser } => {
            let name = name.map(|n| store(project, Some(&n)).map(|s| s.name)).transpose()?;
            let url = window::open(project, name.as_deref())?;
            let opened = !no_browser && crate::zetta::login::open_browser(&url);
            tell("animate_open", json!({ "address": url, "opened": opened, "closes": "by itself, ten minutes after the last page is closed" }), as_json);
        }
        AnimateCommand::Close => tell("animate_close", json!({ "closed": window::close(project) }), as_json),
        AnimateCommand::Serve => window::serve(project)?,
        AnimateCommand::Undo { name, steps } => undo(project, &name, steps.max(1), as_json)?,
        AnimateCommand::Redo { name, steps } => undo(project, &name, -steps.max(1), as_json)?,
        AnimateCommand::History { name } => {
            let h = store(project, Some(&name))?.history();
            let list: Vec<Value> = h.steps.iter().enumerate().map(|(k, s)| json!({ "step": k, "what": s.label, "by": s.who, "clip": s.at.as_ref().map(|a| &a.0), "now": k == h.at })).collect();
            tell("animate_history", json!({ "steps": list }), as_json);
        }
    }
    Ok(0)
}

fn undo(project: &Path, name: &str, steps: i32, as_json: bool) -> Result<()> {
    let store = store(project, Some(name))?;
    let (done, note) = step_back(&store, &mut Work::open(project, &store)?, steps)?;
    let mut v = if steps > 0 { json!({ "undone": done }) } else { json!({ "redone": done }) };
    if let Some(n) = note {
        v["note"] = json!(n);
    }
    tell(if steps > 0 { "animate_undo" } else { "animate_redo" }, v, as_json);
    Ok(())
}
