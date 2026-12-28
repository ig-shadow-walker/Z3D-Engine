//! HANDS STAY OUT OF THE CLOTH: a port of the platform's `cloth-arms.ts` (2026-12-22), number for
//! number.
//!
//! An arm is always OUTSIDE a robe, a skirt or a coat's tails: the cloth is between it and the body.
//! As solids, a hand put cloth out by its nearest side, which was as often over the hand as under it,
//! and fingers went between the handles. So the arms are a few PROBES (the forearm, the palm, each
//! finger's knuckle and tip), each with the way out of the body where it is, and the solver (`sim.rs`)
//! keeps cloth near one on the body's side of it. Not a sleeve (what the arm itself carries), and
//! nothing of a garment worn OVER the arm (a closed cloak): those keep the arm's solids.
//!
//! Read off the skeleton, not the config, so every outfit has it. The skeleton is a list of nodes
//! here ([`Nodes`]), and a bone is its number in that list.

use super::rig::{CARRIED, ClothRig};

/// Numbers a probe is each frame: where it is (3), the way out of the body there (3), how thick the
/// arm is there (1).
pub const PROBE: usize = 7;

/// Half as thick as a palm, a finger's tip, a wrist and an elbow are, of an adult's 1.8 m (metres).
const PALM: f64 = 0.018;
const TIP: f64 = 0.01;
const WRIST: f64 = 0.03;
const ELBOW: f64 = 0.042;
/// Cloth this much an arm's is its sleeve.
const SLEEVE: f64 = 0.2;
/// A garment lies over an arm when this share of its cloth beside the bare part of it is on the arm's
/// far side from the body.
const OVER: f64 = 0.5;

/// What a bone's name says it is.
#[derive(Clone, Copy, Default)]
struct Named {
    hand: bool,
    finger: bool,
    twist: bool,
    head: bool,
    head_end: bool,
    foot: bool,
    toe: bool,
    ball: bool,
}

impl Named {
    fn of(name: &str) -> Named {
        // As three.js's glTF loader has names, which Zetta's own patterns are matched against.
        let n: String = name.chars().filter(|c| !matches!(c, '[' | ']' | '.' | ':' | '/')).collect::<String>().to_ascii_lowercase();
        let any = |words: &[&str]| words.iter().any(|w| n.contains(w));
        let numbered_mid = n.match_indices("mid").any(|(i, _)| n.as_bytes().get(i + 3).is_some_and(u8::is_ascii_digit));
        Named {
            hand: any(&["hand", "wrist"]),
            finger: any(&["index", "middle", "ring", "pinky", "little", "thumb", "finger"]) || numbered_mid,
            twist: any(&["twist", "roll", "share", "helper"]),
            head: any(&["head"]),
            head_end: any(&["top", "end", "tip"]),
            foot: any(&["foot", "ankle"]),
            toe: any(&["toe"]),
            ball: any(&["ball"]),
        }
    }
}

/// A model's nodes, each after its parent and in the order of its parent's children.
pub struct Nodes {
    named: Vec<Named>,
    parents: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    /// Whether each is a bone (a joint of some skin).
    bone: Vec<bool>,
}

