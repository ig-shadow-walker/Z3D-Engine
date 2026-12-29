//! Every change to an animation, by agents and by the editor window alike: a list of operations,
//! done in order, all or nothing. (Most come from Neko Animator's commands, MIT: see NOTICE.md.)

use glam::{DQuat, DVec3};
use serde_json::{Map, Value, json};

use super::clip::{Channel, Clip, Hold, Id, Picture, Pin};
use super::curve::{EASES, Ease};
use super::doc::Prop;
use super::hands::{self, Finger};
use super::moves::{self, Spread};
use super::names::{FINGERS, Part, SIDES, Side};
use super::pose::{Pose, anchor_pin, channel_of};
use super::props;
use super::rig::{Limb, LimbKind};
use super::weigh;
use super::work::{Work, find_file, in_project};

/// What a field of an operation holds.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Number,
    Whole,
    Text,
    Yes,
    /// [left, up, forward]
    Spot,
    /// A list of them.
    Spots,
    /// {pitch, yaw, roll} in degrees
    Turn,
    /// [first, last]
    Frames,
    /// A list of whole numbers.
    Wholes,
    Names,
    One(&'static [&'static str]),
    Object,
    Numbers(usize),
}

impl Kind {
    pub fn says(self) -> String {
        match self {
            Kind::Number => "a number".into(),
            Kind::Whole => "a whole number".into(),
            Kind::Text => "text".into(),
            Kind::Yes => "true or false".into(),
            Kind::Spot => "[left, up, forward] in metres".into(),
            Kind::Spots => "a list of [left, up, forward] in metres".into(),
            Kind::Turn => "{\"pitch\", \"yaw\", \"roll\"} in degrees".into(),
            Kind::Frames => "[first, last] frame".into(),
            Kind::Wholes => "a list of frames".into(),
            Kind::Names => "a list of names".into(),
            Kind::One(list) => format!("one of {}", list.join(", ")),
            Kind::Object => "an object".into(),
            Kind::Numbers(n) => format!("{n} numbers"),
        }
    }

    fn fits(self, v: &Value) -> bool {
        let numbers = |n: Option<usize>| v.as_array().is_some_and(|l| n.is_none_or(|n| l.len() == n) && l.iter().all(Value::is_number));
        match self {
            Kind::Number => v.is_number(),
            Kind::Whole => v.as_f64().is_some_and(|f| f.fract() == 0.0),
            Kind::Text => v.is_string(),
            Kind::Yes => v.is_boolean(),
            Kind::Spot => numbers(Some(3)),
            Kind::Spots => v.as_array().is_some_and(|l| l.iter().all(|p| Kind::Spot.fits(p))),
            Kind::Turn => v.as_object().is_some_and(|m| m.iter().all(|(k, v)| ["pitch", "yaw", "roll"].contains(&k.as_str()) && v.is_number())),
            Kind::Frames => numbers(Some(2)),
            Kind::Wholes => numbers(None),
            Kind::Names => v.as_array().is_some_and(|l| l.iter().all(Value::is_string)),
            Kind::One(list) => v.as_str().is_some_and(|s| list.contains(&s)),
            Kind::Object => v.is_object(),
            Kind::Numbers(n) => numbers(Some(n)),
        }
    }
}

pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    /// Has to be given.
    pub needed: bool,
    pub about: &'static str,
}

const fn opt(name: &'static str, kind: Kind, about: &'static str) -> Field {
    Field { name, kind, needed: false, about }
}

const fn need(name: &'static str, kind: Kind, about: &'static str) -> Field {
    Field { name, kind, needed: true, about }
}

pub struct Op {
    pub name: &'static str,
    pub group: &'static str,
    pub about: &'static str,
    /// Its own fields; `frame` and `over` say whether it also takes those shared ones.
    pub fields: &'static [Field],
    pub frame: bool,
    pub over: bool,
    pub example: &'static str,
    run: fn(&mut Work, &mut Cursor, &Args) -> Result<Value, String>,
}

pub const FRAME: Field = opt("frame", Kind::Whole, "The frame to work on. Left out: the one the operation before used, or 0.");
pub const CLIP: Field = opt("clip", Kind::Text, "The clip to work on. Left out: the one the operation before used, or the only one.");
pub const OVER: [Field; 3] = [
    opt("over", Kind::Frames, "Make the change count for these frames too, on top of their motion. For recorded motion, which has a key on every frame."),
    opt("fade", Kind::Whole, "With over, or on its own round the frame: frames over which the change wears off (6)."),
    opt("same", Kind::Yes, "With over: exactly this pose all the way, instead of the same change added."),
];

// Which points of the skin a weight operation is for: what is named together narrows it down.
const TROUBLE: Field = opt("trouble", Kind::Text, "What `z3d animate weights` found, by its number, like w1.");
const OF_PART: Field = opt("part", Kind::Text, "Only this part of the model, by its name.");
const NEAR: Field = opt("near", Kind::Text, "Only round this bone.");
const AT: Field = opt("at", Kind::Spot, "Only round this place on the resting character.");
const RADIUS: Field = opt("radius", Kind::Number, "With near or at: how far round it, in metres (0.1).");
const HALF: Field = opt("side", Kind::One(&["left", "right"]), "Only the character's left or right half.");
const ABOVE: Field = opt("above", Kind::Number, "Only higher than this, in metres.");
const BELOW: Field = opt("below", Kind::Number, "Only lower than this, in metres.");
const KEEP: Field = opt("keep", Kind::Yes, "Keep it even when the character moves worse with it. Otherwise that is taken back.");

/// Where a batch is: the clip and frame its next operation works on.
#[derive(Clone, Debug, Default)]
pub struct Cursor {
    pub clip: Option<String>,
    pub frame: i32,
}

pub struct Args<'a>(pub &'a Map<String, Value>);

impl Args<'_> {
    pub fn has(&self, k: &str) -> bool {
        self.0.get(k).is_some_and(|v| !v.is_null())
    }
    pub fn number(&self, k: &str) -> Option<f64> {
        self.0.get(k)?.as_f64()
    }
    pub fn whole(&self, k: &str) -> Option<i32> {
        self.number(k).map(|v| v as i32)
    }
    pub fn text(&self, k: &str) -> Option<&str> {
        self.0.get(k)?.as_str()
    }
    pub fn yes(&self, k: &str) -> Option<bool> {
        self.0.get(k)?.as_bool()
    }
    pub fn list(&self, k: &str) -> Option<Vec<f64>> {
        Some(self.0.get(k)?.as_array()?.iter().filter_map(Value::as_f64).collect())
    }
    pub fn spot(&self, k: &str) -> Option<[f64; 3]> {
        self.list(k)?.try_into().ok()
    }
    pub fn names(&self, k: &str) -> Option<Vec<&str>> {
        Some(self.0.get(k)?.as_array()?.iter().filter_map(Value::as_str).collect())
    }
    pub fn object(&self, k: &str) -> Option<&Map<String, Value>> {
        self.0.get(k)?.as_object()
    }
    pub fn wholes(&self, k: &str) -> Option<Vec<i32>> {
        Some(self.list(k)?.into_iter().map(|v| v as i32).collect())
    }
    pub fn spots(&self, k: &str) -> Option<Vec<[f64; 3]>> {
        self.0.get(k)?.as_array()?.iter().map(|p| p.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?.try_into().ok()).collect()
    }
}

/// Does a list of operations. On an error nothing counts, and it says which one was wrong.
pub fn run(work: &mut Work, cursor: &mut Cursor, ops: &[Value]) -> Result<Vec<Value>, String> {
    let before = work.doc.clone();
    let weights = weigh::begin(work, ops)?;
    let mut out = Vec::new();
    for (n, op) in ops.iter().enumerate() {
        match one(work, cursor, op) {
            Ok(v) => out.push(v),
            Err(e) => {
                let name = op["op"].as_str().unwrap_or("?");
                work.set_doc(before)?;
                work.forget_weights();
                return Err(format!("{}{e}", if ops.len() > 1 { format!("operation {} ({name}), so none of them were done: ", n + 1) } else { format!("{name}: ") }));
            }
        }
    }
    if let Some(w) = weights
        && let Err(e) = weigh::finish(work, w, ops, &mut out)
    {
        work.set_doc(before)?;
        work.forget_weights();
        return Err(e);
    }
    Ok(out)
}

fn one(work: &mut Work, cursor: &mut Cursor, op: &Value) -> Result<Value, String> {
    let map = op.as_object().ok_or("an operation is an object like {\"op\": \"reach\", ...}")?;
    let name = map.get("op").and_then(Value::as_str).ok_or("it has no \"op\"")?;
    let known = OPS.iter().find(|o| o.name == name).ok_or_else(|| format!("there's no such operation: they are {}", OPS.iter().map(|o| o.name).collect::<Vec<_>>().join(", ")))?;
    let shared: Vec<&Field> = std::iter::once(&CLIP).chain(known.frame.then_some(&FRAME)).chain(known.over.then_some(&OVER).into_iter().flatten()).collect();
    let fields: Vec<&Field> = known.fields.iter().chain(shared.into_iter().filter(|s| known.fields.iter().all(|f| f.name != s.name))).collect();
    for (k, v) in map.iter().filter(|(k, _)| *k != "op") {
        let f = fields.iter().find(|f| f.name == k).ok_or_else(|| format!("it doesn't take \"{k}\": it takes {}", fields.iter().map(|f| f.name).collect::<Vec<_>>().join(", ")))?;
        if !v.is_null() && !f.kind.fits(v) {
            return Err(format!("\"{k}\" should be {}, not {v}", f.kind.says()));
        }
    }
    let args = Args(map);
    if let Some(f) = fields.iter().find(|f| f.needed && !args.has(f.name)) {
        return Err(format!("it needs \"{}\" ({})", f.name, f.kind.says()));
    }
    if name != "clip" && name != "new-clip" && name != "delete-clip" {
        if let Some(c) = args.text("clip") {
            work.clip(c)?;
            if cursor.clip.as_deref() != Some(c) {
                (cursor.clip, cursor.frame) = (Some(c.into()), 0);
            }
        }
        if let Some(f) = args.whole("frame")
            && known.frame
        {
            let clip = here(work, cursor)?;
            if f < 0 || f > clip.length {
                return Err(format!("frame {f} is outside \"{}\" (0 to {}): make it longer first with the clip operation", clip.name, clip.length));
            }
            cursor.frame = f;
        }
    }
    let out = (known.run)(work, cursor, &args)?;
    work.refresh()?;
    if let Some(c) = cursor.clip.as_ref().and_then(|c| work.doc.clip(c)) {
        cursor.frame = cursor.frame.min(work.doc.clips[c].length);
    }
    Ok(out)
}

