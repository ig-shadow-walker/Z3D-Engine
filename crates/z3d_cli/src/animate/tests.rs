//! Tests on a small person made here: 51 bones with crooked axes, one skin, one mesh and a face shape.
//! The tests of the skin's weights dress it: see [`dressed`].

use glam::{DMat4, DQuat, DVec3, EulerRot};
use serde_json::{Value, json};

use super::clip::Channel;
use super::doc::{Doc, Store};
use super::ops::{Cursor, OPS, run};
use super::pose::Pose;
use super::scene::{Scene, join_glb, split_glb};
use super::work::Work;
use super::{check, look, points, retarget, write};

/// Where each joint is, `scale` big, facing +Z. `crooked` turns the bones' own axes.
fn person(prefix: &str, scale: f64, crooked: bool) -> Vec<u8> {
    figure(prefix, scale, crooked, 0.0)
}

/// Where a place on an arm held straight out is when the arms hang by so many degrees.
fn hung(p: DVec3, degrees: f64) -> DVec3 {
    let s = p.x.signum();
    let shoulder = DVec3::new(0.18 * s, 1.45, 0.0);
    shoulder + DQuat::from_rotation_z(-s * degrees.to_radians()) * (p - shoulder)
}

fn figure(prefix: &str, scale: f64, crooked: bool, hang: f64) -> Vec<u8> {
    let mut bones: Vec<(String, Option<usize>, DVec3)> = vec![
        ("Hips".into(), None, DVec3::new(0.0, 1.0, 0.0)),
        ("Spine".into(), Some(0), DVec3::new(0.0, 1.1, 0.0)),
        ("Spine1".into(), Some(1), DVec3::new(0.0, 1.25, 0.0)),
        ("Neck".into(), Some(2), DVec3::new(0.0, 1.5, 0.0)),
        ("Head".into(), Some(3), DVec3::new(0.0, 1.6, 0.0)),
    ];
    for (side, s) in [("Left", 1.0), ("Right", -1.0)] {
        let mut add = |name: String, up: Option<usize>, x: f64, y: f64, z: f64| {
            bones.push((name, up, DVec3::new(x * s, y, z)));
            Some(bones.len() - 1)
        };
        let collar = add(format!("{side}Shoulder"), Some(2), 0.05, 1.45, 0.0);
        let arm = add(format!("{side}Arm"), collar, 0.18, 1.45, 0.0);
        let fore = add(format!("{side}ForeArm"), arm, 0.46, 1.45, -0.01);
        let hand = add(format!("{side}Hand"), fore, 0.72, 1.45, 0.0);
        for (f, (finger, z)) in [("Thumb", 0.04), ("Index", 0.03), ("Middle", 0.01), ("Ring", -0.01), ("Pinky", -0.03)].into_iter().enumerate() {
            let mut up = hand;
            for k in 0..3 {
                let far = if f == 0 { 0.03 } else { 0.09 } + k as f64 * 0.03;
                up = add(format!("{side}Hand{finger}{}", k + 1), up, 0.72 + far, 1.45, if f == 0 { z + k as f64 * 0.015 } else { z });
            }
        }
        let leg = add(format!("{side}UpLeg"), Some(0), 0.1, 0.95, 0.0);
        let shin = add(format!("{side}Leg"), leg, 0.1, 0.52, 0.01);
        let foot = add(format!("{side}Foot"), shin, 0.1, 0.09, 0.0);
        add(format!("{side}ToeBase"), foot, 0.1, 0.02, 0.12);
    }
    for b in bones.iter_mut().filter(|b| b.0.contains("Arm") || b.0.contains("Hand")) {
        b.2 = hung(b.2, hang);
    }
    let world: Vec<DMat4> = bones
        .iter()
        .enumerate()
        .map(|(i, (_, _, p))| {
            let k = i as f64;
            let q = if crooked { DQuat::from_euler(EulerRot::YXZ, k * 0.7, (k * 0.4).sin(), k * 1.3) } else { DQuat::IDENTITY };
            DMat4::from_rotation_translation(q, *p * scale)
        })
        .collect();
    let mut nodes: Vec<Value> = Vec::new();
    for (i, (name, up, _)) in bones.iter().enumerate() {
        let (_, q, p) = (up.map_or(DMat4::IDENTITY, |u| world[u].inverse()) * world[i]).to_scale_rotation_translation();
        let children: Vec<usize> = (0..bones.len()).filter(|c| bones[*c].1 == Some(i)).collect();
        let mut n = json!({ "name": format!("{prefix}{name}"), "translation": p.to_array(), "rotation": q.to_array() });
        if !children.is_empty() {
            n["children"] = json!(children);
        }
        nodes.push(n);
    }
    nodes.push(json!({ "name": "Body", "mesh": 0, "skin": 0 }));
    // A box round every joint, held by it alone; the head's is a real size.
    let (mut place, mut joint, mut weight, mut index, mut smile) = (Vec::<f32>::new(), Vec::<u8>::new(), Vec::<f32>::new(), Vec::<u16>::new(), Vec::<f32>::new());
    for (i, (name, _, p)) in bones.iter().enumerate() {
        let (r, up) = match name.as_str() {
            "Head" => (0.09, 0.1),
            n if n.contains("Foot") || n.contains("Toe") => (0.02, 0.0),
            _ => (0.03, 0.0),
        };
        let start = (place.len() / 3) as u16;
        for c in 0..8 {
            let v = (*p + DVec3::new(if c & 1 == 0 { -r } else { r }, up + if c & 2 == 0 { -r } else { r }, if c & 4 == 0 { -r } else { r })) * scale;
            place.extend(v.to_array().map(|x| x as f32));
            smile.extend([0.0, if name == "Head" { 0.01 } else { 0.0 }, 0.0]);
            joint.extend([i as u8, 0, 0, 0]);
            weight.extend([1.0, 0.0, 0.0, 0.0]);
        }
        for t in [[0, 1, 2], [1, 3, 2], [4, 6, 5], [5, 6, 7], [0, 4, 1], [1, 4, 5], [2, 3, 6], [3, 7, 6], [0, 2, 4], [2, 6, 4], [1, 5, 3], [3, 5, 7]] {
            index.extend(t.map(|k| start + k));
        }
    }
    let count = place.len() / 3;
    let edge = |pick: fn(f32, f32) -> f32, from: f32| [0, 1, 2].map(|c| place.iter().skip(c).step_by(3).copied().fold(from, pick));
    let (low, high) = (edge(f32::min, f32::INFINITY), edge(f32::max, f32::NEG_INFINITY));
    let inverse: Vec<f32> = world.iter().flat_map(|m| m.inverse().to_cols_array().map(|v| v as f32)).collect();
    let floats = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    let (mut bin, mut views) = (Vec::new(), Vec::new());
    for part in [floats(&place), joint, floats(&weight), index.iter().flat_map(|x| x.to_le_bytes()).collect(), floats(&inverse), floats(&smile)] {
        bin.resize(usize::next_multiple_of(bin.len(), 4), 0);
        views.push(json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": part.len() }));
        bin.extend(part);
    }
    let json = json!({
        "asset": { "version": "2.0" }, "scene": 0, "scenes": [{ "nodes": [0, bones.len()] }], "nodes": nodes,
        "skins": [{ "joints": (0..bones.len()).collect::<Vec<_>>(), "inverseBindMatrices": 4 }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2 }, "indices": 3, "targets": [{ "POSITION": 5 }] }], "extras": { "targetNames": ["smile"] } }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": count, "type": "VEC3", "min": low, "max": high },
            { "bufferView": 1, "componentType": 5121, "count": count, "type": "VEC4" },
            { "bufferView": 2, "componentType": 5126, "count": count, "type": "VEC4" },
            { "bufferView": 3, "componentType": 5123, "count": index.len(), "type": "SCALAR" },
            { "bufferView": 4, "componentType": 5126, "count": bones.len(), "type": "MAT4" },
            { "bufferView": 5, "componentType": 5126, "count": count, "type": "VEC3", "min": [0.0, 0.0, 0.0], "max": [0.0, 0.01, 0.0] },
        ],
        "bufferViews": views, "buffers": [{ "byteLength": bin.len() }],
    });
    join_glb(&json, bin)
}

struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("z3d-animate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets/models")).unwrap();
        std::fs::write(dir.join("assets/models/hero.glb"), person("mixamorig:", 1.0, true)).unwrap();
        Folder(dir)
    }

    fn work(&self) -> Work {
        Work::with(&self.0, Doc { model: "assets/models/hero.glb".into(), ..Doc::default() }).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn go(work: &mut Work, ops: Value) -> Vec<Value> {
    run(work, &mut Cursor::default(), ops.as_array().unwrap()).unwrap()
}

/// Where a bone is on a frame of the first clip, the way people say it.
fn at(work: &Work, bone: &str, frame: i32) -> [f64; 3] {
    let i = work.bone(bone).unwrap();
    work.rig.from_scene(work.pose(&work.doc.clips[0], frame as f64).at(i))
}

fn near(a: [f64; 3], b: [f64; 3], by: f64) {
    assert!((0..3).all(|k| (a[k] - b[k]).abs() <= by), "{a:?} should be {b:?}");
}

#[test]
fn a_person_is_read() {
    let f = Folder::new("read");
    let w = f.work();
    assert_eq!(w.limbs.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["left-hand", "right-hand", "left-foot", "right-foot"]);
    assert_eq!((w.rig.left, w.rig.forward), (DVec3::X, DVec3::Z));
    assert_eq!(w.bone("chest").unwrap(), w.bone("mixamorig:Spine1").unwrap());
    assert_eq!(w.bone("left upper arm").unwrap(), w.bone("LeftArm").unwrap());
    assert!(w.bone("Lft").unwrap_err().contains("no bone"));
}

#[test]
fn hands_reach_and_pinned_feet_stay() {
    let f = Folder::new("reach");
    let mut w = f.work();
    go(&mut w, json!([
        { "op": "new-clip", "name": "A", "length": 20, "loop": false },
        { "op": "pin", "limb": "left-foot" }, { "op": "pin", "limb": "right-foot" },
        { "op": "reach", "frame": 0, "limb": "right-hand", "to": [-0.2, 1.3, 0.4], "bend": [0, -1, 0] },
        { "op": "move", "frame": 10, "by": [0, -0.25, 0.05], "from": "rest" },
        { "op": "turn", "frame": 10, "bones": { "chest": { "pitch": 30 }, "hips": { "yaw": 20 } } },
    ]));
    near(at(&w, "right hand", 0), [-0.2, 1.3, 0.4], 1e-3);
    assert!(at(&w, "right lower arm", 0)[1] < 1.3, "the elbow points down");
    for frame in 0..=20 {
        near(at(&w, "left foot", frame), [0.1, 0.09, 0.0], 1e-4);
    }
    near(at(&w, "hips", 10), [0.0, 0.75, 0.05], 1e-4);
    // Bending forward takes the head forward, whatever way the bones' own axes lie.
    assert!(at(&w, "head", 10)[2] > at(&w, "hips", 10)[2] + 0.1);
    let checked = check::check(&w.rig, &w.doc.clips[0], &w.limbs);
    assert_eq!(checked["ok"], json!(true), "{checked}");
}

#[test]
fn turns_go_the_way_they_say() {
    let f = Folder::new("turns");
    let mut w = f.work();
    go(&mut w, json!([{ "op": "new-clip", "name": "A" }, { "op": "turn", "bones": { "hips": { "yaw": 90 } } }]));
    // Its left hand is now behind it, its right in front: it turned to its own left.
    assert!(at(&w, "left hand", 0)[2] < -0.6 && at(&w, "right hand", 0)[2] > 0.6);
    go(&mut w, json!([{ "op": "turn", "bones": { "hips": { "roll": 20 } } }]));
    assert!(at(&w, "head", 0)[0] > 0.1, "roll tilts to its left");
}

#[test]
fn a_flipped_pose_is_a_mirror_image() {
    let f = Folder::new("flip");
    let mut w = f.work();
    go(&mut w, json!([
        { "op": "new-clip", "name": "A", "length": 20 },
        { "op": "turn", "bones": { "hips": { "yaw": 20 }, "chest": { "roll": 15, "yaw": -30 } } },
        { "op": "reach", "limb": "left-hand", "to": [0.3, 1.2, 0.4] },
        { "op": "reach", "limb": "right-foot", "to": [-0.2, 0.3, 0.3] },
        { "op": "pose", "action": "copy-flipped", "to": [10] },
    ]));
    for (a, b) in [("left hand", "right hand"), ("right foot", "left foot"), ("head", "head"), ("left lower arm", "right lower arm")] {
        let p = at(&w, a, 0);
        near(at(&w, b, 10), [-p[0], p[1], p[2]], 1e-3);
    }
}

#[test]
fn fingers_close_towards_the_palm() {
    let f = Folder::new("fingers");
    let mut w = f.work();
    go(&mut w, json!([{ "op": "new-clip", "name": "A" }, { "op": "hand", "side": "both", "shape": "fist" }]));
    for side in ["left", "right"] {
        // The palms face down in this resting pose.
        assert!(at(&w, &format!("{side} middle3"), 0)[1] < 1.42, "{:?}", at(&w, &format!("{side} middle3"), 0));
    }
    let told = go(&mut w, json!([{ "op": "hand", "side": "left", "point": [0, 0, 1], "palm": [0, 1, 0] }]));
    assert_eq!(told[0]["left"]["index"]["bend"][0], json!(1.0));
    let (hand, finger) = (at(&w, "left hand", 0), at(&w, "left middle1", 0));
    assert!(finger[2] - hand[2] > 0.08, "the fingers point forward");
}

#[test]
fn a_batch_is_all_or_nothing() {
    let f = Folder::new("batch");
    let mut w = f.work();
    let e = run(&mut w, &mut Cursor::default(), &[json!({ "op": "new-clip", "name": "A" }), json!({ "op": "reach", "limb": "left-hand", "tu": [0, 0, 0] })]).unwrap_err();
    assert!(e.contains("operation 2") && e.contains("\"tu\"") && e.contains("bend"), "{e}");
    assert!(w.doc.clips.is_empty());
    // Every example is a good operation: known, with the right fields.
    for o in OPS {
        let example: Value = serde_json::from_str(o.example).unwrap();
        assert_eq!(example["op"], json!(o.name));
        if let Err(e) = run(&mut f.work(), &mut Cursor::default(), &[example]) {
            assert!(!e.contains("doesn't take") && !e.contains("should be") && !e.contains("it needs"), "{e}");
        }
    }
}

#[test]
fn the_file_reads_back_and_undo_returns() {
    let f = Folder::new("undo");
    let mut w = f.work();
    let store = Store::new(&f.0, "hero");
    let mut c = Cursor::default();
    super::change(&{ store.save(&w.doc, "New", "agent", None, None).unwrap(); Store::new(&f.0, "hero") }, &mut w, &mut c, &[json!({ "op": "new-clip", "name": "A", "length": 10 })], "agent").unwrap();
    super::change(&store, &mut w, &mut c, &[json!({ "op": "reach", "limb": "left-hand", "to": [0.3, 1, 0.3] }), json!({ "op": "prop", "name": "Sword", "grip": true }), json!({ "op": "pin", "limb": "left-foot", "to": 5, "ease": 2 }), json!({ "op": "keys", "action": "ease", "ease": "out" })], "person").unwrap();
    let back = store.load().unwrap();
    assert_eq!(Doc::read(&back.write()).unwrap(), back);
    assert_eq!(serde_json::from_str::<Value>(&back.write()).unwrap(), back.json());
    assert_eq!(store.undo(1).unwrap(), ["reach left-hand and 3 more"]);
    assert!(store.load().unwrap().props.is_empty());
    store.undo(-1).unwrap();
    assert_eq!(store.load().unwrap(), back);
    // A change made by hand in a text editor is a step of its own, and isn't lost.
    let edited = std::fs::read_to_string(&store.path).unwrap().replace("\"A\"", "\"B\"");
    std::fs::write(&store.path, &edited).unwrap();
    super::change(&store, &mut w, &mut c, &[json!({ "op": "clip", "name": "B", "loop": false })], "agent").unwrap();
    store.undo(1).unwrap();
    assert_eq!(std::fs::read_to_string(&store.path).unwrap(), edited);
    store.undo(1).unwrap();
    assert_eq!(store.load().unwrap(), back);
}

#[test]
fn two_editors_at_once_lose_nothing() {
    let f = Folder::new("both");
    f.work();
    Store::new(&f.0, "hero").save(&f.work().doc, "New", "agent", None, None).unwrap();
    std::thread::scope(|s| {
        for who in ["agent", "person"] {
            let dir = f.0.clone();
            s.spawn(move || {
                let store = Store::new(&dir, "hero");
                let mut w = Work::open(&dir, &store).unwrap();
                for k in 0..8 {
                    super::change(&store, &mut w, &mut Cursor::default(), &[json!({ "op": "new-clip", "name": format!("{who}{k}") })], who).unwrap();
                }
            });
        }
    });
    assert_eq!(Store::new(&f.0, "hero").load().unwrap().clips.len(), 16);
    assert_eq!(Store::new(&f.0, "hero").history().steps.len(), 17);
}

fn busy(w: &mut Work) {
    go(w, json!([
        { "op": "new-clip", "name": "A", "length": 24, "loop": false },
        { "op": "pin", "limb": "left-foot", "to": 12 },
        { "op": "move", "frame": 8, "by": [0, -0.2, 0.1] },
        { "op": "turn", "frame": 12, "bones": { "hips": { "yaw": 40 }, "chest": { "pitch": 20, "yaw": 30 }, "head": { "roll": 10 } } },
        { "op": "reach", "frame": 16, "limb": "right-hand", "to": [-0.1, 1.5, 0.4] },
        { "op": "reach", "frame": 24, "limb": "left-foot", "to": [0.2, 0.5, 0.4] },
        { "op": "face", "frame": 10, "shapes": { "smile": 1 } },
    ]));
}

#[test]
fn the_written_glb_plays_the_same() {
    let f = Folder::new("write");
    let mut w = f.work();
    busy(&mut w);
    go(&mut w, json!([{ "op": "prop", "name": "Sword" }, { "op": "prop-move", "prop": "Sword", "bone": "none", "from": 12 }]));
    let clip = w.doc.clips[0].clone();
    let held: Vec<_> = w.doc.props.iter().map(|p| (p.clone(), super::props::Thing::new(w.prop_scene(p).unwrap(), false))).collect();
    let motion = write::motion_glb(&w.rig, &w.scene, std::slice::from_ref(&clip), &w.limbs);
    let model = write::model_glb(&w.rig, &w.scene, std::slice::from_ref(&clip), &w.limbs, &held).unwrap();
    for bytes in [&motion, &model] {
        let scene = Scene::from_glb(bytes).unwrap();
        let rig = super::rig::Rig::build(&scene).unwrap();
        let takes = scene.takes();
        assert_eq!((takes.len(), takes[0].name.as_str()), (1, "A"));
        let back = retarget::import_take(&rig, &takes[0]);
        assert_eq!((back.fps, back.length), (30, 24));
        for frame in 0..=24 {
            let (a, b) = (w.pose(&clip, frame as f64), Pose::of(&rig, &back, frame as f64, &[]).0);
            for name in ["mixamorig:LeftFoot", "mixamorig:RightHand", "mixamorig:Head", "mixamorig:LeftHandIndex3"] {
                let off = a.at(w.rig.by_key[name]).distance(b.at(rig.by_key[name]));
                assert!(off < 1e-4, "{name} is {off} off on frame {frame}");
            }
            assert!((a.shapes[0] - b.shapes[rig.shapes.iter().position(|s| s.name == "smile").unwrap()]).abs() < 1e-5);
        }
    }
    // The sword is in the model, on the hand, and gone from frame 12.
    let scene = Scene::from_glb(&model).unwrap();
    let sword = scene.nodes.iter().position(|n| n.name == "Sword").unwrap();
    assert_eq!(scene.nodes[scene.nodes[sword].parent.unwrap()].name, "mixamorig:RightHand");
    let takes = scene.takes();
    let size = takes[0].channels.iter().find(|c| c.node == sword && c.path == "scale").unwrap();
    assert!(size.at(0.2)[0] > 0.99 && size.at(0.6)[0] < 0.001);
}

#[test]
fn motion_moves_to_another_skeleton() {
    let f = Folder::new("retarget");
    let mut w = f.work();
    busy(&mut w);
    std::fs::write(f.0.join("motion.glb"), write::motion_glb(&w.rig, &w.scene, &w.doc.clips, &w.limbs)).unwrap();
    // The same person, in centimetres, with other names and straight axes.
    std::fs::write(f.0.join("assets/models/other.glb"), person("Bip_", 100.0, false)).unwrap();
    let mut o = Work::with(&f.0, Doc { model: "assets/models/other.glb".into(), ..Doc::default() }).unwrap();
    assert_eq!(o.rig.metre, 100.0);
    let told = go(&mut o, json!([{ "op": "import", "files": ["motion.glb"] }]));
    assert_eq!(told[0]["added"][0]["clip"], json!("motion"));
    for frame in [0, 6, 12, 18, 24] {
        for bone in ["left hand", "right hand", "left foot", "right foot", "head", "hips"] {
            near(at(&o, bone, frame), at(&w, bone, frame), 0.02);
        }
    }
}

#[test]
fn a_pose_comes_back_from_its_picture() {
    let f = Folder::new("picture");
    let mut w = f.work();
    go(&mut w, json!([
        { "op": "new-clip", "name": "A" },
        { "op": "reach", "limb": "left-hand", "to": [0.55, 1.75, 0.02] },
        { "op": "reach", "limb": "right-hand", "to": [-0.45, 1.1, 0.0], "bend": [-1, 0, 0] },
        { "op": "reach", "limb": "right-foot", "to": [-0.35, 0.09, 0.0], "bend": [-0.3, 0, 1] },
    ]));
    let pose = w.pose(&w.doc.clips[0], 0.0);
    let fit = super::clip::Fit { view: 0.0, scale: 300.0, x: 256.0, y: 600.0 };
    let marks: serde_json::Map<String, Value> = points::body_marks(&w.scene, &w.rig, &pose).into_iter().map(|(n, p)| (n, json!(points::project(&w.rig, &fit, p)))).collect();
    assert_eq!(marks.len(), 18);
    let told = go(&mut w, json!([{ "op": "pose-from", "frame": 20, "points": marks }]));
    assert_eq!(told[0]["facing"], json!(0.0));
    for bone in ["left hand", "right hand", "left foot", "right foot", "left lower arm"] {
        let (a, b) = (at(&w, bone, 0), at(&w, bone, 20));
        assert!((a[1] - b[1]).abs() < 0.04 && ((a[0] - b[0]) - (at(&w, "hips", 0)[0] - at(&w, "hips", 20)[0])).abs() < 0.04, "{bone}: {b:?} should be {a:?}");
    }
}

#[test]
fn the_picture_shows_the_character() {
    let f = Folder::new("look");
    let mut w = f.work();
    busy(&mut w);
    go(&mut w, json!([{ "op": "prop", "name": "Sword" }]));
    let o = look::Look { frames: vec![0, 12, 24], views: vec![look::View::Round(0.0), look::View::Top], width: 120, height: 150, bones: true, trail: Some("Sword".into()), near: None, follow: None, about: None, colors: None, stances: vec![] };
    let (img, _) = look::sheet(&w, &w.doc.clips[0], &o).unwrap();
    assert_eq!(img.dimensions(), (3 * 123 + 3, 2 * 153 + 3));
    // Every picture on the sheet has its left side in blue, its right in red, and the sword's way.
    for (x, y) in [(0, 0), (2, 0), (1, 1)] {
        let has = |f: fn(&[u8; 3]) -> bool| (0..120 * 150).filter(|k| f(&img.get_pixel(3 + x * 123 + k % 120, 3 + y * 153 + k / 120).0)).count();
        assert!(has(|p| p[2] > 200 && p[0] < 90) > 20 && has(|p| p[0] > 200 && p[1] < 90 && p[2] < 90) > 20 && has(|p| p[2] > 180 && p[1] < 90 && p[0] > 120) > 20);
    }
}

#[test]
fn spreading_a_change_keeps_recorded_motion() {
    let f = Folder::new("spread");
    let mut w = f.work();
    busy(&mut w);
    // Recorded motion: a key on every frame.
    let motion = write::motion_glb(&w.rig, &w.scene, &w.doc.clips, &w.limbs);
    let scene = Scene::from_glb(&motion).unwrap();
    let rig = super::rig::Rig::build(&scene).unwrap();
    w.doc.clips = vec![retarget::import_take(&rig, &scene.takes()[0])];
    let before: Vec<[f64; 3]> = (0..=24).map(|k| at(&w, "head", k)).collect();
    go(&mut w, json!([{ "op": "turn", "frame": 12, "add": true, "bones": { "chest": { "pitch": 25 } }, "over": [10, 14], "fade": 4 }]));
    let moved = |k: i32| { let (a, b) = (before[k as usize], at(&w, "head", k)); (0..3).map(|c| (a[c] - b[c]).abs()).sum::<f64>() };
    assert!(moved(12) > 0.05 && moved(10) > 0.05 && moved(14) > 0.05 && moved(8) > 0.005);
    assert!(moved(5) < 1e-4 && moved(20) < 1e-4, "{} {}", moved(5), moved(20));
    assert_eq!(w.doc.clips[0].tracks.iter().find(|(id, _)| id.channel == Channel::Q).unwrap().1.len(), 25);
}

/// The answer to one request to the window's server: its status and its body.
fn request(port: u16, head: &str, body: &str) -> (String, String) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(s, "{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut bytes = Vec::new();
    s.read_to_end(&mut bytes).unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let (top, body) = text.split_once("\r\n\r\n").unwrap();
    (top.split_whitespace().nth(1).unwrap().to_string(), body.to_string())
}

#[test]
fn the_window_answers_only_its_own_page_and_shares_the_file() {
    let f = Folder::new("window");
    let dir = f.0.clone();
    std::thread::spawn(move || super::window::serve(&dir));
    let note = f.0.join(".z3d/animate/window.json");
    let v: Value = (0..200)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            serde_json::from_slice(&std::fs::read(&note).ok()?).ok()
        })
        .expect("the server starts");
    let (port, key) = (v["port"].as_u64().unwrap() as u16, v["key"].as_str().unwrap());
    let own = format!("Host: 127.0.0.1:{port}");
    let get = |path: &str, headers: &str| request(port, &format!("GET {path} HTTP/1.1\r\n{headers}"), "").0;
    // Every file the page is made of is inside z3d.
    for file in ["", "style.css", "app.js", "core.js", "view.js", "timeline.js", "weights.js", "panels.js", "three.js", "licences.txt"] {
        assert_eq!(get(&format!("/{key}/{file}"), &own), "200", "{file}");
    }
    // Without the secret, from another site's page, or through another name: nothing.
    assert_eq!(get("/", &own), "404");
    assert_eq!(get("/wrong/api/files", &own), "404");
    assert_eq!(get(&format!("/{key}/api/files"), &format!("{own}\r\nOrigin: https://example.com")), "404");
    assert_eq!(get(&format!("/{key}/api/files"), "Host: example.com"), "404");

    let post = |path: &str, body: Value| {
        let (status, text) = request(port, &format!("POST /{key}/api/{path} HTTP/1.1\r\n{own}\r\nOrigin: http://127.0.0.1:{port}"), &body.to_string());
        (status, serde_json::from_str::<Value>(&text).unwrap_or_default())
    };
    assert_eq!(post("new", json!({ "name": "../out", "model": "models/hero.glb" })).0, "400");
    assert_eq!(post("new", json!({ "name": "hero", "model": "models/hero.glb" })).0, "200");
    let made = post("do?file=hero", json!([{ "op": "new-clip", "name": "Wave" }, { "op": "turn", "frame": 4, "bones": { "head": { "yaw": 20 } } }])).1;
    assert_eq!((made["clip"].as_str(), made["frame"].as_i64()), (Some("Wave"), Some(4)), "{made}");
    // A preview keeps nothing.
    let store = Store::new(&f.0, "hero");
    let before = store.text().unwrap();
    assert_eq!(post("preview?file=hero&clip=Wave&frame=4", json!([{ "op": "turn", "bones": { "head": { "yaw": 60 } } }])).0, "200");
    assert_eq!(store.text().unwrap(), before);
    // An agent's change from outside is there on the next request, and can be undone from the window.
    let mut w = Work::open(&f.0, &store).unwrap();
    super::change(&store, &mut w, &mut Cursor::default(), &[json!({ "op": "clip", "name": "Wave", "rename": "Hello" })], "agent").unwrap();
    let (_, text) = request(port, &format!("GET /{key}/api/state?file=hero HTTP/1.1\r\n{own}"), "");
    assert!(text.contains("Hello") && !super::window::close(&f.0.join("nowhere")));
    assert_eq!(post("undo?file=hero&steps=1", json!(null)).1["state"]["clips"][0]["name"], "Wave");
    assert!(f.0.join("assets/animations/hero.glb").is_file());
    // The brush shows what it does and keeps nothing until the stroke comes as an operation.
    let model = || std::fs::read(f.0.join("assets/models/hero.glb")).unwrap();
    let (clean, stroke) = (model(), json!({ "op": "weights-paint", "bone": "chest", "dabs": [[0.03, 1.53, 0.03]], "radius": 0.1, "strength": 0.5 }));
    assert_eq!(post("brush?file=hero", stroke.clone()).0, "200");
    assert_eq!(model(), clean);
    for path in ["skin", "weights", "stance?name=squat"] {
        assert_eq!(get(&format!("/{key}/api/{path}{}file=hero", if path.contains('?') { "&" } else { "?" }), &own), "200", "{path}");
    }
    assert_eq!(post("do?file=hero", json!([stroke])).0, "200");
    assert_ne!(model(), clean);
    // What it wrote isn't offered as a character.
    let (_, text) = request(port, &format!("GET /{key}/api/files HTTP/1.1\r\n{own}"), "");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["models"], json!(["assets/models/hero.glb"]));
}

