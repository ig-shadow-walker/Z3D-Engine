//! Finds bad skin weights: the character is put through poses and its own animations, and the
//! surface is measured. Four things go wrong. A stretch of surface is pulled to several times its
//! length, because it follows a bone that isn't its own. A loose piece (a buckle, a pocket) leaves what
//! it lies on. A sleeve stays behind when its arm moves. A joint falls in on itself when it bends.
//!
//! All sizes are shares of the body's height, so characters of any size are judged alike.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::Vec3;
use serde_json::{Value, json};

use super::joints::{Joints, Region};
use super::names::{Part, SIDES};
use super::skin::{Mix, Skin};
use super::stances::Stance;

/// An edge is pulled when it grows this many times longer, by at least this much.
const PULLED: f32 = 2.2;
const PULLED_BY: f32 = 0.0025;
/// Smaller patches than these are left out: where a bone doesn't belong, and elsewhere.
const PATCH: f32 = 0.0002;
const SLIGHT: f32 = 0.005;
/// From here a trouble is one a player sees.
const BAD: f32 = 0.05;
const BAD_STRANGER: f32 = 0.001;
/// Pulled edges this near each other are one trouble.
const TOGETHER: f32 = 0.035;
/// A piece this near another lies on it, and has left it this far off.
const TOUCHES: f32 = 0.012;
const LEAVES: f32 = 0.03;
/// What's worn round a limb has stayed behind when it's this much farther from it than at rest.
const BEHIND: f32 = 0.05;
/// Only pieces up to this size can come away: a skirt that swings hasn't.
const SMALL: f32 = 0.2;
/// A joint's points this much nearer to it than at rest have fallen in.
const FALLEN: f32 = 0.3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Stretches,
    ComesAway,
    StaysBehind,
    Collapses,
}

#[derive(Clone, Debug)]
pub struct Trouble {
    pub id: String,
    pub kind: Kind,
    /// A part of the skin, by number.
    pub part: usize,
    /// The pose it's worst in: a test pose, or a clip and its frame.
    pub pose: String,
    pub frame: Option<i32>,
    /// How many times its length it's pulled (or how much is left of a joint that fell in).
    pub factor: f32,
    /// How far it's pulled or off, as a share of the height.
    pub gap: f32,
    pub centre: Vec3,
    pub radius: f32,
    near: usize,
    holds: Vec<(usize, f32)>,
    /// The two joints that pull it apart.
    pub between: Option<(usize, usize)>,
    /// The joint that plainly doesn't belong there.
    pub wrong: Option<usize>,
    pub bad: bool,
    /// The wrong joint's own skin is one surface with this: a hand grown together with a skirt.
    pub fused: bool,
    pub points: Vec<u32>,
    pub severity: f32,
    /// What carries the surface a loose piece lies on.
    pub beside: Mix,
}

#[derive(Clone, Default)]
pub struct Check {
    pub troubles: Vec<Trouble>,
    pub poses: Vec<String>,
}

fn times(x: f32) -> String {
    match x {
        x if x >= 20.0 => "more than 20 times".into(),
        x if x >= 10.0 => format!("{x:.0} times"),
        x => format!("{x:.1} times"),
    }
}

impl Trouble {
    pub fn when(&self) -> String {
        self.frame.map_or_else(|| format!("with {}", self.pose), |f| format!("in \"{}\" at frame {f}", self.pose))
    }

    /// The trouble in a line.
    pub fn say(&self, joints: &Joints) -> String {
        let wrong = self.wrong.map(|w| joints.name(w));
        match (self.kind, wrong) {
            (Kind::ComesAway, w) => format!("comes off the body {}{}", self.when(), w.map(|w| format!(": it follows the {w}")).unwrap_or_default()),
            (Kind::StaysBehind, _) => format!("goes round the {0} but doesn't go with it {1}", self.between.map(|b| joints.limb_name(b.0)).unwrap_or_default(), self.when()),
            (Kind::Collapses, _) => format!("falls in on itself at the {} {}", self.between.map(|b| joints.name(b.0)).unwrap_or_default(), self.when()),
            (_, Some(w)) => format!("follows the {w}, pulled {} its length {}", times(self.factor), self.when()),
            _ => format!(
                "pulled {} its length {}{}",
                times(self.factor),
                self.when(),
                self.between.map(|(a, b)| format!(", between {} and {}", joints.name(a), joints.name(b))).unwrap_or_default()
            ),
        }
    }