/// What a batch did, in a few words: for the undo list.
pub fn label(ops: &[Value]) -> String {
    let say = |o: &Value| {
        let what = ["limb", "bone", "side", "part", "trouble", "prop", "kind", "action", "name"].iter().find_map(|k| o[*k].as_str()).map(str::to_string).or_else(|| o["bones"].as_object().map(|m| m.keys().take(3).cloned().collect::<Vec<_>>().join(", ")));
        format!("{}{}", o["op"].as_str().unwrap_or("change"), what.map(|w| format!(" {w}")).unwrap_or_default())
    };
    // Going to a clip is no change to speak of.
    let goes = |o: &&Value| o["op"] == "clip" && o.as_object().is_some_and(|m| m.keys().all(|k| k == "op" || k == "name"));
    let real: Vec<&Value> = ops.iter().filter(|o| !goes(o)).collect();
    match real[..] {
        [] => "nothing".into(),
        [one] => say(one),
        [first, ref rest @ ..] => format!("{} and {} more", say(first), rest.len()),
    }
}

// ---------- helpers ----------

fn index(work: &Work, cur: &Cursor) -> Result<usize, String> {
    work.pick(cur.clip.as_deref().filter(|c| work.doc.clip(c).is_some()))
}

fn here<'a>(work: &'a Work, cur: &Cursor) -> Result<&'a Clip, String> {
    Ok(&work.doc.clips[index(work, cur)?])
}

fn stretch(clip: &Clip, a: &Args) -> Result<(i32, i32), String> {
    let (from, to) = (a.whole("from").unwrap_or(0), a.whole("to").unwrap_or(clip.length));
    if from < 0 || to > clip.length || from >= to {
        return Err(format!("frames {from} to {to} don't fit in \"{}\" (0 to {})", clip.name, clip.length));
    }
    Ok((from, to))
}

fn spread(clip: &Clip, cur: &Cursor, a: &Args) -> Result<Option<Spread>, String> {
    let fade = a.whole("fade").map(|f| f.max(0));
    match a.wholes("over") {
        Some(o) => {
            let (from, to) = (o[0].min(o[1]), o[0].max(o[1]));
            if from < 0 || to > clip.length {
                return Err(format!("frames {from} to {to} don't fit in \"{}\" (0 to {})", clip.name, clip.length));
            }
            Ok(Some(Spread { from, to, fade: fade.unwrap_or(6), same: a.yes("same").unwrap_or(false) }))
        }
        None => Ok(fade.map(|f| Spread { from: cur.frame, to: cur.frame, fade: f.max(1), same: false })),
    }
}

/// Keys values of a pose on the current frame, or over a stretch.
fn write(work: &mut Work, at: usize, frame: i32, pose: &Pose, changes: &[(usize, Channel)], wide: Option<Spread>) {
    for &(i, c) in changes {
        let id = work.rig.id(i, c);
        let value = channel_of(&pose.local[i], c);
        put(work, at, frame, &id, value, wide);
    }
}

fn put(work: &mut Work, at: usize, frame: i32, id: &Id, value: Vec<f64>, wide: Option<Spread>) {
    let rest = work.rig.rest_value(id);
    let clip = &mut work.doc.clips[at];
    match wide {
        Some(s) => moves::spread_key(&work.rig, clip, id, frame, &value, s),
        None => clip.write_key(id, frame, value, rest),
    }
}

/// Saves a bone's new turn. A pinned hand or foot is held at it.
fn write_turn(work: &mut Work, at: usize, frame: i32, pose: &Pose, i: usize, wide: Option<Spread>) {
    let limb = work.limbs.iter().find(|l| l.end == i).cloned();
    let pin = limb.and_then(|l| work.doc.clips[at].pin_at(&l.id, frame));
    match pin.filter(|p| work.doc.clips[at].pins[*p].hold_angle) {
        Some(p) => work.doc.clips[at].pins[p].rot = pose.rot(i).to_array(),
        None => write(work, at, frame, pose, &[(i, Channel::Q)], wide),
    }
}

/// A turn in the character's own directions, as a turn of the scene.
fn turn_of(work: &Work, t: &Value) -> DQuat {
    let about = |axis: DVec3, k: &str| DQuat::from_axis_angle(axis, t[k].as_f64().unwrap_or(0.0).to_radians());
    about(DVec3::Y, "yaw") * about(work.rig.left, "pitch") * about(-work.rig.forward, "roll")
}

fn target(work: &Work, pose: &Pose, i: usize, a: &Args) -> Result<Option<DVec3>, String> {
    Ok(match (a.spot("to"), a.spot("by")) {
        (Some(_), Some(_)) => return Err("give \"to\" (a place) or \"by\" (a distance), not both".into()),
        (Some(p), None) => Some(work.rig.to_scene(p)),
        (None, Some(d)) => Some(if a.text("from") == Some("rest") { work.rig.nodes[i].rest_p } else { pose.at(i) } + work.rig.direction(d)),
        (None, None) => None,
    })
}

fn some_bones(work: &Work, a: &Args) -> Result<Vec<usize>, String> {
    let found = match (a.text("part"), a.names("bones")) {
        (Some(p), None) => moves::part_bones(&work.rig, p),
        (None, Some(b)) => b.into_iter().map(|b| work.bone(b)).collect::<Result<_, _>>()?,
        _ => return Err("give either \"part\" or \"bones\"".into()),
    };
    if found.is_empty() {
        return Err("this model has no such part: name its bones instead".into());
    }
    Ok(found)
}

fn sides(a: &Args) -> Vec<Side> {
    match a.text("side") {
        Some("left") => vec![Side::Left],
        Some("right") => vec![Side::Right],
        _ => SIDES.to_vec(),
    }
}

fn round(v: f64, to: f64) -> f64 {
    (v * to).round() / to + 0.0
}

fn short(work: &Work, at: usize) -> Value {
    let c = &work.doc.clips[at];
    json!({ "clip": c.name, "length": c.length, "fps": c.fps })
}

// ---------- the operations ----------

const FROM: Field = opt("from", Kind::Whole, "First frame (0).");
const TO: Field = opt("to", Kind::Whole, "Last frame (the end).");
const TO_SPOT: Field = opt("to", Kind::Spot, "A place: metres to the character's left, up from its floor, and forward.");
const BY_SPOT: Field = opt("by", Kind::Spot, "Or a distance from where it is.");
const FROM_REST: Field = opt("from", Kind::One(&["now", "rest"]), "Where \"by\" starts (now).");
const PART: Field = opt("part", Kind::One(&moves::PARTS), "A part of the body, with everything that hangs from it.");
const BONES: Field = opt("bones", Kind::Names, "Or these bones only.");
const SIDE: Field = need("side", Kind::One(&["left", "right", "both"]), "Which hand.");

