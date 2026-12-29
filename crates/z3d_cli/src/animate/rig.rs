//! What can be posed in a model: its bones, which part of a body each one is, its arms and legs,
//! and which way it faces. (From Neko Animator, MIT: see NOTICE.md.)

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::{DMat4, DQuat, DVec3};

use super::names::{FINGERS, Kind, Part, SIDES, Side, read_name, side_key};
use super::scene::{Scene, Trs};

pub type Slot = (Side, Part);

/// A slot as people say it: `hips`, `spine1`, `left upper arm`, `left index1`.
pub fn slot_name((side, part): Slot) -> String {
    let part = match part {
        Part::Hips => "hips".to_string(),
        Part::Neck => "neck".into(),
        Part::Head => "head".into(),
        Part::Shoulder => "shoulder".into(),
        Part::UpperArm => "upper arm".into(),
        Part::LowerArm => "lower arm".into(),
        Part::Hand => "hand".into(),
        Part::UpperLeg => "upper leg".into(),
        Part::LowerLeg => "lower leg".into(),
        Part::Foot => "foot".into(),
        Part::Toes => "toes".into(),
        Part::Spine(k) => format!("spine{k}"),
        Part::Finger(f, k) => format!("{}{k}", FINGERS[f as usize]),
    };
    if side == Side::Center { part } else { format!("{} {part}", side.name()) }
}

pub struct RigNode {
    /// Its name in tracks: the file's, made unique.
    pub key: String,
    /// Its name in the file.
    pub label: String,
    /// Its number in the file.
    pub file: usize,
    pub parent: Option<usize>,
    /// The nearest bone above it.
    pub up: Option<usize>,
    pub end: usize,
    /// How many bones are above it.
    pub depth: usize,
    /// Can be posed: a bone, or a plain node the file's own animations move.
    pub bone: bool,
    /// Part of a skin.
    pub joint: bool,
    pub rest: Trs,
    pub rest_q: DQuat,
    pub rest_p: DVec3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimbKind {
    Arm,
    Leg,
    Custom,
}

/// Three bones that bend together to put the last one somewhere.
#[derive(Clone, Debug)]
pub struct Limb {
    pub id: String,
    pub kind: LimbKind,
    pub side: Side,
    pub upper: usize,
    pub middle: usize,
    pub end: usize,
    /// Which way the knee or elbow points, in the upper bone's own space.
    pub hint: DVec3,
}

impl Limb {
    pub fn bones(&self) -> [usize; 3] {
        [self.upper, self.middle, self.end]
    }
}

/// A face shape: its name and where it is (node, number in that node's mesh).
pub struct Shape {
    pub name: String,
    pub places: Vec<(usize, usize)>,
    pub rest: f64,
}

pub struct Rig {
    pub nodes: Vec<RigNode>,
    pub by_key: HashMap<String, usize>,
    pub human: BTreeMap<Slot, usize>,
    pub limbs: Vec<Limb>,
    /// Each node's left or right partner, or itself.
    pub mirror: Vec<usize>,
    pub shapes: Vec<Shape>,
    /// From the character's right to its left.
    pub left: DVec3,
    pub forward: DVec3,
    /// In the scene's units.
    pub height: f64,
    /// How high its floor is in the scene: the bottom of the model at rest.
    pub floor: f64,
    /// Scene units in one metre: 1, or 100 for a character made in centimetres.
    pub metre: f64,
}

impl Rig {
    pub fn slot(&self, side: Side, part: Part) -> Option<usize> {
        self.human.get(&(side, part)).copied()
    }

    pub fn hips(&self) -> Option<usize> {
        self.slot(Side::Center, Part::Hips)
    }

    /// The spine's bones, from the hips up.
    pub fn spine(&self) -> Vec<usize> {
        (1..).map_while(|k| self.slot(Side::Center, Part::Spine(k))).collect()
    }

    pub fn bones(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.nodes.len()).filter(|i| self.nodes[*i].bone)
    }