impl Nodes {
    pub fn new<'a>(names: impl Iterator<Item = &'a str>, parents: Vec<Option<usize>>, bone: Vec<bool>) -> Nodes {
        let mut children = vec![Vec::new(); parents.len()];
        for (n, parent) in parents.iter().enumerate() {
            if let Some(parent) = parent {
                children[*parent].push(n);
            }
        }
        Nodes { named: names.map(Named::of).collect(), parents, children, bone }
    }

    /// The bone above, past the ones that only spread a twist.
    fn above(&self, bone: usize) -> Option<usize> {
        let mut parent = self.parents[bone];
        while let Some(p) = parent.filter(|p| self.bone[*p] && self.named[*p].twist) {
            parent = self.parents[p];
        }
        parent.filter(|p| self.bone[*p])
    }

    /// The end bones a pattern names, the top-most of each limb only (a "HandEnd" under a hand isn't a
    /// second hand).
    fn ends_named(&self, joints: &[Option<usize>], is: impl Fn(Named) -> bool) -> Vec<usize> {
        joints
            .iter()
            .flatten()
            .copied()
            .filter(|&bone| {
                if !is(self.named[bone]) || self.named[bone].twist {
                    return false;
                }
                let mut up = self.above(bone);
                while let Some(u) = up {
                    if is(self.named[u]) {
                        return false;
                    }
                    up = self.above(u);
                }
                true
            })
            .collect()
    }

    /// The fingers a hand has: the bone each starts at.
    fn fingers(&self, node: usize, out: &mut Vec<usize>) {
        for &child in &self.children[node] {
            if !self.bone[child] {
                continue;
            }
            if self.named[child].finger {
                out.push(child);
            } else {
                self.fingers(child, out);
            }
        }
    }
}

/// A probe: a place between two bones (or past the first, away from its parent), and how thick the
/// arm is there.
struct Probe {
    from: usize,
    to: Option<usize>,
    along: f64,
    radius: f64,
}

struct Arm {
    /// The upper arm, the forearm and the hand; and every bone from the upper arm down.
    upper: usize,
    lower: usize,
    hand: usize,
    bones: Vec<usize>,
    probes: Vec<Probe>,
}