/// What to get wrong in the clothes of [`dressed`]: bones and shares for a point of a part, from the good ones.
type Slip = fn(part: &str, at: DVec3, good: Vec<(usize, f64)>) -> Vec<(usize, f64)>;

const FINE: Slip = |_, _, good| good;
/// The front of the coat's left half goes with the left hand.
const HAND: Slip = |part, at, good| if part == "Coat" && at.x > 0.08 && at.z > 0.0 { vec![(0, 0.4), (8, 0.6)] } else { good };
/// The left sleeve stays with the chest.
const SLEEVE: Slip = |part, at, good| if part == "Sleeves" && at.x > 0.0 { vec![(2, 1.0)] } else { good };

/// The person with a body, sleeves and a coat of tubes instead of boxes.
fn dressed(slip: Slip) -> Vec<u8> {
    clothed(slip, 0.0, false)
}

/// The same with the arms hanging by so many degrees, or all of it one mesh.
fn clothed(slip: Slip, hang: f64, one_mesh: bool) -> Vec<u8> {
    let (mut json, mut bin) = split_glb(&figure("mixamorig:", 1.0, true, hang)).unwrap();
    // Where a tube runs, how wide it is, and the joints along it with where each takes over.
    type Tube = (DVec3, DVec3, f64, Vec<(usize, f64)>);
    let mut parts: Vec<(&str, Vec<Tube>)> = vec![
        ("Body", vec![(DVec3::new(0.0, 0.97, 0.0), DVec3::new(0.0, 1.75, 0.0), 0.1, vec![(0, 0.0), (1, 0.17), (2, 0.36), (3, 0.68), (4, 0.81)])]),
        ("Sleeves", vec![]),
        ("Coat", vec![(DVec3::new(0.0, 1.12, 0.0), DVec3::new(0.0, 0.72, 0.0), 0.21, vec![(0, 0.0)])]),
    ];
    for (s, first) in [(1.0, 5), (-1.0, 28)] {
        let arm = |x: f64| hung(DVec3::new(x * s, 1.45, 0.0), hang);
        let (a, b) = (arm(0.12), arm(0.78));
        parts[0].1.push((a, b, 0.045, vec![(first, 0.0), (first + 1, 0.09), (first + 2, 0.515), (first + 3, 0.91)]));
        parts[0].1.push((DVec3::new(0.1 * s, 0.93, 0.0), DVec3::new(0.1 * s, 0.03, 0.0), 0.06, vec![(first + 19, 0.0), (first + 20, 0.455), (first + 21, 0.933)]));
        parts[1].1.push((arm(0.24), arm(0.66), 0.075, vec![(first + 1, 0.0), (first + 2, 0.52)]));
    }
    let mut put = |json: &mut Value, bytes: Vec<u8>, mut about: Value| {
        bin.resize(usize::next_multiple_of(bin.len(), 4), 0);
        let views = json["bufferViews"].as_array_mut().unwrap();
        views.push(json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len() }));
        about["bufferView"] = json!(views.len() - 1);
        bin.extend(bytes);
        let list = json["accessors"].as_array_mut().unwrap();
        list.push(about);
        list.len() - 1
    };
    let (rings, round) = (24, 20);
    let mut meshes: Vec<(&str, Vec<(&str, Tube)>)> = parts.into_iter().map(|(name, tubes)| (name, tubes.into_iter().map(|t| (name, t)).collect())).collect();
    if one_mesh {
        meshes = vec![("Body", meshes.into_iter().flat_map(|m| m.1).collect())];
    }
    for (n, (name, tubes)) in meshes.into_iter().enumerate() {
        let (mut place, mut joint, mut weight, mut index) = (Vec::<f32>::new(), Vec::<u8>::new(), Vec::<f32>::new(), Vec::<u16>::new());
        for (part, (a, b, wide, along)) in tubes {
            let start = (place.len() / 3) as u16;
            let way = (b - a).normalize();
            let side = way.cross(DVec3::Z).normalize();
            for r in 0..=rings {
                let t = r as f64 / rings as f64;
                // Two joints share the skin a little before and after where one hands over to the next.
                let next = along.iter().position(|j| j.1 > t + 0.06).unwrap_or(along.len());
                let (one, share) = (next - 1, ((t + 0.06 - along[next - 1].1) / 0.12).clamp(0.0, 1.0));
                let good = if one == 0 || share >= 1.0 { vec![(along[one].0, 1.0)] } else { vec![(along[one - 1].0, 1.0 - share), (along[one].0, share)] };
                for k in 0..round {
                    let turn = k as f64 / round as f64 * std::f64::consts::TAU;
                    let p = a.lerp(b, t) + (side * turn.cos() + DVec3::Z * turn.sin()) * wide;
                    let held = slip(part, p, good.clone());
                    place.extend(p.to_array().map(|x| x as f32));
                    joint.extend((0..4).map(|i| held.get(i).map_or(0, |h| h.0 as u8)));
                    weight.extend((0..4).map(|i| held.get(i).map_or(0.0, |h| h.1 as f32)));
                    if r < rings {
                        let (here, there) = (start + r as u16 * round as u16, k as u16);
                        let (i, j) = (here + there, here + (there + 1) % round as u16);
                        index.extend([i, j, i + round as u16, j, j + round as u16, i + round as u16]);
                    }
                }
            }
        }
        let count = place.len() / 3;
        let edge = |pick: fn(f32, f32) -> f32, from: f32| [0, 1, 2].map(|c| place.iter().skip(c).step_by(3).copied().fold(from, pick));
        let (low, high) = (edge(f32::min, f32::INFINITY), edge(f32::max, f32::NEG_INFINITY));
        let floats = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let at = [
            put(&mut json, floats(&place), json!({ "componentType": 5126, "count": count, "type": "VEC3", "min": low, "max": high })),
            put(&mut json, joint, json!({ "componentType": 5121, "count": count, "type": "VEC4" })),
            put(&mut json, floats(&weight), json!({ "componentType": 5126, "count": count, "type": "VEC4" })),
            put(&mut json, index.iter().flat_map(|x| x.to_le_bytes()).collect(), json!({ "componentType": 5123, "count": index.len(), "type": "SCALAR" })),
        ];
        let mesh = json!({ "name": name, "primitives": [{ "attributes": { "POSITION": at[0], "JOINTS_0": at[1], "WEIGHTS_0": at[2] }, "indices": at[3] }] });
        if n == 0 {
            json["meshes"][0] = mesh;
        } else {
            json["meshes"].as_array_mut().unwrap().push(mesh);
            let nodes = json["nodes"].as_array_mut().unwrap();
            nodes.push(json!({ "name": name, "mesh": n, "skin": 0 }));
            let last = nodes.len() - 1;
            json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(last));
        }
    }
    json["buffers"][0]["byteLength"] = json!(bin.len());
    join_glb(&json, bin)
}