    /// Whether a bone's place, not only its angle, is meant to be animated.
    pub fn can_move(&self, i: usize) -> bool {
        self.nodes[i].up.is_none() || self.hips() == Some(i) || !self.nodes[i].joint
    }

    pub fn build(scene: &Scene) -> Result<Rig, String> {
        let count = scene.nodes.len();
        let mut world: Vec<(DMat4, DQuat)> = Vec::with_capacity(count);
        for n in &scene.nodes {
            let (m, q) = n.parent.map_or((DMat4::IDENTITY, DQuat::IDENTITY), |p| world[p]);
            world.push((m * n.rest.matrix(), (q * n.rest.q).normalize()));
        }
        let joints: HashSet<usize> = scene.skins.iter().flat_map(|s| s.joints.iter().copied()).collect();
        let animated: HashSet<usize> = scene.animated().into_iter().collect();
        let mut nodes: Vec<RigNode> = Vec::with_capacity(count);
        let mut by_key = HashMap::new();
        for (i, n) in scene.nodes.iter().enumerate() {
            let base = n.name.replace(['|', '@'], "_");
            let mut key = base.clone();
            let mut k = 2;
            while by_key.contains_key(&key) {
                key = format!("{base}#{k}");
                k += 1;
            }
            by_key.insert(key.clone(), i);
            let up = n.parent.and_then(|p| if nodes[p].bone { Some(p) } else { nodes[p].up });
            // A door or a machine has no skin: all of it can be posed.
            let bone = joints.contains(&i) || joints.is_empty() || (animated.contains(&i) && n.mesh.is_none());
            nodes.push(RigNode {
                key,
                label: n.name.clone(),
                file: n.file,
                parent: n.parent,
                up,
                end: n.end,
                depth: up.map_or(0, |u| nodes[u].depth + 1),
                bone,
                joint: joints.contains(&i),
                rest: n.rest,
                rest_q: world[i].1,
                rest_p: world[i].0.w_axis.truncate(),
            });
        }
        if nodes.is_empty() {
            return Err("the model is empty".into());
        }
        let human = map_human(&nodes, &animated);
        let at = |side, part| human.get(&(side, part)).map(|i: &usize| nodes[*i].rest_p);
        let mut left = [Part::UpperLeg, Part::UpperArm, Part::Hand, Part::Foot]
            .into_iter()
            .find_map(|p| Some(at(Side::Left, p)? - at(Side::Right, p)?).filter(|v| v.length() > 1e-6))
            .unwrap_or(DVec3::X);
        left.y = 0.0;
        left = left.try_normalize().unwrap_or(DVec3::X);
        // Tiny differences between a model's sides must not tilt the mirror.
        if left.x.abs() > 0.99 {
            left = DVec3::X * left.x.signum();
        } else if left.z.abs() > 0.99 {
            left = DVec3::Z * left.z.signum();
        }
        let forward = left.cross(DVec3::Y);

        let (mut low, mut high) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
        for (i, n) in scene.nodes.iter().enumerate() {
            let Some((a, b)) = n.mesh.and_then(|m| scene.mesh_box(m)) else { continue };
            // A skin's vertices follow its bones, wherever the mesh's own node is.
            let m = match n.skin.and_then(|s| scene.skins.get(s)).filter(|s| !s.joints.is_empty()) {
                Some(s) => world[s.joints[0]].0 * s.inverse[0],
                None => world[i].0,
            };
            for c in 0..8 {
                let p = m.transform_point3(DVec3::new(if c & 1 == 0 { a.x } else { b.x }, if c & 2 == 0 { a.y } else { b.y }, if c & 4 == 0 { a.z } else { b.z }));
                (low, high) = (low.min(p), high.max(p));
            }
        }
        if low.x > high.x {
            for n in nodes.iter().filter(|n| n.bone) {
                (low, high) = (low.min(n.rest_p), high.max(n.rest_p));
            }
        }
        let size = high - low;
        let height = size.max_element().max(1e-3);
        let person = human.contains_key(&(Side::Center, Part::Hips));
        let metre = if person && height > 20.0 { 100.0 } else { 1.0 };
        // Soles are rarely at exactly zero; a model that stands about there stands on zero.
        let floor = if low.y.abs() < height * 0.03 { 0.0 } else { low.y };

        let mut rig = Rig { nodes, by_key, human, limbs: vec![], mirror: vec![], shapes: vec![], left, forward, height, floor, metre };
        for (name, chain, kind) in [("hand", [Part::UpperArm, Part::LowerArm, Part::Hand], LimbKind::Arm), ("foot", [Part::UpperLeg, Part::LowerLeg, Part::Foot], LimbKind::Leg)] {
            for side in SIDES {
                if let [Some(u), Some(m), Some(e)] = chain.map(|p| rig.slot(side, p)) {
                    let limb = rig.make_limb(format!("{}-{name}", side.name()), kind, side, u, m, e);
                    rig.limbs.push(limb);
                }
            }
        }
        rig.mirror = map_mirror(&rig);
        let mut found: Vec<Shape> = Vec::new();
        for (i, n) in scene.nodes.iter().enumerate() {
            for (k, (name, rest)) in n.mesh.map(|m| scene.shapes(m)).unwrap_or_default().into_iter().enumerate() {
                match found.iter_mut().find(|s| s.name == name) {
                    Some(s) => s.places.push((i, k)),
                    None => found.push(Shape { name, places: vec![(i, k)], rest }),
                }
            }
        }
        rig.shapes = found;
        Ok(rig)
    }

