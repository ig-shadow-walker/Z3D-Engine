//! Things in hands and on backs: where they sit on a bone, moving from one bone to another, and
//! the built-in sword. (From Neko Animator, MIT: see NOTICE.md.)

use std::f64::consts::TAU;

use glam::{DMat3, DMat4, DQuat, DVec3, EulerRot};
use serde_json::json;

use super::clip::{Clip, Hold};
use super::doc::Prop;
use super::names::{Part, SIDES, Side};
use super::pose::Pose;
use super::rig::Rig;
use super::scene::{Scene, Trs, join_glb};

pub const SWORD: &str = "sword";

/// Which hand a bone is, when it is one with fingers to go by.
pub fn hand_side(rig: &Rig, bone: usize) -> Option<Side> {
    SIDES.into_iter().find(|s| rig.slot(*s, Part::Hand) == Some(bone))
}

/// Where a prop sits on a bone before it's adjusted. In a hand: the middle of the closed
/// fingers, up is out past the thumb, forward is the way the knuckles point. On any other bone:
/// the joint itself, with the character's own left, up and forward.
fn seat(rig: &Rig, i: usize) -> DMat4 {
    let in_hand = || {
        let side = hand_side(rig, i)?;
        let at = |p| rig.slot(side, p).map(|k| rig.nodes[k].rest_p);
        let finger = |f| at(Part::Finger(f, 1));
        let (wrist, index) = (at(Part::Hand)?, finger(1)?);
        let outer = finger(4).or(finger(3))?;
        let along = finger(2).unwrap_or(index) - wrist;
        let long = along.length();
        let along = along.try_normalize()?;
        // The knuckles aren't quite square to the hand; the handle is.
        let up = (index - outer).reject_from_normalized(along).try_normalize()?;
        let palm = along.cross(up) * if side == Side::Left { 1.0 } else { -1.0 };
        let p = wrist + along * (long * 0.95) + palm * (long * 0.3);
        Some(DMat4::from_mat3_translation(DMat3::from_cols(up.cross(along), up, along), p))
    };
    in_hand().unwrap_or_else(|| DMat4::from_mat3_translation(DMat3::from_cols(rig.left, DVec3::Y, rig.forward), rig.nodes[i].rest_p))
}

fn turned(turn: [f64; 3]) -> DQuat {
    let [x, y, z] = turn.map(f64::to_radians);
    DQuat::from_euler(EulerRot::YXZ, y, x, z)
}

/// Where a prop is, seen from the bone it's on.
fn on_bone(rig: &Rig, pose: &Pose, i: usize, at: [f64; 3], turn: [f64; 3], size: f64) -> DMat4 {
    let n = &rig.nodes[i];
    let scale = pose.world[i].to_scale_rotation_translation().0.abs();
    let parent = DMat4::from_scale_rotation_translation(scale, n.rest_q, n.rest_p);
    parent.inverse() * seat(rig, i) * DMat4::from_scale_rotation_translation(DVec3::splat(size.max(1e-4) * rig.metre), turned(turn), DVec3::from_array(at) * rig.metre)
}

/// A prop's place in the scene at a frame. None: it isn't there.
pub fn place(rig: &Rig, pose: &Pose, prop: &Prop, clip: &Clip, frame: f64) -> Option<DMat4> {
    let (bone, at, turn) = match clip.hold_at(&prop.name, frame) {
        Some(h) => (h.bone.as_ref()?, h.at, h.turn),
        None => (&prop.bone, prop.at, prop.turn),
    };
    let i = *rig.by_key.get(bone)?;
    Some(pose.world[i] * on_bone(rig, pose, i, at, turn, prop.size))
}

/// The numbers that keep a prop exactly where it is, once it's on another bone.
pub fn stay_on(rig: &Rig, pose: &Pose, bone: usize, now: DMat4) -> ([f64; 3], [f64; 3]) {
    let none = pose.world[bone] * on_bone(rig, pose, bone, [0.0; 3], [0.0; 3], 1.0);
    let t = Trs::from_matrix(none.inverse() * now);
    let (y, x, z) = t.q.to_euler(EulerRot::YXZ);
    // `none` is in metres already.
    (t.p.to_array(), [x, y, z].map(f64::to_degrees))
}