    pub fn tell(&self, skin: &Skin, joints: &Joints) -> Value {
        let rig = joints.rig;
        let round = |x: f64, by: f64| (x * by).round() / by;
        let metres = |x: f32| round(x as f64 * joints.height as f64 / rig.metre, 1000.0);
        let mut out = json!({
            "id": self.id,
            "bad": self.bad,
            "what": self.say(joints),
            "kind": match self.kind { Kind::Stretches => "stretches", Kind::ComesAway => "comes-away", Kind::StaysBehind => "stays-behind", Kind::Collapses => "collapses" },
            "part": skin.parts[self.part].name,
            "pose": self.pose,
            "at": rig.from_scene(self.centre.as_dvec3()).map(|x| round(x, 1000.0)),
            "radius": round(self.radius as f64 / rig.metre, 1000.0),
            "near": joints.name(self.near),
            "holds": self.holds.iter().map(|(b, w)| (joints.name(*b), json!(round(*w as f64, 100.0)))).collect::<serde_json::Map<_, _>>(),
            "points": self.points.len(),
        });
        let mut put = |k: &str, v: Value| out[k] = v;
        if let Some(f) = self.frame {
            put("frame", json!(f));
        }
        if self.kind == Kind::Stretches {
            put("times", json!(round(self.factor as f64, 10.0)));
        }
        if self.gap > 0.0 {
            put("metres", json!(metres(self.gap)));
        }
        if let Some((a, b)) = self.between {
            put("between", json!([joints.name(a), joints.name(b)]));
        }
        if let Some(w) = self.wrong {
            put("wrong", json!(joints.name(w)));
        }
        if self.fused {
            put("grown_together", json!(true));
        }
        out
    }
}

impl Check {
    /// All the troubles in one number: 0 is a clean skin.
    pub fn score(&self) -> f32 {
        self.troubles.iter().map(|t| t.severity).sum()
    }

    pub fn find(&self, id: &str) -> Option<&Trouble> {
        self.troubles.iter().find(|t| t.id == id)
    }

    pub fn bad(&self) -> usize {
        self.troubles.iter().filter(|t| t.bad).count()
    }
}

/// A joint's surroundings, and how near they came to it.
struct Faller {
    bone: usize,
    above: usize,
    points: Vec<u32>,
    away: Vec<f32>,
}

/// A piece of its own that lies on another: its pairs of (own point, point beneath).
struct Loose {
    points: Vec<u32>,
    pairs: Vec<(u32, u32)>,
    size: f32,
}

type Box3 = [i32; 3];

fn box_of(p: Vec3, cell: f32) -> Box3 {
    (p / cell).floor().to_array().map(|x| x as i32)
}

fn around(b: Box3) -> impl Iterator<Item = Box3> {
    (0..27).map(move |k| [b[0] + k % 3 - 1, b[1] + k / 3 % 3 - 1, b[2] + k / 9 - 1])
}

struct Judge<'a> {
    skin: &'a Skin,
    joints: &'a Joints<'a>,
    solid: HashMap<(u32, usize), bool>,
    far: HashMap<(u32, usize), f32>,
}