    fn make_limb(&self, id: String, kind: LimbKind, side: Side, upper: usize, middle: usize, end: usize) -> Limb {
        let mut hint = if kind == LimbKind::Arm { -self.forward } else { self.forward };
        if kind == LimbKind::Custom {
            // Follow the bend the limb was built with.
            let [a, b, c] = [upper, middle, end].map(|i| self.nodes[i].rest_p);
            let bend = (b - a).reject_from((c - a).try_normalize().unwrap_or(DVec3::Y));
            if bend.length() > a.distance(c) * 0.02 {
                hint = bend.normalize();
            }
        }
        Limb { id, kind, side, upper, middle, end, hint: self.nodes[upper].rest_q.inverse() * hint }
    }

    /// Makes any bone the tip of a limb: a tail, an extra arm, an animal's leg.
    pub fn custom_limb(&self, tip: usize) -> Option<Limb> {
        let middle = self.nodes[tip].up?;
        let upper = self.nodes[middle].up?;
        let [a, b, c] = [upper, middle, tip].map(|i| self.nodes[i].rest_p);
        if a.distance(b) < self.height * 1e-4 || b.distance(c) < self.height * 1e-4 {
            return None;
        }
        let n = &self.nodes[tip];
        Some(self.make_limb(n.key.clone(), LimbKind::Custom, read_name(&n.label).0, upper, middle, tip))
    }

    /// The way the model faces in its own file: `+z` as most do, `+x` for ones that need a quarter
    /// turn in the game.
    pub fn faces(&self) -> &'static str {
        let f = self.forward;
        match (f.x.abs() > f.z.abs(), f.x > 0.0, f.z > 0.0) {
            (true, true, _) => "+x",
            (true, false, _) => "-x",
            (false, _, true) => "+z",
            (false, _, false) => "-z",
        }
    }

    /// Metres to the character's left, up from its floor and forward, as a place in the scene.
    pub fn to_scene(&self, v: [f64; 3]) -> DVec3 {
        self.direction(v) + DVec3::Y * self.floor
    }

    /// The same for a distance or a direction.
    pub fn direction(&self, v: [f64; 3]) -> DVec3 {
        (self.left * v[0] + DVec3::Y * v[1] + self.forward * v[2]) * self.metre
    }

    pub fn from_scene(&self, p: DVec3) -> [f64; 3] {
        [p.dot(self.left), p.y - self.floor, p.dot(self.forward)].map(|x| (x / self.metre * 1e4).round() / 1e4 + 0.0)
    }
}