pub fn usual(prop: &Prop) -> Hold {
    Hold { prop: prop.name.clone(), f: 0, bone: Some(prop.bone.clone()), at: prop.at, turn: prop.turn }
}

/// The prop's place on its usual bone as that bone's child: what a scene file needs to put the
/// same thing in the character's hand.
pub fn as_child(rig: &Rig, pose: &Pose, prop: &Prop) -> Option<Trs> {
    let i = *rig.by_key.get(&prop.bone)?;
    Some(Trs::from_matrix(on_bone(rig, pose, i, prop.at, prop.turn, prop.size)))
}

/// A prop's model, with the turn that stands it up in a hand.
pub struct Thing {
    pub scene: Scene,
    pub stand: DMat4,
    /// The end furthest from where it's held, like the point of a sword.
    pub tip: DVec3,
}

impl Thing {
    pub fn new(scene: Scene, in_hand: bool) -> Thing {
        let mut world: Vec<DMat4> = Vec::new();
        let mut corners = Vec::new();
        for n in &scene.nodes {
            let m = n.parent.map_or(DMat4::IDENTITY, |p| world[p]) * n.rest.matrix();
            world.push(m);
            if let Some((a, b)) = n.mesh.and_then(|m| scene.mesh_box(m)) {
                corners.extend((0..8).map(|c| m.transform_point3(DVec3::new(if c & 1 == 0 { a.x } else { b.x }, if c & 2 == 0 { a.y } else { b.y }, if c & 4 == 0 { a.z } else { b.z }))));
            }
        }
        let low = corners.iter().fold(DVec3::INFINITY, |a, b| a.min(*b));
        let high = corners.iter().fold(DVec3::NEG_INFINITY, |a, b| a.max(*b));
        let mut stand = DMat4::IDENTITY;
        if in_hand && !corners.is_empty() {
            // Models of swords and tools point every which way. The long side goes up, with the
            // end further from its own zero point (the blade) on top and its flat side facing
            // the knuckles. Things with no clear long side, like a cup, stay as they were made.
            let (size, middle) = (high - low, (high + low) * 0.5);
            let mut axes = [0, 1, 2];
            axes.sort_by(|a, b| size[*b].total_cmp(&size[*a]));
            if size[axes[0]] >= size[axes[1]] * 1.8 {
                let axis = |k: usize| DVec3::AXES[k] * if middle[k] < 0.0 { -1.0 } else { 1.0 };
                let (y, z) = (axis(axes[0]), axis(axes[1]));
                stand = DMat4::from_mat3(DMat3::from_cols(y.cross(z), y, z).transpose());
            }
        }
        let tip = corners.iter().map(|c| stand.transform_point3(*c)).fold(DVec3::ZERO, |a, b| if b.length_squared() > a.length_squared() { b } else { a });
        // The middle of that end, not one corner of its box.
        let long = tip.abs().max_element();
        let tip = DVec3::from_array(tip.to_array().map(|v| if v.abs() >= long * 0.999 { v } else { 0.0 }));
        Thing { scene, stand, tip }
    }
}