impl Folder {
    fn dressed(name: &str, slip: Slip) -> Folder {
        let f = Folder::new(name);
        std::fs::write(f.0.join("assets/models/hero.glb"), dressed(slip)).unwrap();
        f
    }
}

/// How much of a part one bone and those under it hold.
fn holds(w: &mut Work, part: &str, bone: &str) -> f32 {
    let b = w.bone(bone).unwrap();
    let skin = w.skin().unwrap();
    let k = skin.part(part).unwrap();
    skin.points_of(k).map(|v| skin.held[v].by(b)).sum()
}

fn refused(w: &mut Work, op: Value) -> String {
    run(w, &mut Cursor::default(), &[op]).unwrap_err()
}

#[test]
fn good_weights_are_left_alone() {
    let f = Folder::dressed("fine", FINE);
    let mut w = f.work();
    let check = w.judge().unwrap();
    assert_eq!(check.bad(), 0, "{:#}", super::weigh::summary(&mut w, &check, 9).unwrap());
    assert!(refused(&mut w, json!({ "op": "weights-fix" })).contains("nothing bad"));
}

#[test]
fn a_coat_that_follows_a_hand_is_found_and_mended() {
    let f = Folder::dressed("hand", HAND);
    let mut w = f.work();
    let check = w.judge().unwrap();
    let hand = w.bone("left hand").unwrap();
    let t = check.find("w1").expect("it's found").clone();
    assert!(t.bad && t.wrong == Some(hand) && w.skin().unwrap().parts[t.part].name == "Coat");
    // By hand: off the hand, and the arm keeps it.
    let arm = holds(&mut w, "Body", "left hand");
    let out = go(&mut w, json!([{ "op": "weights-take-off", "trouble": "w1" }]));
    assert!(out[0]["now"]["score"].as_f64().unwrap() < out[0]["score_before"].as_f64().unwrap() * 0.1, "{}", out[0]);
    assert!(holds(&mut w, "Coat", "left hand") < 0.01 && holds(&mut w, "Body", "left hand") == arm);
    // By itself.
    let mut w = f.work();
    let out = go(&mut w, json!([{ "op": "weights-fix" }]));
    assert_eq!(out[0]["now"]["bad"], json!(0), "{}", out[0]);
    assert!(holds(&mut w, "Body", "left hand") == arm);
    for h in &w.skin().unwrap().held {
        assert!((h.shares.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }
}

#[test]
fn a_sleeve_left_behind_goes_back_to_its_arm() {
    let f = Folder::dressed("sleeve", SLEEVE);
    let mut w = f.work();
    let check = w.judge().unwrap();
    let t = check.troubles.iter().find(|t| t.kind == super::judge::Kind::StaysBehind).expect("it's found").clone();
    assert!(t.bad && w.skin().unwrap().parts[t.part].name == "Sleeves");
    let mut fixed = f.work();
    go(&mut w, json!([{ "op": "weights-follow", "trouble": t.id }]));
    go(&mut fixed, json!([{ "op": "weights-fix" }]));
    for w in [&mut w, &mut fixed] {
        assert_eq!(w.judge().unwrap().bad(), 0);
        assert!(holds(w, "Sleeves", "chest") < 1.0);
        assert!(holds(w, "Sleeves", "left upper arm") > 100.0 && holds(w, "Sleeves", "left lower arm") > 100.0);
    }
}

#[test]
fn a_dressed_body_of_one_mesh_is_mended_from_its_shape() {
    let folder = |name: &str, slip: Slip| {
        let f = Folder::new(name);
        std::fs::write(f.0.join("assets/models/hero.glb"), clothed(slip, 65.0, true)).unwrap();
        f
    };
    // Arms that hang beside the coat are no reason to complain.
    let mut fine = folder("one-fine", FINE).work();
    assert_eq!(fine.judge().unwrap().bad(), 0);
    let f = folder("one", SLEEVE);
    let mut w = f.work();
    assert!(w.judge().unwrap().troubles.iter().any(|t| t.bad && t.kind == super::judge::Kind::StaysBehind));
    // By limb from its shape: the sleeve and the arm in it are the arm's, the coat beside them the trunk's.
    let (arm, spot) = (w.bone("left upper arm").unwrap(), |x: f64, off: f64| (hung(DVec3::new(x, 1.45, 0.0), 65.0) + DVec3::Z * off).as_vec3());
    let limb_at = |w: &mut Work, p: glam::Vec3| {
        let joints = super::joints::Joints::new(&w.rig);
        let skin = w.skin.as_ref().unwrap();
        let v = (0..skin.rest.len()).min_by(|a, b| skin.rest[*a].distance(p).total_cmp(&skin.rest[*b].distance(p))).unwrap();
        (super::limbs::REGIONS[skin.shaped(&joints).unwrap().limb[v] as usize], joints.region(arm).unwrap())
    };
    for p in [spot(0.4, 0.075), spot(0.6, -0.075), spot(0.7, 0.045)] {
        let (is, wanted) = limb_at(&mut w, p);
        assert_eq!(is, wanted, "{p}");
    }
    assert_eq!(limb_at(&mut w, glam::Vec3::new(0.21, 1.0, 0.0)).0, super::joints::Region::Trunk);
    for op in ["weights-fix", "weights-again"] {
        let mut w = f.work();
        let out = go(&mut w, json!([{ "op": op }]));
        assert_eq!(out[0]["now"]["bad"], json!(0), "{op}: {}", out[0]);
        let chest = w.bone("chest").unwrap();
        let skin = w.skin().unwrap();
        for p in [spot(0.4, 0.075), spot(0.6, -0.075)] {
            let v = (0..skin.rest.len()).min_by(|a, b| skin.rest[*a].distance(p).total_cmp(&skin.rest[*b].distance(p))).unwrap();
            assert!(skin.held[v].by(chest) < 0.05, "{op}: the sleeve still goes with the chest at {p}");
        }
    }
}

#[test]
fn a_change_for_the_worse_is_taken_back() {
    let f = Folder::dressed("worse", FINE);
    let mut w = f.work();
    let was = w.skin().unwrap().held.clone();
    let give = json!({ "op": "weights-give", "to": "left hand", "part": "Coat", "side": "left" });
    assert!(refused(&mut w, give.clone()).contains("move worse"));
    assert!(w.skin().unwrap().held == was);
    let mut keep = give;
    keep["keep"] = json!(true);
    go(&mut w, json!([keep]));
    assert!(w.skin().unwrap().held != was && w.judge().unwrap().bad() > 0);
    // What's wrong with an operation is said, with what there is.
    assert!(refused(&mut w, json!({ "op": "weights-take-off", "trouble": "w99" })).contains("no trouble w99"));
    assert!(refused(&mut w, json!({ "op": "weights-smooth", "part": "Hat" })).contains("Sleeves"));
}

#[test]
fn the_mirror_and_the_brush() {
    let f = Folder::dressed("brush", HAND);
    let mut w = f.work();
    go(&mut w, json!([{ "op": "weights-mirror", "from": "right", "part": "Coat" }]));
    assert!(holds(&mut w, "Coat", "left hand") < 0.01 && holds(&mut w, "Coat", "right hand") < 0.01);
    // Painted on the front of the coat, on both sides, with each side's own leg; the back stays.
    go(&mut w, json!([{ "op": "weights-paint", "bone": "left upper leg", "dabs": [[0.13, 0.8, 0.165]], "radius": 0.09, "strength": 1, "mirror": true }]));
    let (left, right) = (holds(&mut w, "Coat", "left upper leg"), holds(&mut w, "Coat", "right upper leg"));
    assert!(left > 1.0 && (left - right).abs() < left * 0.1, "{left} {right}");
    let leg = w.bone("left upper leg").unwrap();
    let skin = w.skin().unwrap();
    let coat = skin.part("Coat").unwrap();
    assert!(skin.points_of(coat).filter(|v| skin.held[*v].by(leg) > 0.0).all(|v| skin.rest[v].distance(glam::Vec3::new(0.13, 0.8, 0.165)) < 0.091));
    go(&mut w, json!([{ "op": "weights-paint", "tool": "remove", "bone": "left upper leg", "dabs": [[0.13, 0.8, 0.165], [0.13, 0.8, 0.165], [0.13, 0.8, 0.165]], "radius": 0.2, "strength": 1 }]));
    assert!(holds(&mut w, "Coat", "left upper leg") < left * 0.1);
}

#[test]
fn mended_weights_are_in_the_model_and_undo_brings_the_old_ones_back() {
    let f = Folder::dressed("saved", HAND);
    let path = f.0.join("assets/models/hero.glb");
    let read = || {
        let scene = Scene::open(&path).unwrap();
        let rig = super::rig::Rig::build(&scene).unwrap();
        super::skin::Skin::read(&scene, &rig).unwrap().held
    };
    let alike = |a: &[super::skin::Held], b: &[super::skin::Held]| a.iter().zip(b).all(|(a, b)| a.iter().all(|(i, w)| (b.by(i) - w).abs() < 1e-3));
    let was = read();
    let mut w = super::create(&f.0, "hero", "models/hero.glb", false, None, "agent").unwrap();
    let store = Store::new(&f.0, "hero");
    super::change(&store, &mut w, &mut Cursor::default(), &[json!({ "op": "weights-fix" })], "agent").unwrap();
    let mended = read();
    assert!(alike(&mended, &w.skin().unwrap().held) && !alike(&mended, &was));
    // Another animation file of the same character sees them, and nothing else in the model changed.
    assert_eq!(f.work().judge().unwrap().bad(), 0);
    let (a, b) = (Scene::from_glb(&dressed(HAND)).unwrap(), Scene::open(&path).unwrap());
    assert!((0..3).all(|m| a.surfaces(m).iter().zip(b.surfaces(m)).all(|(a, b)| a.positions == b.positions)));
    let (_, note) = super::step_back(&store, &mut w, 1).unwrap();
    assert!(note.is_none() && alike(&read(), &was));
    super::step_back(&store, &mut w, -1).unwrap();
    assert!(alike(&read(), &mended));
    // A model someone else changed since keeps what they made of it.
    std::fs::write(&path, dressed(|part, _, good| if part == "Coat" { vec![(1, 1.0)] } else { good })).unwrap();
    let theirs = read();
    let mut w = Work::open(&f.0, &store).unwrap();
    assert!(super::step_back(&store, &mut w, 1).unwrap().1.is_some());
    assert!(alike(&read(), &theirs));
}