fn map_human(nodes: &[RigNode], animated: &HashSet<usize>) -> BTreeMap<Slot, usize> {
    let mut out = BTreeMap::new();
    // A Blender Rigify rig saved with all its controls: the motion is on the ORG- (or DEF-)
    // bones, and the ones with the plain names are only handles.
    let inner = ["ORG-", "DEF-"].into_iter().find(|x| {
        nodes.iter().enumerate().any(|(i, n)| animated.contains(&i) && n.label.strip_prefix(x).is_some_and(|r| read_name(r).1 == Some(Kind::One(Part::Hips))))
    });
    let names: Vec<(Side, Option<Kind>)> = nodes
        .iter()
        .map(|n| match inner {
            _ if !n.bone => (Side::Center, None),
            None => read_name(&n.label),
            Some(x) => n.label.strip_prefix(x).map_or((Side::Center, None), read_name),
        })
        .collect();
    let under = |i: usize, above: usize| i > above && i < nodes[above].end;
    let find = |side: Side, part: Part, above: Option<usize>| {
        (0..nodes.len()).filter(|i| names[*i] == (side, Some(Kind::One(part))) && above.is_none_or(|a| under(*i, a))).min_by_key(|i| nodes[*i].depth)
    };
    for part in [Part::Hips, Part::Neck, Part::Head] {
        if let Some(i) = find(Side::Center, part, None) {
            out.insert((Side::Center, part), i);
        }
    }
    let ordered = |mut list: Vec<usize>| {
        list.sort_by_key(|i| nodes[*i].depth);
        list
    };
    let spine = ordered((0..nodes.len()).filter(|i| names[*i] == (Side::Center, Some(Kind::Spine))).collect());
    for (k, i) in spine.into_iter().enumerate() {
        out.insert((Side::Center, Part::Spine(k as u8 + 1)), i);
    }
    for side in SIDES {
        if let Some(i) = find(side, Part::Shoulder, None) {
            out.insert((side, Part::Shoulder), i);
        }
        for chain in [&[Part::UpperArm, Part::LowerArm, Part::Hand][..], &[Part::UpperLeg, Part::LowerLeg, Part::Foot, Part::Toes]] {
            let mut above = None;
            for part in chain {
                let mut i = find(side, *part, above);
                // Rigs that have no collarbone and call the upper arm "shoulder".
                if i.is_none() && *part == Part::UpperArm {
                    i = out.remove(&(side, Part::Shoulder));
                }
                let Some(i) = i else { break };
                out.insert((side, *part), i);
                above = Some(i);
            }
        }
        let Some(hand) = out.get(&(side, Part::Hand)).copied() else { continue };
        for finger in 0..5u8 {
            let joints = ordered((0..nodes.len()).filter(|i| names[*i] == (side, Some(Kind::Finger(finger))) && under(*i, hand)).collect());
            for (k, i) in joints.into_iter().enumerate() {
                out.insert((side, Part::Finger(finger, k as u8 + 1)), i);
            }
        }
    }
    out
}

fn map_mirror(rig: &Rig) -> Vec<usize> {
    let mut out: Vec<usize> = (0..rig.nodes.len()).collect();
    let mut keys = HashMap::new();
    for i in rig.bones() {
        if let Some(k) = side_key(&rig.nodes[i].label, false) {
            keys.entry(k).or_insert(i);
        }
    }
    for i in rig.bones() {
        if let Some(other) = side_key(&rig.nodes[i].label, true).and_then(|k| keys.get(&k)) {
            out[i] = *other;
        }
    }
    for (&(side, part), &i) in &rig.human {
        if side == Side::Left
            && let Some(other) = rig.slot(Side::Right, part)
        {
            out[i] = other;
            out[other] = i;
        }
    }
    out
}