impl Judge<'_> {
    fn holders(&self, points: impl Iterator<Item = usize>) -> Vec<(usize, f32)> {
        let mut sum = Mix::default();
        points.for_each(|v| self.skin.held[v].iter().for_each(|(b, w)| sum.add(self.joints.main(b), w)));
        let all = sum.total().max(1e-9);
        let mut out: Vec<_> = sum.0.into_iter().map(|(b, w)| (b, w / all)).collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        out
    }

    /// The two joints that pull an edge's ends apart.
    fn pull(&self, a: usize, b: usize) -> Option<(usize, usize)> {
        let mut differ = Mix::default();
        self.skin.held[a].iter().for_each(|(n, w)| differ.add(self.joints.main(n), w));
        self.skin.held[b].iter().for_each(|(n, w)| differ.add(self.joints.main(n), -w));
        let most = differ.0.iter().filter(|d| d.1 > 0.0).max_by(|a, b| a.1.total_cmp(&b.1))?;
        let least = differ.0.iter().filter(|d| d.1 < 0.0).min_by(|a, b| a.1.total_cmp(&b.1))?;
        Some((most.0, least.0))
    }

    /// Whether a joint's own skin is in this piece: there's surface all round the bone.
    fn has_skin(&mut self, piece: u32, bone: usize) -> bool {
        let (skin, joints) = (self.skin, self.joints);
        *self.solid.entry((piece, bone)).or_insert_with(|| {
            let core = joints.at(joints.next(bone).unwrap_or(bone));
            let reach = joints.height * 0.03 + joints.thick(bone);
            let (mut side, mut count) = (Vec3::ZERO, 0);
            for v in &skin.pieces[piece as usize] {
                let off = skin.rest[*v as usize] - core;
                let d = off.length();
                if d < reach && d > 0.0 {
                    side += off / d;
                    count += 1;
                }
            }
            count > 12 && side.length() / (count as f32) < 0.6
        })
    }

    fn far_from(&mut self, piece: u32, bone: usize) -> f32 {
        let (skin, joints) = (self.skin, self.joints);
        *self.far.entry((piece, bone)).or_insert_with(|| {
            let limb = match joints.region(bone) {
                Some(Region::Trunk) => joints.list.iter().copied().filter(|i| joints.region(*i) == Some(Region::Trunk)).collect(),
                _ => joints.limb(bone),
            };
            let points = &skin.pieces[piece as usize];
            let some: Vec<f32> = points.iter().step_by((points.len() / 200).max(1)).map(|v| limb.iter().map(|b| joints.from_bone(*b, skin.rest[*v as usize])).fold(f32::MAX, f32::min)).collect();
            some.iter().sum::<f32>() / some.len().max(1) as f32
        })
    }

    /// Which of two joints doesn't belong at a point.
    fn stranger(&mut self, v: usize, a: usize, b: usize) -> usize {
        let piece = self.skin.piece[v];
        // What goes round a limb belongs to it.
        if let Some(limb) = self.skin.worn(self.joints)[v].map(|l| self.joints.region(l)) {
            match (self.joints.region(a) == limb, self.joints.region(b) == limb) {
                (true, false) => return b,
                (false, true) => return a,
                _ => {}
            }
        }
        let farther = match (self.has_skin(piece, a), self.has_skin(piece, b)) {
            (true, false) => return b,
            (false, true) => return a,
            (true, true) => {
                let off = |i: usize| self.joints.from_bone(i, self.skin.rest[v]) - self.joints.thick(i);
                off(a) > off(b)
            }
            (false, false) => self.far_from(piece, a) > self.far_from(piece, b),
        };
        if farther { a } else { b }
    }

    fn describe(&mut self, kind: Kind, points: Vec<u32>, stance: &Stance, pull: Option<(usize, usize)>) -> Trouble {
        let (skin, joints) = (self.skin, self.joints);
        let centre = points.iter().map(|v| skin.rest[*v as usize]).sum::<Vec3>() / points.len().max(1) as f32;
        let mut parts: BTreeMap<u16, usize> = BTreeMap::new();
        points.iter().for_each(|v| *parts.entry(skin.part_of[*v as usize]).or_default() += 1);
        let wrong = pull.filter(|p| joints.apart(p.0, p.1)).map(|p| p.0);
        Trouble {
            id: String::new(),
            kind,
            part: parts.iter().max_by_key(|p| p.1).map_or(0, |p| *p.0 as usize),
            pose: stance.name.clone(),
            frame: stance.frame,
            factor: 1.0,
            gap: 0.0,
            centre,
            radius: points.iter().map(|v| skin.rest[*v as usize].distance(centre)).fold(0.0, f32::max),
            near: joints.list.iter().copied().min_by(|a, b| joints.from_bone(*a, centre).total_cmp(&joints.from_bone(*b, centre))).unwrap_or(0),
            holds: self.holders(points.iter().map(|v| *v as usize)).into_iter().filter(|h| h.1 >= 0.005).take(5).collect(),
            between: pull,
            wrong,
            bad: false,
            fused: wrong.is_some_and(|w| self.has_skin(skin.piece[points[0] as usize], w)),
            points,
            severity: 0.0,
            beside: Mix::default(),
        }
    }

    fn fallers(&self) -> Vec<Faller> {
        let rig = self.joints.rig;
        let mut out: Vec<Faller> = SIDES
            .into_iter()
            .flat_map(|s| [(Part::LowerArm, Part::UpperArm), (Part::Hand, Part::LowerArm), (Part::LowerLeg, Part::UpperLeg), (Part::Foot, Part::LowerLeg)].map(|(b, a)| (rig.slot(s, b), rig.slot(s, a))))
            .filter_map(|(bone, above)| Some(Faller { bone: bone?, above: above?, points: vec![], away: vec![] }))
            .collect();
        for (v, held) in self.skin.held.iter().enumerate() {
            for f in &mut out {
                let of = |bone: usize| held.iter().filter(|h| self.joints.main(h.0) == bone).map(|h| h.1).sum::<f32>();
                let away = self.skin.rest[v].distance(self.joints.at(f.bone));
                if of(f.bone) >= 0.2 && of(f.above) >= 0.2 && away >= self.joints.height * 0.008 {
                    f.points.push(v as u32);
                    f.away.push(away);
                }
            }
        }
        out.retain(|f| !f.points.is_empty());
        out
    }

    fn loose(&self) -> Vec<Loose> {
        let skin = self.skin;
        let cell = self.joints.height * TOUCHES;
        let mut boxes: HashMap<Box3, Vec<u32>> = HashMap::new();
        for (v, p) in skin.rest.iter().enumerate() {
            let list = boxes.entry(box_of(*p, cell)).or_default();
            if list.iter().all(|o| skin.piece[*o as usize] != skin.piece[v]) {
                list.push(v as u32);
            }
        }
        let mut pieces: Vec<&Vec<u32>> = skin.pieces.iter().filter(|p| p.len() >= 8).collect();
        pieces.sort_by_key(|p| std::cmp::Reverse(p.len()));
        let mut out = Vec::new();
        for points in pieces.into_iter().take(1000) {
            let own = skin.piece[points[0] as usize];
            let (low, high) = points.iter().fold((Vec3::MAX, Vec3::MIN), |(l, h), v| (l.min(skin.rest[*v as usize]), h.max(skin.rest[*v as usize])));
            let size = ((high - low).length() / self.joints.height).powi(2);
            if size > SMALL * SMALL {
                continue;
            }
            let pairs: Vec<(u32, u32)> = points
                .iter()
                .step_by((points.len() / 200).max(1))
                .filter_map(|v| {
                    let p = skin.rest[*v as usize];
                    let near = around(box_of(p, cell)).filter_map(|b| boxes.get(&b)).flatten().filter(|n| skin.piece[**n as usize] != own);
                    near.map(|n| (skin.rest[*n as usize].distance(p), *n)).filter(|n| n.0 < cell).min_by(|a, b| a.0.total_cmp(&b.0)).map(|n| (*v, n.1))
                })
                .collect();
            if pairs.len() >= 3 {
                out.push(Loose { points: points.clone(), pairs, size });
            }
        }
        out
    }
}