pub const OPS: &[Op] = &[
    // ---- clips
    Op {
        name: "new-clip",
        group: "Clips",
        about: "Makes a clip, empty or a copy of another. What follows works on it.",
        fields: &[need("name", Kind::Text, "Its name: what the game plays it by."), opt("copy", Kind::Text, "Start as a copy of this clip."), opt("length", Kind::Whole, "Last frame (60)."), opt("fps", Kind::Whole, "Frames a second (30)."), opt("loop", Kind::Yes, "Plays round and round (true).")],
        frame: false,
        over: false,
        example: r#"{"op":"new-clip","name":"Walk","length":32}"#,
        run: new_clip,
    },
    Op {
        name: "clip",
        group: "Clips",
        about: "Goes to a clip, or changes its name, length, frame rate or looping. Changing fps keeps the timing.",
        fields: &[opt("name", Kind::Text, "Which clip."), opt("rename", Kind::Text, "Its new name."), opt("length", Kind::Whole, "Last frame. Keys after it are dropped."), opt("fps", Kind::Whole, "Frames a second."), opt("loop", Kind::Yes, "Plays round and round.")],
        frame: false,
        over: false,
        example: r#"{"op":"clip","name":"Walk","loop":true}"#,
        run: change_clip,
    },
    Op { name: "delete-clip", group: "Clips", about: "Takes a clip out.", fields: &[need("name", Kind::Text, "Which clip.")], frame: false, over: false, example: r#"{"op":"delete-clip","name":"Test"}"#, run: delete_clip },
    Op {
        name: "import",
        group: "Clips",
        about: "Brings in the animations of other files (GLB, glTF, FBX) for this character. They may be made for another skeleton: names, size and proportions are matched, and standing feet stay standing.",
        fields: &[need("files", Kind::Names, "The files. Ones from a pack go together: if some have no resting pose, add the pack's T-pose file."), opt("in_place", Kind::Yes, "Take out the travel along the floor, for a game that moves the character itself."), opt("simplify", Kind::Yes, "Keep only the keys the motion needs, so it can be edited by hand.")],
        frame: false,
        over: false,
        example: r#"{"op":"import","files":["~/Downloads/Kick.fbx"],"simplify":true}"#,
        run: import,
    },
    // ---- posing
    Op {
        name: "turn",
        group: "Posing",
        about: "Turns bones: hips, spine, chest, neck, head, shoulders, tail. Angles are from the resting pose, in the directions the character faces, whatever the bone's own axes are: pitch + bends forward, yaw + turns to its left, roll + tilts to its left. For arms and legs use reach.",
        fields: &[need("bones", Kind::Object, "Bone to angles: {\"spine1\": {\"pitch\": 15}, \"head\": {\"yaw\": -30}}."), opt("add", Kind::Yes, "Add to the pose it has now instead of starting from the resting pose.")],
        frame: true,
        over: true,
        example: r#"{"op":"turn","frame":8,"bones":{"chest":{"pitch":12,"yaw":-20},"head":{"yaw":15}}}"#,
        run: turn,
    },
    Op {
        name: "reach",
        group: "Posing",
        about: "Puts a hand or foot somewhere and the whole arm or leg follows. On a pinned limb this moves the pin.",
        fields: &[
            need("limb", Kind::Text, "left-hand, right-hand, left-foot, right-foot, or one the limb operation made."),
            TO_SPOT,
            BY_SPOT,
            FROM_REST,
            opt("angle", Kind::Turn, "How the hand or foot itself is turned from rest. Left out, a hand follows its forearm and a foot keeps its angle."),
            opt("bend", Kind::Spot, "Which way the elbow or knee points: [0, -1, 0] is down."),
        ],
        frame: true,
        over: true,
        example: r#"{"op":"reach","frame":12,"limb":"right-hand","to":[-0.1,1.35,0.55],"bend":[-0.5,-1,0]}"#,
        run: reach,
    },
    Op {
        name: "move",
        group: "Posing",
        about: "Moves the body by its hips. Pinned hands and feet stay where they are, so pin the feet before a squat or a sway.",
        fields: &[opt("bone", Kind::Text, "Another bone that can move (hips)."), TO_SPOT, BY_SPOT, FROM_REST],
        frame: true,
        over: true,
        example: r#"{"op":"move","frame":10,"by":[0,-0.2,0],"from":"rest"}"#,
        run: move_body,
    },
    Op {
        name: "hand",
        group: "Posing",
        about: "Shapes the fingers, and turns the whole hand: where the fingers point and which way the palm faces. Do this after reach, which moves the arm.",
        fields: &[
            SIDE,
            opt("shape", Kind::One(&hands::SHAPES), "A ready-made shape."),
            opt("fingers", Kind::Object, "Changes on top: thumb, index, middle, ring, little to 0 (straight) … 1 (closed), or {\"bend\": [knuckle, middle, tip], \"spread\": -1…1}."),
            opt("spread", Kind::Number, "Fans all fingers out (1) or presses them together (-1)."),
            opt("point", Kind::Spot, "Where the fingers point. With side both, left means outward for each hand."),
            opt("palm", Kind::Spot, "Where the palm faces, the same way."),
        ],
        frame: true,
        over: true,
        example: r#"{"op":"hand","frame":0,"side":"both","shape":"fist"}"#,
        run: hand,
    },
    Op { name: "face", group: "Posing", about: "Sets face shapes: 0 off, 1 full. `z3d animate bones --face` lists them.", fields: &[need("shapes", Kind::Object, "Shape to strength.")], frame: true, over: true, example: r#"{"op":"face","frame":5,"shapes":{"blink":1}}"#, run: face },
    Op {
        name: "pose",
        group: "Posing",
        about: "Works on the whole pose: copies it to other frames (flipped too), flips it left to right, puts it back to rest, or keys it as it is.",
        fields: &[need("action", Kind::One(&["copy", "copy-flipped", "flip", "left-to-right", "right-to-left", "rest", "key"]), "What to do."), opt("to", Kind::Wholes, "Frames to copy to.")],
        frame: true,
        over: false,
        example: r#"{"op":"pose","frame":0,"action":"copy-flipped","to":[16]}"#,
        run: whole_pose,
    },
    Op {
        name: "set",
        group: "Posing",
        about: "Gives a bone exact numbers, in its own parent's space, as the file keeps them. The editor window uses this.",
        fields: &[need("bone", Kind::Text, "Which bone."), opt("q", Kind::Numbers(4), "Turn as x, y, z, w."), opt("p", Kind::Numbers(3), "Place."), opt("s", Kind::Numbers(3), "Size.")],
        frame: true,
        over: true,
        example: r#"{"op":"set","frame":0,"bone":"Lid","q":[0.5,0,0,0.866]}"#,
        run: set,
    },
    // ---- pins
    Op {
        name: "pin",
        group: "Pins",
        about: "Holds a hand or foot exactly in place for a stretch of frames while the rest of the body moves. On one that's pinned from that frame already, changes the pin.",
        fields: &[need("limb", Kind::Text, "Which limb."), opt("from", Kind::Whole, "First frame (the current one)."), opt("to", Kind::Whole, "Frame where it lets go (never)."), opt("at", Kind::Spot, "Hold it here instead of where it is."), opt("hold_angle", Kind::Yes, "Hold its angle too (true)."), opt("ease", Kind::Whole, "Frames to ease in and out (0).")],
        frame: false,
        over: false,
        example: r#"{"op":"pin","limb":"left-foot","from":0,"to":16}"#,
        run: pin,
    },
    Op {
        name: "pin-change",
        group: "Pins",
        about: "Moves the ends of a pin, or changes how it holds.",
        fields: &[need("limb", Kind::Text, "Which limb."), opt("from", Kind::Whole, "Its new first frame."), opt("to", Kind::Whole, "Its new last frame; -1 for never."), opt("hold_angle", Kind::Yes, "Hold its angle too."), opt("ease", Kind::Whole, "Frames to ease in and out.")],
        frame: true,
        over: false,
        example: r#"{"op":"pin-change","frame":4,"limb":"left-foot","to":20}"#,
        run: pin_change,
    },
    Op { name: "unpin", group: "Pins", about: "Lets a hand or foot go from a frame on, or takes all its pins away.", fields: &[need("limb", Kind::Text, "Which limb."), opt("all", Kind::Yes, "Every pin of this limb.")], frame: true, over: false, example: r#"{"op":"unpin","limb":"left-foot","frame":16}"#, run: unpin },
    Op {
        name: "limb",
        group: "Pins",
        about: "Makes any bone the tip of a limb, so reach and pin work on it: a tail, an extra arm, an animal's leg.",
        fields: &[need("bone", Kind::Text, "The bone at the tip. The two above it bend."), opt("remove", Kind::Yes, "Take the limb away again.")],
        frame: false,
        over: false,
        example: r#"{"op":"limb","bone":"Tail4"}"#,
        run: limb,
    },
    // ---- keys and time
    Op {
        name: "keys",
        group: "Keys and time",
        about: "Lists, deletes, moves or copies keys, or changes how they ease.",
        fields: &[
            need("action", Kind::One(&["list", "delete", "move", "copy", "ease"]), "What to do."),
            opt("frames", Kind::Frames, "Only these frames (all)."),
            opt("bones", Kind::Names, "Only these bones or face shapes."),
            opt("only", Kind::Names, "Or exactly these keys: [\"Hips|q@10\"]."),
            opt("by", Kind::Whole, "move: how many frames later."),
            opt("to", Kind::Whole, "copy: the frame where the copy starts."),
            opt("ease", Kind::One(&EASES), "auto flows through, smooth starts and stops softly, in starts slow and ends fast (a strike), out starts fast and ends slow (a landing), linear is even, hold jumps at the next key."),
        ],
        frame: false,
        over: false,
        example: r#"{"op":"keys","action":"move","frames":[10,20],"by":4}"#,
        run: keys,
    },
    Op {
        name: "between",
        group: "Keys and time",
        about: "Shapes the way from one key pose to the next, at a frame between them. \"ease\" shapes the time; \"pose\" adds a pose there, 0 like the one before, 1 like the one after.",
        fields: &[opt("ease", Kind::One(&EASES), "As for keys."), opt("pose", Kind::Number, "Below 0 winds up further back, above 1 goes past (-0.5 to 1.5).")],
        frame: true,
        over: false,
        example: r#"{"op":"between","frame":7,"ease":"in"}"#,
        run: between,
    },
    Op {
        name: "tidy",
        group: "Keys and time",
        about: "simplify removes keys the motion doesn't need. close-loop makes the last frame match the first. in-place takes out the travel along the floor.",
        fields: &[need("action", Kind::One(&["simplify", "close-loop", "in-place"]), "What to do.")],
        frame: false,
        over: false,
        example: r#"{"op":"tidy","action":"close-loop"}"#,
        run: tidy,
    },
    Op { name: "speed", group: "Keys and time", about: "Plays some frames faster or slower. What comes after moves along.", fields: &[need("times", Kind::Number, "0.5 is half as fast, 2 twice as fast."), FROM, TO, opt("ramp", Kind::Whole, "Frames at each end over which the speed changes (0).")], frame: false, over: false, example: r#"{"op":"speed","times":2,"from":10,"to":16}"#, run: speed },
    Op { name: "pause", group: "Keys and time", about: "Stops everything on one frame for a moment, the way games do when a hit lands.", fields: &[need("frames", Kind::Whole, "For how many frames.")], frame: true, over: false, example: r#"{"op":"pause","frame":14,"frames":3}"#, run: pause },
    Op { name: "cut", group: "Keys and time", about: "Keeps only these frames.", fields: &[FROM, TO], frame: false, over: false, example: r#"{"op":"cut","from":10,"to":50}"#, run: cut },
    // ---- action
    Op {
        name: "spin",
        group: "Action",
        about: "Turns the whole body round or over between two frames: a spinning cut, a backflip, a cartwheel. Arms and legs keep doing what they do, so start from a jump or a swing.",
        fields: &[
            need("kind", Kind::One(&moves::SPINS), "turn goes round, to its left."),
            need("from", Kind::Whole, "First frame."),
            need("to", Kind::Whole, "Last frame."),
            opt("turns", Kind::Number, "How many (1); minus goes the other way. Only turn may be part of one."),
            opt("lean", Kind::Number, "turn: degrees the circle tips."),
            opt("lean_to", Kind::Number, "turn: where the head goes, 0 ahead, 90 to its left."),
            opt("softness", Kind::Number, "0 even speed … 1 soft start and stop (0.5)."),
            opt("hop", Kind::Number, "Metres higher at the middle."),
            opt("travel", Kind::Spot, "Where it ends up, as a distance."),
        ],
        frame: false,
        over: false,
        example: r#"{"op":"spin","kind":"backflip","from":12,"to":30,"hop":0.6}"#,
        run: spin,
    },
    Op { name: "travel", group: "Action", about: "Makes the body cover more or less ground between two frames.", fields: &[need("times", Kind::Number, "0 stays on the spot, 0.5 goes half as far."), FROM, TO], frame: false, over: false, example: r#"{"op":"travel","times":0.5}"#, run: travel },
    Op { name: "face-way", group: "Action", about: "Turns the whole clip to face another way, path and all.", fields: &[need("degrees", Kind::Number, "+ is to the character's left.")], frame: false, over: false, example: r#"{"op":"face-way","degrees":90}"#, run: face_way },
    Op {
        name: "borrow",
        group: "Action",
        about: "Part of the body does what it does in another clip, for a while: a throwing arm during a flip.",
        fields: &[need("animation", Kind::Text, "The clip to take it from."), PART, BONES, opt("at", Kind::Whole, "Frame here where it starts (the current one)."), opt("from", Kind::Whole, "Its first frame (0)."), opt("to", Kind::Whole, "Its last frame (its end)."), opt("blend", Kind::Whole, "Frames to blend in and out (6)."), opt("strength", Kind::Number, "0 to 1 (1).")],
        frame: false,
        over: false,
        example: r#"{"op":"borrow","animation":"Throw","part":"right-arm","at":10}"#,
        run: borrow,
    },
    Op {
        name: "join",
        group: "Action",
        about: "Plays another clip after this one, from the place where it ends.",
        fields: &[need("animation", Kind::Text, "The clip that follows."), opt("blend", Kind::Whole, "Frames in which one turns into the other (6)."), opt("turn", Kind::Number, "Degrees to turn the second to its left."), opt("match_facing", Kind::Yes, "Turn the second to face where the first ends.")],
        frame: false,
        over: false,
        example: r#"{"op":"join","animation":"Land","blend":4}"#,
        run: join,
    },
    Op {
        name: "keep-still",
        group: "Action",
        about: "Part of the body waits while the rest goes on, then catches up: arms that hold a blade out while the body spins.",
        fields: &[PART, BONES, need("from", Kind::Whole, "First frame."), need("to", Kind::Whole, "Last frame."), opt("catch_up", Kind::Whole, "Frames it takes to catch up (8).")],
        frame: false,
        over: false,
        example: r#"{"op":"keep-still","part":"upper-body","from":10,"to":18}"#,
        run: keep_still,
    },
    // ---- props
    Op {
        name: "prop",
        group: "Props",
        about: "Puts something in a hand or on another bone, or changes one that's there. In a hand it sits in the closed fingers: up is along the handle past the thumb, forward is where the knuckles point.",
        fields: &[
            need("name", Kind::Text, "Its name: a new one adds it."),
            opt("model", Kind::Text, "A model in the game, or sword for the built-in one (sword)."),
            opt("bone", Kind::Text, "Where (right hand)."),
            opt("at", Kind::Spot, "Metres from where it sits by itself."),
            opt("turn", Kind::Turn, "In a hand: pitch + tips it past the knuckles, yaw + rolls it in the hand, roll + tilts it sideways."),
            opt("size", Kind::Number, "1 is as made."),
            opt("grip", Kind::Yes, "Close the fingers round it, in the clip that's worked on."),
        ],
        frame: false,
        over: false,
        example: r#"{"op":"prop","name":"Sword","bone":"right hand","grip":true}"#,
        run: prop,
    },
    Op {
        name: "prop-move",
        group: "Props",
        about: "Puts a prop on another bone for some frames, or takes it away: a sword on the back until it's drawn, a knife that's thrown. It stays exactly where it is on the frame where it changes hands.",
        fields: &[need("prop", Kind::Text, "Which prop."), need("bone", Kind::Text, "Where to, or none; always takes it back to its usual place in the whole clip."), FROM, opt("to", Kind::Whole, "Frame where it goes back (never)."), opt("as_at", Kind::Whole, "Where on the new bone: the place it has on this frame (to when from is 0, else from). Pick a frame where the hand is at that bone, or the prop floats beside it.")],
        frame: false,
        over: false,
        example: r#"{"op":"prop-move","prop":"Sword","bone":"hips","from":0,"to":14}"#,
        run: prop_move,
    },
    Op { name: "prop-remove", group: "Props", about: "Takes a prop out of the file.", fields: &[need("name", Kind::Text, "Which prop.")], frame: false, over: false, example: r#"{"op":"prop-remove","name":"Sword"}"#, run: prop_remove },
    // ---- pictures
    Op {
        name: "picture",
        group: "Poses from pictures",
        about: "Keeps a picture on a frame to pose from. `z3d animate look --reference` shows it under a grid of pixel numbers, to read off where the joints are.",
        fields: &[opt("file", Kind::Text, "A PNG or JPG."), opt("view", Kind::Number, "The side it shows: 0 from the front (0), 90 from the character's left, 180 from behind, -90 from its right."), opt("remove", Kind::Yes, "Take the picture off the frame.")],
        frame: true,
        over: false,
        example: r#"{"op":"picture","frame":0,"file":"refs/punch.png","view":-90}"#,
        run: picture,
    },
    Op {
        name: "pose-from",
        group: "Poses from pictures",
        about: "Poses the whole body from where its joints are in a picture (the 18 points OpenPose uses), or from an OpenPose JSON file. Shoulders and hips are needed. Points given before for this picture are kept, so a few can be corrected.",
        fields: &[
            opt("points", Kind::Object, "Joint to [x, y] in pixels, or [x, y, depth]: 1 is towards the viewer, 0 level with the joint before it, -1 away. Left and right are the character's own. Joints: nose, neck, left_/right_ shoulder, elbow, wrist, hip, knee, ankle, eye, ear."),
            opt("file", Kind::Text, "Or an OpenPose JSON file."),
            opt("view", Kind::Number, "The side the picture shows."),
            opt("facing", Kind::Number, "Degrees the body is turned to its own left (worked out)."),
            opt("floor", Kind::Number, "Pixel height of the floor under the soles."),
            opt("top", Kind::Number, "Pixel height of the top of the head of someone standing up straight: with floor, gives the exact size."),
            opt("like", Kind::Whole, "The same camera as the picture on this frame, so a jump really leaves the ground."),
        ],
        frame: true,
        over: false,
        example: r#"{"op":"pose-from","frame":0,"view":0,"points":{"neck":[256,140],"left_shoulder":[290,142],"right_shoulder":[222,142],"left_hip":[276,270],"right_hip":[236,270],"left_wrist":[360,90]}}"#,
        run: pose_from,
    },
    // ---- the skin
    Op {
        name: "weights-fix",
        group: "The skin's weights",
        about: "Mends by itself: for each bad trouble it tries what usually helps, measures every try in the test poses and all animations, and keeps the best. Look at the worst pose afterwards. `starting_over_scores` in the answer means that weighing a part again (weights-again) would do far better than these small mends.",
        fields: &[TROUBLE, OF_PART, opt("most", Kind::Whole, "How many troubles at most (12)."), KEEP],
        frame: false,
        over: false,
        example: r#"{"op":"weights-fix"}"#,
        run: weigh::fix,
    },
    Op {
        name: "weights-take-off",
        group: "The skin's weights",
        about: "Takes bones off some of the surface: a coat off the hand it follows. With a trouble, off the whole patch round it. What else holds the points takes over.",
        fields: &[TROUBLE, opt("bones", Kind::Names, "Which bones, their fingers and twist bones with them. Left out: the whole limb the trouble says is wrong."), OF_PART, NEAR, AT, RADIUS, HALF, ABOVE, BELOW, KEEP],
        frame: false,
        over: false,
        example: r#"{"op":"weights-take-off","trouble":"w1"}"#,
        run: weigh::take_off,
    },
    Op {
        name: "weights-give",
        group: "The skin's weights",
        about: "Gives some of the surface to a bone: all that holds it, or only what some bones hold.",
        fields: &[need("to", Kind::Text, "The bone that gets it."), opt("bones", Kind::Names, "Only from these bones (all)."), opt("amount", Kind::Number, "How much of it, 0 to 1 (1)."), TROUBLE, OF_PART, NEAR, AT, RADIUS, HALF, ABOVE, BELOW, KEEP],
        frame: false,
        over: false,
        example: r#"{"op":"weights-give","to":"head","part":"Hat"}"#,
        run: weigh::give,
    },
    Op {
        name: "weights-smooth",
        group: "The skin's weights",
        about: "Evens the weights out over the surface: for a hard edge between two bones, a sharp or torn fold.",
        fields: &[TROUBLE, opt("amount", Kind::Number, "How strongly, 0 to 1 (0.6)."), opt("spread", Kind::Number, "How far along the surface it reaches, in metres (0.05 on a person)."), OF_PART, NEAR, AT, RADIUS, HALF, ABOVE, BELOW, KEEP],
        frame: false,
        over: false,
        example: r#"{"op":"weights-smooth","near":"left lower arm","radius":0.12}"#,
        run: weigh::smooth,
    },
    Op {
        name: "weights-follow",
        group: "The skin's weights",
        about: "Makes a loose piece that comes away (a buckle, a pocket, a button) move with what it lies on, or a sleeve or boot that stays behind with the limb it goes round.",
        fields: &[Field { needed: true, ..TROUBLE }, KEEP],
        frame: false,
        over: false,
        example: r#"{"op":"weights-follow","trouble":"w2"}"#,
        run: weigh::follow,
    },
    Op {
        name: "weights-mirror",
        group: "The skin's weights",
        about: "Copies the weights of one side onto the other: when one arm or leg moves well and the other doesn't.",
        fields: &[need("from", Kind::One(&["left", "right"]), "The good side."), OF_PART, KEEP],
        frame: false,
        over: false,
        example: r#"{"op":"weights-mirror","from":"left"}"#,
        run: weigh::mirror,
    },
    Op {
        name: "weights-again",
        group: "The skin's weights",
        about: "Works a part's weights out again from where the bones are: only from limbs the part goes round, or from the shape of the whole body when it's all one mesh, whichever measures better. For weights too far gone to mend: what was good there goes too.",
        fields: &[OF_PART, KEEP],
        frame: false,
        over: false,
        example: r#"{"op":"weights-again","part":"Coat"}"#,
        run: weigh::again,
    },
    Op {
        name: "weights-paint",
        group: "The skin's weights",
        about: "A brush: dabs on the surface of the resting character that add a bone's hold, take it away, or even all bones out. It doesn't go through to a surface behind. What it does is not measured or taken back.",
        fields: &[
            opt("tool", Kind::One(&["add", "remove", "smooth"]), "add when left out."),
            opt("bone", Kind::Text, "The bone to add or remove."),
            need("dabs", Kind::Spots, "Where, on the resting character."),
            opt("radius", Kind::Number, "The brush's size in metres (0.05). It gets weaker towards its edge."),
            opt("strength", Kind::Number, "How much one dab does in its middle, 0.01 to 1 (0.3)."),
            opt("mirror", Kind::Yes, "Do the same on the other side with the other side's bone."),
            OF_PART,
        ],
        frame: false,
        over: false,
        example: r#"{"op":"weights-paint","bone":"left upper arm","dabs":[[0.2,1.4,0]],"radius":0.06}"#,
        run: weigh::paint,
    },
    // ---- the file
    Op {
        name: "file",
        group: "The file",
        about: "Changes what the file is for: its character, or where the game's GLB goes.",
        fields: &[opt("model", Kind::Text, "Another character with the same bones."), opt("out", Kind::Text, "Where the GLB is written after every change; none to write only with export.")],
        frame: false,
        over: false,
        example: r#"{"op":"file","out":"assets/animations/hero.glb"}"#,
        run: change_file,
    },
];

fn check_fps(a: &Args) -> Result<Option<i32>, String> {
    match a.whole("fps") {
        Some(f) if !(1..=240).contains(&f) => Err("fps is 1 to 240".into()),
        f => Ok(f),
    }
}

fn check_length(a: &Args) -> Result<Option<i32>, String> {
    match a.whole("length") {
        Some(l) if !(1..=100_000).contains(&l) => Err("length is 1 to 100000 frames".into()),
        l => Ok(l),
    }
}

fn new_clip(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let name = a.text("name").unwrap().trim();
    if name.is_empty() {
        return Err("a clip needs a name".into());
    }
    if work.doc.clip(name).is_some() {
        return Err(format!("there's a clip called \"{name}\" already"));
    }
    let (fps, length) = (check_fps(a)?, check_length(a)?);
    let mut clip = match a.text("copy") {
        Some(c) => Clip { name: name.into(), ..work.doc.clips[work.clip(c)?].clone() },
        None => Clip::empty(name, 30, 60),
    };
    if let Some(fps) = fps {
        clip.set_fps(fps);
        if !a.has("copy") {
            clip.length = 60;
        }
    }
    if let Some(length) = length {
        clip.set_length(length);
    }
    clip.looping = a.yes("loop").unwrap_or(clip.looping);
    work.doc.clips.push(clip);
    *cur = Cursor { clip: Some(name.into()), frame: 0 };
    Ok(short(work, work.doc.clips.len() - 1))
}

fn change_clip(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    if let Some(n) = a.text("name").or(a.text("clip")) {
        work.clip(n)?;
        if cur.clip.as_deref() != Some(n) {
            *cur = Cursor { clip: Some(n.into()), frame: 0 };
        }
    }
    let at = index(work, cur)?;
    let (fps, length) = (check_fps(a)?, check_length(a)?);
    if let Some(n) = a.text("rename").map(str::trim) {
        if n.is_empty() || work.doc.clip(n).is_some_and(|k| k != at) {
            return Err(format!("\"{n}\" can't be its name: it's empty or taken"));
        }
        work.doc.clips[at].name = n.into();
        cur.clip = Some(n.into());
    }
    let clip = &mut work.doc.clips[at];
    if let Some(f) = fps {
        clip.set_fps(f);
    }
    if let Some(l) = length {
        clip.set_length(l);
    }
    if let Some(l) = a.yes("loop") {
        clip.looping = l;
    }
    Ok(short(work, at))
}

fn delete_clip(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = work.clip(a.text("name").unwrap())?;
    work.doc.clips.remove(at);
    *cur = Cursor::default();
    Ok(json!({ "clips": work.doc.clips.iter().map(|c| &c.name).collect::<Vec<_>>() }))
}

fn import(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    use super::retarget::{borrow_rest, find_rest, import_take, retarget};
    use super::{rig::Rig, scene::Scene};
    let files = a.names("files").unwrap();
    let (mut failed, mut opened) = (Vec::new(), Vec::new());
    for name in &files {
        let home = std::env::var("HOME").unwrap_or_default();
        let path = name.strip_prefix("~/").map_or_else(|| name.to_string(), |r| format!("{home}/{r}"));
        let read = || -> Result<_, String> {
            let scene = Scene::open(&find_file(&work.project, &path)?)?;
            let rig = Rig::build(&scene)?;
            let (rest, good) = find_rest(&scene, &rig);
            Ok((scene, rig, rest, good))
        };
        match read() {
            Ok(o) => opened.push((path, o)),
            Err(e) => failed.push(json!({ "file": name, "why": e })),
        }
    }
    let (own_rest, own_good) = find_rest(&work.scene, &work.rig);
    let (mut added, mut unsure) = (Vec::new(), Vec::new());
    for (path, (scene, rig, rest, good)) in &opened {
        let stem = std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().to_string();
        let takes: Vec<_> = scene.takes().into_iter().filter(|t| t.seconds() > 0.0).collect();
        if takes.is_empty() {
            // A T-pose file that came along to lend its resting pose is no failure.
            if files.len() == 1 || !good {
                failed.push(json!({ "file": path, "why": "there's no animation in it" }));
            }
            continue;
        }
        // A file that starts in the middle of a move can use the resting pose of another with the same bones.
        let rest = if *good {
            Some(rest.clone())
        } else {
            opened.iter().filter(|(_, o)| o.3).find_map(|(_, o)| borrow_rest(rig, &o.1, &o.2)).or_else(|| if own_good { borrow_rest(rig, &work.rig, &own_rest) } else { None })
        };
        if rest.is_none() {
            unsure.push(stem.clone());
        }
        let rest = rest.unwrap_or_else(|| find_rest(scene, rig).0);
        let same = rig.nodes.len() == work.rig.nodes.len() && rig.nodes.iter().zip(&work.rig.nodes).all(|(x, y)| x.key == y.key && x.parent == y.parent && x.rest_p.distance(y.rest_p) < work.rig.height * 1e-4 && x.rest_q.dot(y.rest_q).abs() > 0.99999);
        for take in &takes {
            let given = import_take(rig, take);
            let made = if same { Ok(given) } else { retarget(rig, &given, &rest, &work.rig, &own_rest) };
            match made {
                Ok(mut clip) => {
                    // One take a file is usually called "mixamo.com" or "Take 001", which says nothing.
                    clip.name = work.doc.free_name(if takes.len() == 1 { &stem } else { &take.name });
                    if a.yes("in_place") == Some(true) {
                        moves::in_place(&work.rig, &mut clip);
                    }
                    if a.yes("simplify") == Some(true) {
                        moves::simplify(&work.rig, &mut clip);
                    }
                    added.push(json!({ "clip": clip.name, "length": clip.length, "fps": clip.fps, "keys": clip.key_count() }));
                    cur.clip.replace(clip.name.clone());
                    cur.frame = 0;
                    work.doc.clips.push(clip);
                }
                Err(e) => failed.push(json!({ "file": path, "why": e })),
            }
        }
    }
    if added.is_empty() {
        return Err(failed.iter().map(|f| format!("{}: {}", f["file"].as_str().unwrap_or(""), f["why"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("; "));
    }
    let mut out = json!({ "added": added });
    if !failed.is_empty() {
        out["failed"] = json!(failed);
    }
    if !unsure.is_empty() {
        out["no_resting_pose"] = json!(unsure);
        out["advice"] = json!("These start in the middle of a move, so the body may lean or bend wrong: check with look. If it does, import them again together with a T-pose file from the same pack.");
    }
    Ok(out)
}

fn turn(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let wide = spread(&work.doc.clips[at], cur, a)?;
    let mut done = Vec::new();
    let mut list: Vec<(usize, &Value)> = Vec::new();
    for (name, t) in a.object("bones").unwrap() {
        if !Kind::Turn.fits(t) {
            return Err(format!("\"{name}\" should be {}", Kind::Turn.says()));
        }
        list.push((work.bone(name)?, t));
    }
    // Parents first, so what hangs from them starts from the right place.
    list.sort_by_key(|(i, _)| *i);
    for (i, t) in list {
        let mut pose = work.pose(&work.doc.clips[at], cur.frame as f64);
        let n = &work.rig.nodes[i];
        // As if everything above this bone were at rest, so each angle means the same in any pose.
        let above = n.rest_q * n.rest.q.inverse();
        let start = if a.yes("add") == Some(true) { pose.local[i].q } else { n.rest.q };
        pose.local[i].q = (above.inverse() * turn_of(work, t) * above * start).normalize();
        pose.update(&work.rig, i);
        write_turn(work, at, cur.frame, &pose, i, wide);
        done.push(work.rig.nodes[i].key.clone());
    }
    Ok(json!({ "frame": cur.frame, "turned": done }))
}

fn reach(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let limb = work.limb(a.text("limb").unwrap())?;
    let wide = spread(&work.doc.clips[at], cur, a)?;
    let mut pose = work.pose(&work.doc.clips[at], cur.frame as f64);
    let goal = target(work, &pose, limb.end, a)?;
    if goal.is_none() && !a.has("bend") && !a.has("angle") {
        return Err("give \"to\", \"by\", \"angle\" or \"bend\"".into());
    }
    let angle = a.0.get("angle").map(|t| turn_of(work, t) * work.rig.nodes[limb.end].rest_q);
    let bones = limb.bones().map(|i| (i, Channel::Q));
    let pin = work.doc.clips[at].pin_at(&limb.id, cur.frame);
    if let Some(p) = pin {
        let pin = &mut work.doc.clips[at].pins[p];
        if let Some(g) = goal {
            pin.pos = g.to_array();
        }
        if let Some(q) = angle {
            pin.rot = q.to_array();
        }
        settle(work, at, p);
        pose = work.pose(&work.doc.clips[at], cur.frame as f64);
    } else if goal.is_some() || angle.is_some() {
        // A hand goes with its forearm; a foot keeps its angle.
        let keep = angle.or((limb.kind != LimbKind::Arm).then(|| pose.rot(limb.end)));
        let to = goal.unwrap_or(pose.at(limb.end));
        pose.reach(&work.rig, &limb, to, keep);
        write(work, at, cur.frame, &pose, &bones, wide);
    }
    if let Some(b) = a.spot("bend") {
        pose.bend_toward(&work.rig, &limb, work.rig.direction(b));
        write(work, at, cur.frame, &pose, &bones, wide);
    }
    let pose = work.pose(&work.doc.clips[at], cur.frame as f64);
    let mut out = json!({ "frame": cur.frame, "at": work.rig.from_scene(pose.at(limb.end)) });
    let off = goal.map_or(0.0, |g| g.distance(pose.at(limb.end)) / work.rig.metre);
    if off > 0.002 {
        out["too_far_by"] = json!(round(off, 1000.0));
        out["advice"] = json!("Out of reach: move the body closer, or pick a nearer place.");
    }
    Ok(out)
}

fn move_body(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let i = match a.text("bone") {
        Some(b) => work.bone(b)?,
        None => work.rig.hips().ok_or("this model has no hips: say which bone")?,
    };
    if work.limbs.iter().any(|l| l.end == i) {
        return Err("use reach for hands and feet".into());
    }
    if !work.rig.can_move(i) {
        return Err("only the hips or a bone at the top of the skeleton can be moved: use turn for this one".into());
    }
    let wide = spread(&work.doc.clips[at], cur, a)?;
    let mut pose = work.pose(&work.doc.clips[at], cur.frame as f64);
    let goal = target(work, &pose, i, a)?.ok_or("give \"to\" (a place) or \"by\" (a distance)")?;
    pose.set_at(&work.rig, i, goal);
    write(work, at, cur.frame, &pose, &[(i, Channel::P)], wide);
    let (pose, missed) = Pose::of(&work.rig, &work.doc.clips[at], cur.frame as f64, &work.limbs);
    let mut out = json!({ "frame": cur.frame, "at": work.rig.from_scene(pose.at(i)) });
    if !missed.is_empty() {
        out["out_of_reach"] = json!(missed);
    }
    Ok(out)
}

fn finger_of(v: &Value, name: &str) -> Result<(Option<[f64; 3]>, Option<f64>), String> {
    let bad = || format!("{name} should be a number from 0 to 1, or {{\"bend\": [knuckle, middle, tip], \"spread\": 0}}");
    let bend = |v: &Value| match v {
        Value::Null => Ok(None),
        v if v.is_number() => Ok(Some([v.as_f64().unwrap(); 3])),
        v => v.as_array().and_then(|l| <[f64; 3]>::try_from(l.iter().filter_map(Value::as_f64).collect::<Vec<_>>()).ok()).map(Some).ok_or_else(bad),
    };
    match v {
        Value::Object(m) if m.keys().all(|k| k == "bend" || k == "spread") => Ok((bend(&v["bend"])?, v["spread"].as_f64())),
        v if v.is_number() => Ok((bend(v)?, None)),
        _ => Err(bad()),
    }
}

fn hand(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let wide = spread(&work.doc.clips[at], cur, a)?;
    if !["shape", "fingers", "spread", "point"].iter().any(|k| a.has(k)) {
        return Err("give \"shape\", \"fingers\", \"spread\" or \"point\"".into());
    }
    if a.has("point") != a.has("palm") {
        return Err("give \"point\" and \"palm\" together".into());
    }
    let mut out = Map::new();
    for side in sides(a) {
        let pose = work.pose(&work.doc.clips[at], cur.frame as f64);
        if ["shape", "fingers", "spread"].iter().any(|k| a.has(k)) {
            if work.rig.slot(side, Part::Finger(1, 1)).is_none() {
                return Err(format!("this model has no finger bones on its {} hand", side.name()));
            }
            let now = hands::read_hand(&work.rig, &pose, side);
            let mut shape = a.text("shape").and_then(hands::shape).unwrap_or([None; 5]);
            for (name, v) in a.object("fingers").into_iter().flatten() {
                let f = FINGERS.iter().position(|f| f == name).ok_or_else(|| format!("no finger is called {name}: they are {}", FINGERS.join(", ")))?;
                let (bend, spread) = finger_of(v, name)?;
                let from = shape[f].unwrap_or(now[f]);
                shape[f] = Some(Finger { bend: bend.unwrap_or(from.bend), spread: spread.unwrap_or(from.spread) });
            }
            if let Some(s) = a.number("spread") {
                for f in 0..5 {
                    shape[f] = Some(Finger { spread: hands::fan(f, s), ..shape[f].unwrap_or(now[f]) });
                }
            }
            let mut pose = pose.clone();
            let turns = hands::pose_hand(&work.rig, side, &shape);
            for (i, q) in &turns {
                pose.local[*i].q = *q;
            }
            write(work, at, cur.frame, &pose, &turns.iter().map(|(i, _)| (*i, Channel::Q)).collect::<Vec<_>>(), wide);
        }
        if let (Some(point), Some(palm)) = (a.spot("point"), a.spot("palm")) {
            // Outward is the other way for the right hand.
            let own = |v: [f64; 3]| work.rig.direction(if a.text("side") == Some("both") && side == Side::Right { [-v[0], v[1], v[2]] } else { v });
            let hand = work.rig.slot(side, Part::Hand).ok_or("this model has no hand bones")?;
            let q = hands::aim_hand(&work.rig, side, own(point), own(palm)).ok_or("\"point\" and \"palm\" have to be two different directions, on a hand with fingers")?;
            let mut pose = work.pose(&work.doc.clips[at], cur.frame as f64);
            pose.set_rot(&work.rig, hand, q);
            write_turn(work, at, cur.frame, &pose, hand, wide);
        }
        let now = hands::read_hand(&work.rig, &work.pose(&work.doc.clips[at], cur.frame as f64), side);
        out.insert(side.name().into(), FINGERS.iter().zip(now).map(|(n, f)| (n.to_string(), json!({ "bend": f.bend.map(|b| round(b, 100.0)), "spread": round(f.spread, 100.0) }))).collect::<Map<_, _>>().into());
    }
    out.insert("frame".into(), json!(cur.frame));
    Ok(Value::Object(out))
}

fn face(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let wide = spread(&work.doc.clips[at], cur, a)?;
    let shapes = a.object("shapes").unwrap();
    for (name, v) in shapes {
        work.shape(name)?;
        let v = v.as_f64().ok_or_else(|| format!("{name} should be a number"))?;
        put(work, at, cur.frame, &Id::new(name, Channel::W), vec![v], wide);
    }
    Ok(json!({ "frame": cur.frame, "set": shapes.keys().collect::<Vec<_>>() }))
}

fn whole_pose(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let clip = &work.doc.clips[at];
    let length = clip.length;
    let bones = moves::body_bones(&work.rig, clip);
    let mut pose = work.pose(clip, cur.frame as f64);
    let mut frames = vec![cur.frame];
    let action = a.text("action").unwrap();
    let mut changed = bones.clone();
    match action {
        "copy" | "copy-flipped" => {
            frames = a.wholes("to").filter(|t| !t.is_empty()).ok_or("give the frames to copy to in \"to\"")?;
            if let Some(f) = frames.iter().find(|f| **f < 0 || **f > length) {
                return Err(format!("frame {f} is outside this clip (0 to {length})"));
            }
            if action == "copy-flipped" {
                pose.mirror(&work.rig, None);
            }
        }
        "rest" => pose = Pose::rest(&work.rig),
        "key" => {}
        _ => {
            let onto = match action {
                "left-to-right" => Some(Side::Right),
                "right-to-left" => Some(Side::Left),
                _ => None,
            };
            changed = pose.mirror(&work.rig, onto).into_iter().filter(|i| bones.contains(i) || work.rig.mirror[*i] != *i).collect();
        }
    }
    let changes = work.with_moves(&work.doc.clips[at], &changed);
    for f in &frames {
        write(work, at, *f, &pose, &changes, None);
    }
    Ok(json!({ "frames": frames, "key_frames": work.doc.clips[at].key_frames().len() }))
}

fn set(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let i = work.bone(a.text("bone").unwrap())?;
    let wide = spread(&work.doc.clips[at], cur, a)?;
    let mut pose = work.pose(&work.doc.clips[at], cur.frame as f64);
    let mut changes = Vec::new();
    if let Some(p) = a.list("p") {
        pose.local[i].p = super::pose::vec(&p);
        changes.push((i, Channel::P));
    }
    if let Some(s) = a.list("s") {
        pose.local[i].s = super::pose::vec(&s);
        changes.push((i, Channel::S));
    }
    if let Some(q) = a.list("q") {
        pose.local[i].q = super::pose::quat(&q);
    } else if changes.is_empty() {
        return Err("give \"q\", \"p\" or \"s\"".into());
    }
    pose.update(&work.rig, i);
    write(work, at, cur.frame, &pose, &changes, wide);
    if a.has("q") {
        write_turn(work, at, cur.frame, &pose, i, wide);
    }
    Ok(json!({ "frame": cur.frame, "set": work.rig.nodes[i].key }))
}

/// Keys the held pose at both ends of a pin, so nothing jumps there.
fn settle(work: &mut Work, at: usize, p: usize) {
    let clip = &mut work.doc.clips[at];
    let pin = clip.pins[p].clone();
    if let Some(limb) = work.limbs.iter().find(|l| l.id == pin.limb) {
        anchor_pin(&work.rig, clip, limb, &pin, pin.start, &work.limbs);
        if let Some(end) = pin.end {
            anchor_pin(&work.rig, clip, limb, &pin, end, &work.limbs);
        }
    }
}

fn find_pin(clip: &Clip, limb: &Limb, start: i32) -> usize {
    clip.pins.iter().position(|p| p.limb == limb.id && p.start == start).unwrap()
}

fn pin(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let limb = work.limb(a.text("limb").unwrap())?;
    let clip = &work.doc.clips[at];
    let from = a.whole("from").unwrap_or(cur.frame);
    let to = a.whole("to");
    if from < 0 || from > clip.length {
        return Err(format!("frame {from} is outside this clip (0 to {})", clip.length));
    }
    if to.is_some_and(|t| t <= from) {
        return Err("\"to\" has to be after \"from\"".into());
    }
    cur.frame = from;
    let old = clip.pin_at(&limb.id, from).map(|p| clip.pins[p].clone());
    if let Some(p) = old.as_ref().filter(|p| p.start != from) {
        return Err(format!("{} is already pinned from frame {}: unpin it there first", limb.id, p.start));
    }
    let pose = work.pose(clip, from as f64);
    let length = clip.length;
    let new = Pin {
        limb: limb.id.clone(),
        start: from,
        end: to.filter(|t| *t <= length).or(if to.is_none() { old.as_ref().and_then(|p| p.end) } else { None }),
        pos: a.spot("at").map_or(pose.at(limb.end), |p| work.rig.to_scene(p)).to_array(),
        rot: pose.rot(limb.end).to_array(),
        hold_angle: a.yes("hold_angle").or(old.as_ref().map(|p| p.hold_angle)).unwrap_or(true),
        ease: a.whole("ease").or(old.as_ref().map(|p| p.ease)).unwrap_or(0).max(0),
    };
    let place = new.pos;
    work.doc.clips[at].add_pin(new);
    let p = find_pin(&work.doc.clips[at], &limb, from);
    settle(work, at, p);
    Ok(json!({ "limb": limb.id, "from": from, "to": work.doc.clips[at].pins[p].end, "at": work.rig.from_scene(DVec3::from_array(place)) }))
}

fn pin_change(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let limb = work.limb(a.text("limb").unwrap())?;
    let clip = &mut work.doc.clips[at];
    let p = clip.pin_at(&limb.id, cur.frame).ok_or_else(|| format!("{} isn't pinned on frame {}", limb.id, cur.frame))?;
    let mut pin = clip.pins.remove(p);
    pin.start = a.whole("from").unwrap_or(pin.start).clamp(0, clip.length);
    if let Some(t) = a.whole("to") {
        pin.end = (t >= 0 && t <= clip.length).then_some(t);
    }
    pin.end = pin.end.map(|e| e.max(pin.start + 1));
    pin.hold_angle = a.yes("hold_angle").unwrap_or(pin.hold_angle);
    pin.ease = a.whole("ease").unwrap_or(pin.ease).max(0);
    let start = pin.start;
    clip.add_pin(pin);
    let p = find_pin(clip, &limb, start);
    settle(work, at, p);
    cur.frame = start;
    let pin = &work.doc.clips[at].pins[p];
    Ok(json!({ "limb": limb.id, "from": pin.start, "to": pin.end, "ease": pin.ease, "hold_angle": pin.hold_angle }))
}

fn unpin(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let limb = work.limb(a.text("limb").unwrap())?;
    let clip = &mut work.doc.clips[at];
    if a.yes("all") == Some(true) {
        clip.pins.retain(|p| p.limb != limb.id);
    } else {
        let p = clip.pin_at(&limb.id, cur.frame).ok_or_else(|| format!("{} isn't pinned on frame {}", limb.id, cur.frame))?;
        let pin = clip.pins[p].clone();
        if cur.frame > pin.start {
            anchor_pin(&work.rig, clip, &limb, &pin, cur.frame, &work.limbs);
            clip.pins[p].end = Some(cur.frame);
        } else {
            clip.pins.remove(p);
        }
    }
    Ok(json!({ "limb": limb.id, "pins": work.doc.clips[at].pins.iter().filter(|p| p.limb == limb.id).map(|p| json!([p.start, p.end])).collect::<Vec<_>>() }))
}

fn limb(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let i = work.bone(a.text("bone").unwrap())?;
    let key = work.rig.nodes[i].key.clone();
    if a.yes("remove") == Some(true) {
        if !work.doc.limbs.contains(&key) {
            return Err(format!("{key} isn't a limb the file made"));
        }
        work.doc.limbs.retain(|k| *k != key);
        work.doc.clips.iter_mut().for_each(|c| c.pins.retain(|p| p.limb != key));
        return Ok(json!({ "removed": key }));
    }
    if work.limbs.iter().any(|l| l.end == i) {
        return Err(format!("{key} is the tip of a limb already"));
    }
    let limb = work.rig.custom_limb(i).ok_or("there have to be two bones above it, each with some length")?;
    work.doc.limbs.push(key);
    Ok(json!({ "limb": limb.id, "bends": [work.rig.nodes[limb.upper].key, work.rig.nodes[limb.middle].key] }))
}

fn keys(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let clip = &work.doc.clips[at];
    let range = a.wholes("frames").map_or((0, clip.length), |f| (f[0].min(f[1]), f[0].max(f[1])));
    let nodes: Option<Vec<String>> = match a.names("bones") {
        Some(list) => Some(list.into_iter().map(|b| if work.shape(b).is_ok() { Ok(b.to_string()) } else { work.bone(b).map(|i| work.rig.nodes[i].key.clone()) }).collect::<Result<_, _>>()?),
        None => None,
    };
    let only: Option<Vec<(Id, i32)>> = match a.names("only") {
        Some(list) => Some(list.into_iter().map(|k| k.rsplit_once('@').and_then(|(id, f)| Some((Id::parse(id)?, f.parse().ok()?))).ok_or_else(|| format!("a key is written like Hips|q@10, not {k}"))).collect::<Result<_, _>>()?),
        None => None,
    };
    let only: Option<std::collections::BTreeSet<(Id, i32)>> = only.map(|l| l.into_iter().collect());
    let hit = |id: &Id, f: i32| match &only {
        Some(set) => set.contains(&(id.clone(), f)),
        None => f >= range.0 && f <= range.1 && nodes.as_ref().is_none_or(|n| n.contains(&id.node)),
    };
    let count: usize = clip.tracks.iter().map(|(id, t)| t.iter().filter(|k| hit(id, k.f)).count()).sum();
    let action = a.text("action").unwrap();
    if action == "list" {
        let mut out = Map::new();
        for (id, t) in &clip.tracks {
            let list: Vec<Value> = t.iter().filter(|k| hit(id, k.f)).map(|k| if k.e == Ease::Auto { json!(k.f) } else { json!([k.f, k.e.name()]) }).collect();
            if !list.is_empty() {
                out.insert(id.to_string(), json!(list));
            }
        }
        return Ok(json!({ "clip": clip.name, "keys": out }));
    }
    if count == 0 {
        return Err("there are no keys there".into());
    }
    let length = clip.length;
    match action {
        "ease" => {
            let e = a.text("ease").and_then(Ease::parse).ok_or("give \"ease\"")?;
            for (id, t) in &mut work.doc.clips[at].tracks {
                t.iter_mut().filter(|k| hit(id, k.f)).for_each(|k| k.e = e);
            }
        }
        "delete" => {
            let clip = &mut work.doc.clips[at];
            for (id, t) in &mut clip.tracks {
                t.retain(|k| !hit(id, k.f));
            }
            clip.tracks.retain(|_, t| !t.is_empty());
        }
        _ => {
            let first = clip.tracks.iter().flat_map(|(id, t)| t.iter().filter(|k| hit(id, k.f)).map(|k| k.f)).min().unwrap();
            let by = if action == "copy" { a.whole("to").ok_or("give \"to\"")? - first } else { a.whole("by").ok_or("give \"by\"")? };
            let last = clip.tracks.iter().flat_map(|(id, t)| t.iter().filter(|k| hit(id, k.f)).map(|k| k.f)).max().unwrap();
            if first + by < 0 || (action == "move" && last + by > length) {
                return Err(format!("that would put keys outside the clip (0 to {length})"));
            }
            for (id, t) in &mut work.doc.clips[at].tracks {
                let moved: Vec<_> = t.iter().filter(|k| hit(id, k.f)).cloned().collect();
                if action == "move" {
                    t.retain(|k| !hit(id, k.f));
                }
                for k in moved.into_iter().filter(|k| k.f + by <= length) {
                    super::curve::set_key(t, k.f + by, k.v, Some(k.e));
                }
            }
        }
    }
    Ok(json!({ "keys": count, "key_frames": work.doc.clips[at].key_frames().len() }))
}

fn between(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let clip = &mut work.doc.clips[at];
    let (ease, pose) = (a.text("ease").and_then(Ease::parse), a.number("pose"));
    if ease.is_none() && pose.is_none() {
        return Err("give \"ease\" or \"pose\"".into());
    }
    if clip.poses_around(cur.frame as f64 + if pose.is_none() { 0.5 } else { 0.0 }).is_none() {
        return Err(format!("frame {} isn't between two key poses", cur.frame));
    }
    if let Some(e) = ease {
        clip.ease_at(cur.frame, e);
    }
    if let Some(w) = pose {
        clip.in_between(cur.frame, w.clamp(-0.5, 1.5));
    }
    Ok(json!({ "frame": cur.frame, "key_frames": clip.key_frames().len() }))
}

fn tidy(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let clip = &mut work.doc.clips[at];
    Ok(match a.text("action") {
        Some("simplify") => {
            let (before, after) = moves::simplify(&work.rig, clip);
            json!({ "keys_before": before, "keys": after })
        }
        Some("in-place") => json!({ "changed": moves::in_place(&work.rig, clip) }),
        _ => {
            clip.close_loop();
            json!({ "done": true })
        }
    })
}

fn speed(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let (from, to) = stretch(&work.doc.clips[at], a)?;
    moves::change_speed(&work.rig, &mut work.doc.clips[at], from, to, a.number("times").unwrap(), a.whole("ramp").unwrap_or(0).max(0))?;
    Ok(short(work, at))
}

fn pause(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let n = a.whole("frames").filter(|n| *n >= 1).ok_or("\"frames\" has to be at least 1")?;
    moves::hit_pause(&work.rig, &mut work.doc.clips[at], cur.frame, n);
    Ok(short(work, at))
}

fn cut(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let (from, to) = stretch(&work.doc.clips[at], a)?;
    work.doc.clips[at].cut(from, to)?;
    cur.frame = (cur.frame - from).max(0);
    Ok(short(work, at))
}

fn spin(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let (from, to) = stretch(&work.doc.clips[at], a)?;
    let turns = a.number("turns").unwrap_or(1.0);
    let o = moves::Spin {
        from,
        to,
        kind: a.text("kind").unwrap().into(),
        turns,
        lean: a.number("lean").unwrap_or(0.0),
        lean_to: a.number("lean_to").unwrap_or(0.0),
        softness: a.number("softness").unwrap_or(0.5),
        hop: a.number("hop").unwrap_or(0.0) * work.rig.metre,
        travel: a.spot("travel").map_or(DVec3::ZERO, |v| work.rig.direction(v)),
    };
    moves::spin(&work.rig, &mut work.doc.clips[at], &o)?;
    let pace = (turns.abs() * 360.0 / (to - from) as f64).round();
    let mut out = short(work, at);
    out["degrees_a_frame"] = json!(pace);
    if pace > 45.0 {
        out["advice"] = json!("That's fast for this frame rate: set fps to 60 first for a smoother file.");
    }
    Ok(out)
}

fn travel(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let (from, to) = stretch(&work.doc.clips[at], a)?;
    moves::scale_travel(&work.rig, &mut work.doc.clips[at], from, to, a.number("times").unwrap());
    Ok(short(work, at))
}

fn face_way(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    moves::turn_all(&work.rig, &mut work.doc.clips[at], a.number("degrees").unwrap());
    Ok(short(work, at))
}

fn borrow(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let source = work.doc.clips[work.clip(a.text("animation").unwrap())?].clone();
    let (from, to) = stretch(&source, a)?;
    let o = moves::Borrow { bones: some_bones(work, a)?, at: a.whole("at").unwrap_or(cur.frame), from, to, blend: a.whole("blend").unwrap_or(6).max(0), strength: a.number("strength").unwrap_or(1.0).clamp(0.0, 1.0) };
    if o.at < 0 || o.at > work.doc.clips[at].length {
        return Err("\"at\" is outside this clip".into());
    }
    let end = moves::borrow(&work.rig, &mut work.doc.clips[at], &source, &o)?;
    let mut out = short(work, at);
    out["frames"] = json!([o.at, end]);
    Ok(out)
}

fn join(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let mut next = work.doc.clips[work.clip(a.text("animation").unwrap())?].clone();
    // What the first one left somewhere is back in its usual place, unless the second says otherwise.
    let back: Vec<Hold> = work.doc.props.iter().filter(|p| work.doc.clips[at].holds.iter().any(|h| h.prop == p.name) && next.hold_at(&p.name, 0.0).is_none()).map(props::usual).collect();
    next.holds.splice(0..0, back);
    let start = moves::join(&work.rig, &mut work.doc.clips[at], &next, a.whole("blend").unwrap_or(6).max(1), a.number("turn").unwrap_or(0.0), a.yes("match_facing").unwrap_or(false), &work.limbs)?;
    let mut out = short(work, at);
    out["starts_at"] = json!(start);
    Ok(out)
}

fn keep_still(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let (from, to) = stretch(&work.doc.clips[at], a)?;
    let length = work.doc.clips[at].length;
    if to >= length {
        return Err("leave some frames after \"to\" to catch up".into());
    }
    let bones = some_bones(work, a)?;
    moves::keep_still(&work.rig, &mut work.doc.clips[at], &bones, from, to, (to + a.whole("catch_up").unwrap_or(8).max(1)).min(length))?;
    Ok(short(work, at))
}

fn prop_named(work: &Work, name: &str) -> Result<usize, String> {
    work.doc.props.iter().position(|p| p.name == name).ok_or_else(|| format!("no prop is called \"{name}\": there is {}", if work.doc.props.is_empty() { "none".into() } else { work.doc.props.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ") }))
}

fn prop(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let name = a.text("name").unwrap().trim();
    if name.is_empty() || work.rig.by_key.contains_key(name) {
        return Err("a prop needs a name of its own, not a bone's".into());
    }
    if a.number("size").is_some_and(|s| s <= 0.0) {
        return Err("\"size\" has to be more than 0".into());
    }
    let model = match a.text("model") {
        Some(props::SWORD) => Some(props::SWORD.to_string()),
        Some(m) => Some(in_project(&work.project, &find_file(&work.project, m)?)?),
        None => None,
    };
    let bone = a.text("bone").map(|b| work.bone(b)).transpose()?;
    let k = match prop_named(work, name) {
        Ok(k) => k,
        Err(_) => {
            let i = bone.map_or_else(|| work.bone("right hand"), Ok)?;
            work.doc.props.push(Prop { name: name.into(), bone: work.rig.nodes[i].key.clone(), model: props::SWORD.into(), at: [0.0; 3], turn: [0.0; 3], size: 1.0 });
            work.doc.props.len() - 1
        }
    };
    let p = &mut work.doc.props[k];
    let was = (p.model.clone(), p.bone.clone());
    if let Some(m) = model {
        p.model = m;
    }
    if let Some(i) = bone {
        p.bone = work.rig.nodes[i].key.clone();
    }
    p.at = a.spot("at").unwrap_or(p.at);
    p.size = a.number("size").unwrap_or(p.size);
    if let Some(t) = a.object("turn") {
        let deg = |k: &str| t.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        p.turn = [deg("pitch"), deg("yaw"), -deg("roll")];
    }
    if was != (p.model.clone(), p.bone.clone()) {
        work.things.remove(name);
    }
    work.refresh()?;
    if a.yes("grip") == Some(true) {
        let at = index(work, cur)?;
        let i = work.rig.by_key[&work.doc.props[k].bone];
        let side = props::hand_side(&work.rig, i).ok_or("it isn't in a hand, so there's nothing to close")?;
        let turns = hands::pose_hand(&work.rig, side, &hands::shape("grip").unwrap());
        if turns.is_empty() {
            return Err("that hand has no finger bones to close".into());
        }
        for (i, q) in turns {
            work.doc.clips[at].tracks.insert(work.rig.id(i, Channel::Q), vec![super::curve::Key { f: 0, v: q.to_array().to_vec(), e: Ease::Auto }]);
        }
    }
    Ok(work.prop_info(&work.doc.props[k], &Pose::rest(&work.rig)))
}

fn prop_move(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let p = work.doc.props[prop_named(work, a.text("prop").unwrap())?].clone();
    let clip = &work.doc.clips[at];
    let length = clip.length;
    let tell = |c: &Clip| json!({ "clip": c.name, "props_move": c.holds.iter().map(|h| json!({ "prop": h.prop, "from": h.f, "bone": h.bone })).collect::<Vec<_>>() });
    if a.text("bone") == Some("always") {
        work.doc.clips[at].holds.retain(|h| h.prop != p.name);
        return Ok(tell(&work.doc.clips[at]));
    }
    let (from, _) = stretch(clip, a)?;
    let until = a.whole("to").filter(|t| *t < length);
    let bone = match a.text("bone") {
        Some("none") => None,
        Some(b) => Some(work.bone(b)?),
        None => None,
    };
    let mut hold = Hold { bone: bone.map(|i| work.rig.nodes[i].key.clone()), f: from, ..props::usual(&p) };
    if let Some(i) = bone
        && (a.has("as_at") || hold.bone.as_deref() != Some(&p.bone))
    {
        let frame = a.whole("as_at").unwrap_or(match until {
            Some(t) if from == 0 => t,
            _ => from,
        });
        if frame < 0 || frame > length {
            return Err("\"as_at\" is outside this clip".into());
        }
        let pose = work.pose(clip, frame as f64);
        let now = props::place(&work.rig, &pose, &p, clip, frame as f64).ok_or("the prop isn't there on that frame")?;
        (hold.at, hold.turn) = props::stay_on(&work.rig, &pose, i, now);
    }
    work.doc.clips[at].set_hold(hold, until, props::usual(&p));
    Ok(tell(&work.doc.clips[at]))
}

fn prop_remove(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    let k = prop_named(work, a.text("name").unwrap())?;
    let p = work.doc.props.remove(k);
    work.doc.clips.iter_mut().for_each(|c| c.holds.retain(|h| h.prop != p.name));
    Ok(json!({ "removed": p.name }))
}

fn picture(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    let at = index(work, cur)?;
    let frame = cur.frame;
    let on = work.doc.clips[at].pictures.iter().position(|p| p.f == frame);
    if a.yes("remove") == Some(true) {
        work.doc.clips[at].pictures.remove(on.ok_or_else(|| format!("there's no picture on frame {frame}"))?);
    } else if let Some(file) = a.text("file") {
        let path = find_file(&work.project, file)?;
        let (width, height) = image::image_dimensions(&path).map_err(|e| format!("{file} isn't a picture that opens: {e}"))?;
        let clip = &mut work.doc.clips[at];
        clip.pictures.retain(|p| p.f != frame);
        // A picture outside the game stays where it is: only this computer needs it.
        let file = in_project(&work.project, &path).unwrap_or_else(|_| path.to_string_lossy().to_string());
        clip.pictures.push(Picture { f: frame, file, view: a.number("view").unwrap_or(0.0), points: Default::default(), fit: None });
        clip.pictures.sort_by_key(|p| p.f);
        return Ok(json!({ "frame": frame, "width": width, "height": height, "next": "Read the joints off `z3d animate look --reference`, then use pose-from." }));
    } else {
        let p = &mut work.doc.clips[at].pictures[on.ok_or("give the picture's \"file\"")?];
        p.view = a.number("view").unwrap_or(p.view);
    }
    Ok(json!({ "pictures": work.doc.clips[at].pictures.iter().map(|p| json!({ "frame": p.f, "file": p.file, "view": p.view })).collect::<Vec<_>>() }))
}

fn pose_from(work: &mut Work, cur: &mut Cursor, a: &Args) -> Result<Value, String> {
    use super::points::{POINTS, Solve, from_json, solve};
    let at = index(work, cur)?;
    let frame = cur.frame;
    let on = work.doc.clips[at].pictures.iter().position(|p| p.f == frame);
    let known = on.map(|k| work.doc.clips[at].pictures[k].clone());
    if a.has("points") == a.has("file") {
        return Err("give either \"points\" or \"file\"".into());
    }
    let size = known.as_ref().and_then(|p| image::image_dimensions(work.project.join(&p.file)).ok()).map(|(w, h)| (w as f64, h as f64));
    let (mut points, mut hand_points, mut canvas) = (known.as_ref().map(|p| p.points.clone()).unwrap_or_default(), [vec![], vec![]], size);
    if let Some(file) = a.text("file") {
        let path = find_file(&work.project, file)?;
        let text = std::fs::read_to_string(&path).map_err(|e| format!("can't read {file}: {e}"))?;
        (points, hand_points, canvas) = from_json(&text, size)?;
    }
    for (name, v) in a.object("points").into_iter().flatten() {
        if !POINTS.contains(&name.as_str()) {
            return Err(format!("no point is called {name}: they are {}", POINTS.join(", ")));
        }
        let v: Vec<f64> = v.as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        if !(2..=3).contains(&v.len()) {
            return Err(format!("{name} should be [x, y] or [x, y, depth]"));
        }
        points.insert(name.clone(), v);
    }
    let like = match a.whole("like") {
        Some(f) => Some(work.doc.clips[at].pictures.iter().find(|p| p.f == f).and_then(|p| p.fit).ok_or_else(|| format!("the picture on frame {f} isn't posed yet"))?),
        None => None,
    };
    let (floor, top) = (a.number("floor"), a.number("top"));
    if top.is_some() && floor.zip(top).is_none_or(|(f, t)| f <= t) {
        return Err("\"top\" needs \"floor\" too, further down in the picture".into());
    }
    let view = a.number("view").or(known.as_ref().map(|p| p.view)).unwrap_or(0.0);
    let o = Solve {
        view,
        facing: a.number("facing"),
        scale: floor.zip(top).map(|(f, t)| (f - t) / work.rig.height).or(like.map(|l| l.scale)),
        floor: floor.map(|f| f + work.rig.floor * like.map_or(0.0, |l| l.scale)).or(like.map(|l| l.y)),
        centre: like.map(|l| l.x).or(canvas.map(|c| c.0 / 2.0)),
    };
    let mut pose = work.pose(&work.doc.clips[at], frame as f64);
    let solved = solve(&work.scene, &work.rig, &mut pose, &points, &hand_points, &o)?;
    let fingers = |i: usize| work.rig.human.iter().any(|((s, p), k)| *k == i && matches!(p, Part::Finger(..)) && hand_points[(*s == Side::Right) as usize].is_empty());
    let hips = work.rig.hips();
    let mut changes: Vec<(usize, Channel)> = work.rig.human.values().filter(|i| !fingers(**i)).map(|i| (*i, Channel::Q)).collect();
    changes.extend(hips.map(|h| (h, Channel::P)));
    write(work, at, frame, &pose, &changes, None);
    if let Some(k) = on {
        let p = &mut work.doc.clips[at].pictures[k];
        (p.view, p.points, p.fit) = (view, points, Some(solved.fit));
    }
    let cm = |px: f64| (px / solved.fit.scale / work.rig.metre * 1000.0).round() / 10.0;
    let off: Map<String, Value> = solved.off.iter().map(|(n, px)| (n.to_string(), cm(*px))).filter(|(_, c)| *c >= 2.0).map(|(n, c)| (n, json!(c))).collect();
    let mut out = json!({ "frame": frame, "facing": solved.facing.round(), "pixels_a_metre": (solved.fit.scale * work.rig.metre).round(), "floor_at_pixel": (solved.fit.y - work.rig.floor * solved.fit.scale).round() });
    if off.is_empty() {
        out["fits"] = json!("every point is within 2 cm");
    } else {
        out["centimetres_off"] = Value::Object(off);
    }
    if !solved.notes.is_empty() {
        out["notes"] = json!(solved.notes);
    }
    Ok(out)
}

fn change_file(work: &mut Work, _: &mut Cursor, a: &Args) -> Result<Value, String> {
    if let Some(m) = a.text("model") {
        let mut doc = work.doc.clone();
        doc.model = in_project(&work.project, &find_file(&work.project, m)?)?;
        let next = Work::with(&work.project.clone(), doc)?;
        let missing: Vec<String> = work.doc.clips.iter().flat_map(|c| c.tracks.keys()).filter(|id| next.rig.rest_value(id).is_none()).map(|id| id.node.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        if !missing.is_empty() {
            return Err(format!("that model has no {}: make a new animation file for it, and import this one's GLB there", missing.into_iter().take(6).collect::<Vec<_>>().join(", ")));
        }
        *work = next;
    }
    if let Some(o) = a.text("out") {
        work.doc.out = match o {
            "none" => None,
            o if !o.ends_with(".glb") || o.starts_with('/') || o.split('/').any(|p| p == "..") => return Err("\"out\" is a .glb in the game, like assets/animations/hero.glb".into()),
            o => Some(o.into()),
        };
    }
    Ok(json!({ "model": work.doc.model, "out": work.doc.out }))
}