/// The built-in sword as a GLB: a katana, held near the guard, blade up and edge forward, in metres.
pub fn sword() -> Vec<u8> {
    const LONG: f64 = 0.74;
    const HILT: f64 = 0.27;
    const ROWS: usize = 24;
    let (mut bin, mut views, mut accessors, mut nodes, mut meshes) = (Vec::<u8>::new(), vec![], vec![], vec![json!({ "name": "Sword", "children": [1, 2, 3, 4, 5] })], vec![]);
    let mut add = |name: &str, material: usize, y: f64, corners: &[[DVec3; 3]]| {
        let (mut p, mut n) = (Vec::<f32>::new(), Vec::<f32>::new());
        for t in corners {
            let normal = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(DVec3::Y);
            for c in t {
                p.extend(c.to_array().map(|v| v as f32));
                n.extend(normal.to_array().map(|v| v as f32));
            }
        }
        let first = accessors.len();
        for (k, list) in [&p, &n].into_iter().enumerate() {
            views.push(json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": list.len() * 4, "target": 34962 }));
            bin.extend(list.iter().flat_map(|v| v.to_le_bytes()));
            let mut a = json!({ "bufferView": views.len() - 1, "componentType": 5126, "count": list.len() / 3, "type": "VEC3" });
            if k == 0 {
                let edge = |pick: fn(f32, f32) -> f32, start: f32| [0, 1, 2].map(|c| list.iter().skip(c).step_by(3).copied().fold(start, pick));
                a["min"] = json!(edge(f32::min, f32::INFINITY));
                a["max"] = json!(edge(f32::max, f32::NEG_INFINITY));
            }
            accessors.push(a);
        }
        meshes.push(json!({ "name": name, "primitives": [{ "attributes": { "POSITION": first, "NORMAL": first + 1 }, "material": material }] }));
        nodes.push(json!({ "name": name, "mesh": meshes.len() - 1, "translation": [0.0, y, 0.0] }));
    };
    // Back, two cheeks and the edge, each face with its own corners so the ridges stay crisp.
    let section = [[-0.0032, -0.014], [0.0032, -0.014], [0.0038, 0.002], [0.0, 0.016], [-0.0038, 0.002]];
    let ring = |r: usize| {
        let u = r as f64 / ROWS as f64;
        let tip = ((u - 0.93) / 0.07).max(0.0);
        section.map(|[x, z]| DVec3::new(x * (1.0 - 0.25 * u) * (1.0 - tip), u * LONG, -0.022 * u * u + (z * (1.0 - tip) - 0.014 * tip) * (1.0 - 0.2 * u)))
    };
    let mut blade = Vec::new();
    for r in 0..ROWS {
        let (low, high) = (ring(r), ring(r + 1));
        for k in 0..5 {
            let (a, b, c, d) = (low[k], low[(k + 1) % 5], high[k], high[(k + 1) % 5]);
            blade.push([a, c, b]);
            if r + 1 < ROWS {
                blade.push([b, c, d]);
            }
        }
    }
    add("Blade", 0, 0.072, &blade);
    let oval = |radius: f64, height: f64, flat: f64| {
        let at = |k: usize, y: f64| {
            let a = k as f64 / 24.0 * TAU;
            DVec3::new(a.sin() * radius * flat, y * height / 2.0, a.cos() * radius)
        };
        let mut out = Vec::new();
        for k in 0..24 {
            let (a, b, c, d) = (at(k, -1.0), at(k + 1, -1.0), at(k, 1.0), at(k + 1, 1.0));
            out.extend([[a, b, c], [b, d, c], [c, d, DVec3::Y * height / 2.0], [b, a, DVec3::NEG_Y * height / 2.0]]);
        }
        out
    };
    add("Collar", 1, 0.08, &oval(0.0165, 0.02, 0.5));
    add("Guard", 1, 0.07, &oval(0.037, 0.006, 0.88));
    add("Grip", 2, 0.067 - HILT / 2.0, &oval(0.0155, HILT, 0.78));
    add("Pommel", 1, 0.067 - HILT, &oval(0.0175, 0.016, 0.8));
    let material = |name: &str, c: [f64; 3], rough: f64, metal: f64| json!({ "name": name, "pbrMetallicRoughness": { "baseColorFactor": [c[0], c[1], c[2], 1.0], "roughnessFactor": rough, "metallicFactor": metal } });
    let json = json!({
        "asset": { "version": "2.0", "generator": "z3d animate" },
        "scene": 0, "scenes": [{ "nodes": [0] }], "nodes": nodes, "meshes": meshes, "accessors": accessors, "bufferViews": views, "buffers": [{ "byteLength": bin.len() }],
        "materials": [material("Sword steel", [0.584, 0.651, 0.761], 0.28, 0.55), material("Sword guard", [0.434, 0.266, 0.068], 0.4, 0.6), material("Sword grip", [0.024, 0.023, 0.042], 0.85, 0.0)],
    });
    join_glb(&json, bin)
}