/// The worst of each thing over the poses looked at so far, with the pose it was in.
struct Seen {
    pulled: Vec<(f32, u16)>,
    fallen: Vec<Vec<(f32, u16)>>,
    gaps: Vec<(f32, u16)>,
    behind: Vec<(f32, u16)>,
}

/// A limb's upper, middle and end joints, and the points worn round it with how far from it they rest.
struct Wearer {
    limb: [usize; 3],
    points: Vec<(u32, f32)>,
}

fn from_line(p: Vec3, line: &[Vec3; 3]) -> f32 {
    let to = |a: Vec3, b: Vec3| {
        let d = b - a;
        p.distance(a + d * ((p - a).dot(d) / d.length_squared().max(1e-12)).clamp(0.0, 1.0))
    };
    to(line[0], line[1]).min(to(line[1], line[2]))
}

/// Looks at a skin in every pose given.
pub fn check(skin: &Skin, joints: &Joints, stances: &[Stance]) -> Check {
    let height = joints.height;
    let mut judge = Judge { skin, joints, solid: HashMap::new(), far: HashMap::new() };
    let edges: Vec<(u32, u32)> = (0..skin.rest.len()).flat_map(|v| skin.links.of(v).iter().filter(move |n| **n as usize > v).map(move |n| (v as u32, *n))).collect();
    let long: Vec<f32> = edges.iter().map(|(a, b)| skin.rest[*a as usize].distance(skin.rest[*b as usize])).collect();
    let (fallers, loose) = (judge.fallers(), judge.loose());
    let worn = skin.worn(joints);
    let wearers: Vec<Wearer> = joints
        .rig
        .limbs
        .iter()
        .map(|l| {
            let limb = [l.upper, l.middle, l.end];
            let line = limb.map(|i| joints.at(i));
            Wearer { limb, points: (0..skin.rest.len()).filter(|v| worn[*v] == Some(l.upper)).map(|v| (v as u32, from_line(skin.rest[v], &line))).collect() }
        })
        .filter(|w| !w.points.is_empty())
        .collect();
    let look = |from: usize, step: usize| {
        let mut seen = Seen { pulled: vec![(0.0, 0); edges.len()], fallen: fallers.iter().map(|f| vec![(1.0, 0); f.points.len()]).collect(), gaps: vec![(0.0, 0); loose.len()], behind: vec![(0.0, 0); skin.rest.len()] };
        for i in (from..stances.len()).step_by(step) {
            let at = skin.posed(&stances[i].pose);
            for (k, (a, b)) in edges.iter().enumerate() {
                let by = at[*a as usize].distance(at[*b as usize]);
                let extra = by - long[k];
                if extra > seen.pulled[k].0 && extra > height * PULLED_BY && by > long[k] * PULLED {
                    seen.pulled[k] = (extra, i as u16);
                }
            }
            for (f, left) in fallers.iter().zip(&mut seen.fallen) {
                let centre = stances[i].pose.at(f.bone).as_vec3();
                for (k, v) in f.points.iter().enumerate() {
                    let now = at[*v as usize].distance(centre) / f.away[k];
                    if now < left[k].0 {
                        left[k] = (now, i as u16);
                    }
                }
            }
            for w in &wearers {
                let line = w.limb.map(|b| stances[i].pose.at(b).as_vec3());
                for (v, away) in &w.points {
                    let more = from_line(at[*v as usize], &line) - away;
                    if more > height * LEAVES && more > seen.behind[*v as usize].0 {
                        seen.behind[*v as usize] = (more, i as u16);
                    }
                }
            }
            for (l, gap) in loose.iter().zip(&mut seen.gaps) {
                let away: Vec<f32> = l.pairs.iter().map(|(v, n)| at[*v as usize].distance(at[*n as usize])).filter(|g| *g > height * LEAVES).collect();
                let mean = away.iter().sum::<f32>() / away.len().max(1) as f32;
                if away.len() as f32 >= l.pairs.len() as f32 * 0.7 && mean > gap.0 {
                    *gap = (mean, i as u16);
                }
            }
        }
        seen
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(stances.len().max(1));
    let all: Vec<Seen> = std::thread::scope(|s| {
        let look = &look;
        let work: Vec<_> = (0..threads).map(|t| s.spawn(move || look(t, threads))).collect();
        work.into_iter().map(|w| w.join().expect("the weight check stopped")).collect()
    });
    // The largest, or for a joint the least; the first pose where two are the same.
    let best = |list: &mut dyn Iterator<Item = (f32, u16)>, most: bool| list.reduce(|a, b| if (if most { b.0 > a.0 } else { b.0 < a.0 }) || (b.0 == a.0 && b.1 < a.1) { b } else { a }).unwrap_or((0.0, 0));
    let pulled: Vec<(f32, u16)> = (0..edges.len()).map(|k| best(&mut all.iter().map(|s| s.pulled[k]), true)).collect();
    let mut found: Vec<Trouble> = Vec::new();

    // Pulled edges, in piles by what pulls them and where they are.
    let mut pulls: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut piles: BTreeMap<String, BTreeMap<Box3, Vec<usize>>> = BTreeMap::new();
    for (e, (a, _)) in edges.iter().enumerate().filter(|(e, _)| pulled[*e].0 > 0.0) {
        let Some((one, two)) = judge.pull(*a as usize, edges[e].1 as usize) else { continue };
        let name = |i: usize| joints.region(i).map_or_else(|| i.to_string(), |r| format!("{r:?}"));
        let key = if joints.apart(one, two) {
            let wrong = judge.stranger(*a as usize, one, two);
            pulls.insert(e, if wrong == one { (one, two) } else { (two, one) });
            format!("strange {}", name(wrong))
        } else {
            let pair = (one.min(two), one.max(two));
            pulls.insert(e, pair);
            if name(one) == name(two) && joints.region(one) != Some(Region::Trunk) {
                format!("{}/{}", pair.0, pair.1)
            } else {
                let mut names = [name(one), name(two)];
                names.sort();
                names.join("/")
            }
        };
        piles.entry(key).or_default().entry(box_of(skin.rest[*a as usize], height * TOGETHER)).or_default().push(e);
    }
    for boxes in piles.into_values() {
        let mut open: HashSet<Box3> = boxes.keys().copied().collect();
        for first in boxes.keys() {
            if !open.remove(first) {
                continue;
            }
            let (mut queue, mut members): (Vec<Box3>, Vec<usize>) = (vec![*first], Vec::new());
            while let Some(b) = queue.pop() {
                members.extend(&boxes[&b]);
                queue.extend(around(b).filter(|n| open.remove(n)));
            }
            let mut area = 0.0;
            let mut pairs: BTreeMap<(usize, usize), f32> = BTreeMap::new();
            let mut factors = Vec::with_capacity(members.len());
            let mut worst = members[0];
            for &e in &members {
                let was = f32::max(long[e], height * 0.0005);
                area += pulled[e].0 * was;
                *pairs.entry(pulls[&e]).or_default() += pulled[e].0 * was;
                factors.push((pulled[e].0 + was) / was);
                if pulled[e].0 > pulled[worst].0 {
                    worst = e;
                }
            }
            let severity = area / (height * height);
            let pull = pairs.iter().max_by(|a, b| a.1.total_cmp(b.1)).map(|p| *p.0).unwrap();
            let strange = joints.apart(pull.0, pull.1);
            if severity < if strange { PATCH } else { SLIGHT } {
                continue;
            }
            factors.sort_by(f32::total_cmp);
            let mut points: Vec<u32> = members.iter().flat_map(|e| [edges[*e].0, edges[*e].1]).collect();
            points.sort_unstable();
            points.dedup();
            let t = judge.describe(Kind::Stretches, points, &stances[pulled[worst].1 as usize], Some(pull));
            found.push(Trouble { factor: factors[factors.len() * 4 / 5], gap: pulled[worst].0 / height, severity, bad: severity >= if strange { BAD_STRANGER } else { BAD }, ..t });
        }
    }

    for (k, l) in loose.iter().enumerate() {
        let (gap, when) = best(&mut all.iter().map(|s| s.gaps[k]), true);
        if gap == 0.0 {
            continue;
        }
        let mut beneath = Mix::default();
        let mut tops: BTreeMap<usize, usize> = BTreeMap::new();
        for (_, n) in &l.pairs {
            beneath.add_all(skin.held[*n as usize], 1.0 / l.pairs.len() as f32);
            *tops.entry(judge.holders(std::iter::once(*n as usize))[0].0).or_default() += 1;
        }
        let holder = judge.holders(l.points.iter().map(|v| *v as usize))[0].0;
        let Some(beside) = tops.iter().max_by_key(|t| t.1).map(|t| *t.0).filter(|b| *b != holder) else { continue };
        let t = judge.describe(Kind::ComesAway, l.points.clone(), &stances[when as usize], Some((holder, beside)));
        let gap = gap / height;
        found.push(Trouble { gap, severity: gap * l.size, bad: true, wrong: Some(holder), fused: false, beside: beneath, ..t });
    }

    let mut areas = vec![0.0f32; if wearers.is_empty() { 0 } else { skin.rest.len() }];
    if !areas.is_empty() {
        for f in &skin.faces {
            let [a, b, c] = f.map(|v| skin.rest[v as usize]);
            f.iter().for_each(|v| areas[*v as usize] += (b - a).cross(c - a).length() / 6.0);
        }
    }
    for w in &wearers {
        let mut parts: BTreeMap<u16, Vec<(u32, f32, u16)>> = BTreeMap::new();
        for (v, _) in &w.points {
            let (more, when) = best(&mut all.iter().map(|s| s.behind[*v as usize]), true);
            if more > 0.0 {
                parts.entry(skin.part_of[*v as usize]).or_default().push((*v, more / height, when));
            }
        }
        for list in parts.into_values() {
            let far = |l: &&(u32, f32, u16)| l.1 > BEHIND;
            let severity = list.iter().filter(far).map(|l| areas[l.0 as usize] / (height * height) * (l.1 / BEHIND).min(10.0)).sum::<f32>();
            if severity < SLIGHT {
                continue;
            }
            let worst = list.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            let (gap, when) = (worst.1, worst.2);
            let points: Vec<u32> = list.iter().map(|l| l.0).collect();
            let holder = judge.holders(points.iter().map(|v| *v as usize)).into_iter().find(|h| joints.region(h.0) != joints.region(w.limb[0])).map_or(w.limb[0], |h| h.0);
            let t = judge.describe(Kind::StaysBehind, points, &stances[when as usize], Some((w.limb[0], holder)));
            found.push(Trouble { gap, severity, bad: true, wrong: None, fused: false, ..t });
        }
    }

    for (k, f) in fallers.iter().enumerate() {
        let left: Vec<(f32, u16)> = (0..f.points.len()).map(|p| best(&mut all.iter().map(|s| s.fallen[k][p]), false)).collect();
        let points: Vec<u32> = f.points.iter().zip(&left).filter(|(_, l)| l.0 < FALLEN).map(|(v, _)| *v).collect();
        if (points.len() as f32) < (f.points.len() as f32 * 0.08).max(6.0) {
            continue;
        }
        let worst = left.iter().copied().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        let share = points.len() as f32 / f.points.len() as f32;
        let t = judge.describe(Kind::Collapses, points, &stances[worst.1 as usize], Some((f.bone, f.above)));
        found.push(Trouble { factor: worst.0, severity: SLIGHT * share, ..t });
    }

    found.sort_by(|a, b| b.bad.cmp(&a.bad).then(b.severity.total_cmp(&a.severity)));
    found.iter_mut().enumerate().for_each(|(i, t)| t.id = format!("w{}", i + 1));
    let mut poses: Vec<String> = stances.iter().map(|s| s.name.clone()).collect();
    poses.dedup();
    Check { troubles: found, poses }
}