/// The arms of one skeleton.
pub struct ClothArms {
    arms: Vec<Arm>,
    /// The body's core, that "out" is measured from: pairs of bones (each thigh, each shin, and hips to
    /// head last).
    core: Vec<(usize, usize)>,
    /// How many probes there are.
    pub count: usize,
    metre: f64,
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn length(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// `a` and `k` of `b`.
fn plus(a: [f64; 3], b: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

fn times(a: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// The arms of a skeleton as probes. `joints`: its bones, in the skin's order; `place`: where a node is
/// now; `metre`: scene units in a metre. `None` where no arm or no core can be read.
pub fn find(nodes: &Nodes, joints: &[Option<usize>], place: &dyn Fn(usize) -> [f64; 3], metre: f64) -> Option<ClothArms> {
    let mut arms = Vec::new();
    for hand in nodes.ends_named(joints, |n| n.hand && !n.finger) {
        let Some(lower) = nodes.above(hand) else { continue };
        let Some(upper) = nodes.above(lower) else { continue };
        let mut bones = Vec::new();
        let mut stack = vec![upper];
        while let Some(node) = stack.pop() {
            if nodes.bone[node] {
                bones.push(node);
            }
            stack.extend(&nodes.children[node]);
        }
        // As large as the arm is: a child's hand isn't an adult's.
        let forearm = length(sub(place(lower), place(hand)));
        let size = (forearm / (0.25 * metre)).clamp(0.4, 1.6) * metre;
        let probe = |from: usize, to: Option<usize>, along: f64, radius: f64| Probe { from, to, along, radius: radius * size };
        let mut probes = vec![probe(lower, Some(hand), 0.35, ELBOW), probe(lower, Some(hand), 0.7, 0.5 * (ELBOW + WRIST)), probe(lower, Some(hand), 1.0, WRIST)];
        // Each finger: the bone it starts at, half way along it, and its end.
        let mut roots = Vec::new();
        nodes.fingers(hand, &mut roots);
        for &root in &roots {
            let mut chain = vec![root];
            while let Some(next) = nodes.children[chain[chain.len() - 1]].iter().copied().find(|c| nodes.bone[*c]) {
                chain.push(next);
            }
            probes.push(probe(hand, Some(root), 0.6, PALM));
            probes.push(probe(chain[1.min(chain.len() - 1)], None, 0.0, TIP));
            // The last joint is a knuckle short of the tip: as far again past it as half the bone before it.
            probes.push(probe(chain[chain.len() - 1], None, 0.6, TIP));
        }
        // A hand with no fingers: the palm runs on past the wrist, a third of the forearm.
        if roots.is_empty() {
            probes.push(probe(hand, None, 0.17, PALM));
            probes.push(probe(hand, None, 0.34, PALM));
        }
        arms.push(Arm { upper, lower, hand, bones, probes });
    }
    if arms.is_empty() {
        return None;
    }

    // THE CORE: down each leg, and from the bone the legs hang from to the head.
    let mut core = Vec::new();
    let mut first_thigh = None;
    for foot in nodes.ends_named(joints, |n| n.foot && !n.toe && !n.ball) {
        let Some(shin) = nodes.above(foot) else { continue };
        let Some(thigh) = nodes.above(shin) else { continue };
        core.extend([(thigh, shin), (shin, foot)]);
        first_thigh.get_or_insert(thigh);
    }
    let head = nodes.ends_named(joints, |n| n.head && !n.head_end).first().copied();
    let hips = first_thigh.and_then(|t| nodes.above(t));
    if let (Some(head), Some(hips)) = (head, hips) {
        core.push((hips, head));
    }
    if core.is_empty() {
        return None;
    }
    let count = arms.iter().map(|a| a.probes.len()).sum();
    Some(ClothArms { arms, core, count, metre })
}

impl ClothArms {
    /// Fills `PROBE` numbers a probe, with the nodes where `place` says they are.
    pub fn read(&self, nodes: &Nodes, place: &dyn Fn(usize) -> [f64; 3], into: &mut [f32]) {
        let ends: Vec<([f64; 3], [f64; 3])> = self.core.iter().map(|&(a, b)| (place(a), place(b))).collect();
        for (probe, into) in self.arms.iter().flat_map(|a| &a.probes).zip(into.chunks_exact_mut(PROBE)) {
            let mut p = place(probe.from);
            if let Some(to) = probe.to {
                p = plus(p, sub(place(to), p), probe.along);
            } else if let Some(parent) = nodes.parents[probe.from].filter(|_| probe.along > 0.0) {
                p = plus(p, sub(p, place(parent)), probe.along);
            }
            // OUT: away from the core. Each part of it has a say, the nearest nearly all of it, so the way
            // turns smoothly as a hand passes from the hip to the thigh.
            let mut sum = [0.0; 3];
            let mut nearest = [0.0; 3];
            let mut least = f64::INFINITY;
            for &(a, b) in &ends {
                let along = sub(b, a);
                let off = sub(p, a);
                let t = (dot(off, along) / dot(along, along).max(1e-20)).clamp(0.0, 1.0);
                let out = plus(off, along, -t);
                let far = length(out);
                if far < 1e-9 {
                    continue;
                }
                if far < least {
                    least = far;
                    nearest = times(out, 1.0 / far);
                }
                sum = plus(sum, out, 1.0 / (far * (far / self.metre + 0.01).powf(6.0)));
            }
            let size = length(sum);
            // Between the two legs they cancel out: the nearest alone.
            let way = if size > 1e-9 && dot(sum, nearest) > 0.3 * size { times(sum, 1.0 / size) } else { nearest };
            for a in 0..3 {
                into[a] = p[a] as f32;
                into[3 + a] = way[a] as f32;
            }
            into[6] = probe.radius as f32;
        }
    }

    /// Which handles the arms keep on the body's side of them: 1 for each of a garment's handles that is
    /// no sleeve's; `None` for a garment worn over an arm. `joints`: the garment's bones as nodes;
    /// `rest_of`: where a node was as the garment was made, in the space the rig's handles rest in.
    pub fn under(&self, rig: &ClothRig, joints: &[Option<usize>], rest_of: &dyn Fn(usize) -> Option<[f64; 3]>) -> Option<Vec<u8>> {
        let of_arm: Vec<bool> = joints.iter().map(|j| j.is_some_and(|j| self.arms.iter().any(|a| a.bones.contains(&j)))).collect();
        let mut under = vec![0u8; rig.count];
        for n in 0..rig.count {
            let sleeve: f64 = (n * CARRIED..n * CARRIED + CARRIED)
                .filter(|&k| rig.shares[k] > 0.0 && of_arm.get(rig.bones[k] as usize).copied().unwrap_or(false))
                .map(|k| rig.shares[k] as f64)
                .sum();
            under[n] = u8::from(sleeve <= SLEEVE && rig.held[n] == 0);
        }
        if !under.contains(&1) || self.arms.iter().any(|arm| self.covers(rig, &under, arm, rest_of)) {
            return None;
        }
        Some(under)
    }

    /// Whether a garment's cloth (not its sleeves) lies over the lower half of an arm as it was made: a
    /// closed cloak.
    fn covers(&self, rig: &ClothRig, under: &[u8], arm: &Arm, rest_of: &dyn Fn(usize) -> Option<[f64; 3]>) -> bool {
        let &(low, high) = self.core.last().expect("arms have a core");
        let (Some(elbow), Some(wrist), Some(spine), Some(_)) = (rest_of(arm.lower), rest_of(arm.hand), rest_of(low), rest_of(high)) else { return false };
        let line = sub(wrist, elbow);
        let long = length(line);
        if long < 1e-12 {
            return false;
        }
        let (mut beside, mut over) = (0, 0);
        for n in (0..rig.count).filter(|&n| under[n] != 0) {
            let at = [rig.rest[n * 3] as f64, rig.rest[n * 3 + 1] as f64, rig.rest[n * 3 + 2] as f64];
            let t = dot(sub(at, elbow), line) / (long * long);
            if !(0.0..=1.2).contains(&t) {
                continue;
            }
            let on = plus(elbow, line, t);
            let off = sub(at, on);
            if length(off) > 0.45 * long {
                continue;
            }
            beside += 1;
            // Out of the body from the arm there: across the forearm, away from the spine, or above it.
            let way = sub(on, spine);
            let way = plus(way, line, -dot(way, line) / (long * long));
            if dot(off, way) > 0.0 {
                over += 1;
            }
        }
        beside >= 6 && f64::from(over) > OVER * f64::from(beside)
    }

    /// Whether a bone is one of the arms' upper ones, where each begins.
    pub fn is_upper_arm(&self, bone: usize) -> bool {
        self.arms.iter().any(|arm| arm.upper == bone)
    }

    /// Whether a bone is part of an arm below the elbow: the solids that probes stand in for.
    pub fn is_lower_arm(&self, nodes: &Nodes, bone: usize) -> bool {
        let named = nodes.named[bone];
        !(named.foot || named.toe)
            && self.arms.iter().any(|arm| {
                let mut up = Some(bone);
                while let Some(u) = up {
                    if u == arm.lower {
                        return true;
                    }
                    if u == arm.upper {
                        return false;
                    }
                    up = nodes.parents[u];
                }
                false
            })
    }
}

/// The arms, to a garment's solver: the handles they stay outside of, the solids that are theirs (which
/// those handles then leave alone), and how many probes there are.
pub struct UnderArms {
    pub under: Vec<u8>,
    pub solids: Vec<u8>,
    pub count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Body {
        names: Vec<String>,
        nodes: Nodes,
        joints: Vec<Option<usize>>,
        at: Vec<[f64; 3]>,
    }

    impl Body {
        fn arms(&self) -> Option<ClothArms> {
            find(&self.nodes, &self.joints, &|n| self.at[n], 1.0)
        }
        fn node(&self, name: &str) -> usize {
            self.names.iter().position(|n| n == name).unwrap()
        }
        fn joint(&self, name: &str) -> u16 {
            self.joints.iter().position(|j| *j == Some(self.node(name))).unwrap() as u16
        }
    }

    /// A body 1.8 m tall, its arms hanging a little out: the bones every biped has, under one tool's
    /// names.
    fn body(name: &dyn Fn(&str, &str) -> String, fingers: bool) -> Body {
        let mut names = vec!["Armature".to_string()];
        let mut parents = vec![None];
        let mut at = vec![[0.0; 3]];
        let mut make = |label: String, parent: usize, place: [f64; 3]| {
            names.push(label);
            parents.push(Some(parent));
            at.push(place);
            names.len() - 1
        };
        let hips = make(name("hips", ""), 0, [0.0, 1.0, 0.0]);
        let spine = make(name("spine", ""), hips, [0.0, 1.2, 0.0]);
        make(name("head", ""), spine, [0.0, 1.6, 0.0]);
        for (side, s) in [("L", 1.0), ("R", -1.0)] {
            let thigh = make(name("thigh", side), hips, [0.1 * s, 0.95, 0.0]);
            let shin = make(name("shin", side), thigh, [0.1 * s, 0.5, 0.0]);
            make(name("foot", side), shin, [0.1 * s, 0.08, 0.0]);
            let upper = make(name("upper", side), spine, [0.2 * s, 1.4, 0.0]);
            let lower = make(name("lower", side), upper, [0.26 * s, 1.15, 0.0]);
            let hand = make(name("hand", side), lower, [0.32 * s, 0.9, 0.0]);
            if fingers {
                let index = make(name("index1", side), hand, [0.34 * s, 0.82, 0.0]);
                make(name("index2", side), index, [0.35 * s, 0.78, 0.0]);
            }
        }
        let bone: Vec<bool> = (0..names.len()).map(|n| n > 0).collect();
        let nodes = Nodes::new(names.iter().map(String::as_str), parents, bone);
        let joints = (1..names.len()).map(Some).collect();
        Body { names, nodes, joints, at }
    }

    fn part_of(names: &[(&str, &str)], part: &str) -> String {
        names.iter().find(|(p, _)| *p == part).unwrap().1.to_string()
    }

    fn mixamo(part: &str, side: &str) -> String {
        let names = [("hips", "Hips"), ("spine", "Spine"), ("head", "Head"), ("thigh", "UpLeg"), ("shin", "Leg"), ("foot", "Foot"), ("upper", "Arm"), ("lower", "ForeArm"), ("hand", "Hand"), ("index1", "HandIndex1"), ("index2", "HandIndex2")];
        let side = match side {
            "L" => "Left",
            "R" => "Right",
            _ => "",
        };
        format!("mixamorig:{side}{}", part_of(&names, part))
    }

    fn humanoid(part: &str, side: &str) -> String {
        let names = [("hips", "Hips"), ("spine", "Spine"), ("head", "Head"), ("thigh", "UpperLeg"), ("shin", "LowerLeg"), ("foot", "Foot"), ("upper", "UpperArm"), ("lower", "LowerArm"), ("hand", "Hand"), ("index1", "IndexProximal"), ("index2", "IndexDistal")];
        let side = match side {
            "L" => "Left_",
            "R" => "Right_",
            _ => "",
        };
        format!("{side}{}", part_of(&names, part))
    }

    fn unreal(part: &str, side: &str) -> String {
        let names = [("hips", "pelvis"), ("spine", "spine_01"), ("head", "head"), ("thigh", "thigh"), ("shin", "calf"), ("foot", "foot"), ("upper", "upperarm"), ("lower", "lowerarm"), ("hand", "hand"), ("index1", "index_01"), ("index2", "index_02")];
        let side = if side.is_empty() { String::new() } else { format!("_{}", side.to_lowercase()) };
        format!("{}{side}", part_of(&names, part))
    }

    /// Loose handles at `places` (metres), each carried by one joint.
    fn handles(places: &[[f64; 3]], by: &dyn Fn(usize) -> u16) -> ClothRig {
        let count = places.len();
        let mut bones = vec![0u16; count * CARRIED];
        let mut shares = vec![0f32; count * CARRIED];
        for n in 0..count {
            bones[n * CARRIED] = by(n);
            shares[n * CARRIED] = 1.0;
        }
        ClothRig { count, rest: places.iter().flatten().map(|v| *v as f32).collect(), bones, shares, held: vec![0; count], ..ClothRig::default() }
    }

    #[test]
    fn arms_are_found_by_every_tools_names() {
        for name in [&mixamo as &dyn Fn(&str, &str) -> String, &humanoid, &unreal] {
            let body = body(name, true);
            let arms = body.arms().unwrap();
            assert_eq!(arms.arms.len(), 2);
            // Three down the forearm, and three for the finger.
            assert_eq!(arms.count, 12);
            // Each leg's two bones, and the trunk last.
            assert_eq!(arms.core.len(), 5);
            assert_eq!(arms.arms[0].bones.len(), 5);
        }
        // A palm where a hand has no fingers; none on a body with no hands.
        assert_eq!(body(&mixamo, false).arms().unwrap().count, 10);
        assert!(body(&|part, side| if part == "hand" { format!("paw{side}") } else { format!("{part}{side}") }, false).arms().is_none());
    }

    #[test]
    fn probes_point_out_of_the_body() {
        let body = body(&mixamo, true);
        let arms = body.arms().unwrap();
        let mut now = vec![0f32; arms.count * PROBE];
        arms.read(&body.nodes, &|n| [body.at[n][0], body.at[n][1], body.at[n][2] + 5.0], &mut now);
        for p in now.chunks_exact(PROBE) {
            assert!((length([p[3] as f64, p[4] as f64, p[5] as f64]) - 1.0).abs() < 1e-4);
            assert_eq!(p[3].signum(), p[0].signum());
            assert!(p[3].abs() > 0.85 && (p[2] - 5.0).abs() < 1e-5 && p[6] > 0.005, "{p:?}");
        }
    }

    #[test]
    fn probes_stand_in_for_the_lower_arms_solids_only() {
        let body = body(&mixamo, true);
        let arms = body.arms().unwrap();
        let is = |name: &str| arms.is_lower_arm(&body.nodes, body.node(&format!("mixamorig:{name}")));
        assert!(is("LeftForeArm") && is("RightHand") && is("LeftHandIndex2"));
        assert!(!is("LeftArm") && !is("LeftLeg") && !is("Hips"));
    }

    #[test]
    fn arms_stay_outside_a_skirt_and_under_a_cloak() {
        let body = body(&mixamo, true);
        let arms = body.arms().unwrap();
        let rest_of = |n: usize| Some(body.at[n]);
        // A skirt, and one handle of the arm's own sleeve.
        let hips = body.joint("mixamorig:Hips");
        let lower = body.joint("mixamorig:LeftForeArm");
        let mut places: Vec<[f64; 3]> = (0..24).map(|i| [0.2 * f64::from(i).cos(), 0.9, 0.2 * f64::from(i).sin()]).collect();
        places.push([0.33, 1.0, 0.0]);
        let under = arms.under(&handles(&places, &|n| if n < 24 { hips } else { lower }), &body.joints, &rest_of).unwrap();
        assert!(under[..24].iter().all(|u| *u == 1) && under[24] == 0);
        // A closed cloak over both arms.
        let spine = body.joint("mixamorig:Spine");
        let cloak: Vec<[f64; 3]> = (0..96)
            .map(|i| {
                let turn = f64::from(i % 24) / 24.0 * std::f64::consts::TAU;
                [0.38 * turn.cos(), 0.9 + 0.08 * f64::from(i / 24), 0.38 * turn.sin()]
            })
            .collect();
        assert!(arms.under(&handles(&cloak, &|_| spine), &body.joints, &rest_of).is_none());
    }
}
