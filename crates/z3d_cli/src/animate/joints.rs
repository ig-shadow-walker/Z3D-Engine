//! The body's main joints, for judging and mending the skin: what each bone goes with (a finger with
//! its hand, a twist bone with its arm), which limb it's in, and how far a point is from it.

use std::collections::HashMap;

use glam::Vec3;

use super::names::{Part, Side, is_helper};
use super::rig::{Rig, slot_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Region {
    Trunk,
    LeftArm,
    RightArm,
    LeftLeg,
    RightLeg,
}

pub struct Joints<'a> {
    pub rig: &'a Rig,
    role: HashMap<usize, (Side, Part)>,
    main: Vec<usize>,
    next: Vec<Option<usize>>,
    /// Every joint that counts by itself.
    pub list: Vec<usize>,
    /// How tall the body stands, in the scene's units, from its joints: a hat or a sword doesn't count.
    pub height: f32,
}

impl<'a> Joints<'a> {
    pub fn new(rig: &'a Rig) -> Joints<'a> {
        let finger = |p: Part| matches!(p, Part::Finger(..));
        let role: HashMap<usize, (Side, Part)> = rig.human.iter().filter(|(s, _)| !finger(s.1)).map(|(s, i)| (*i, *s)).collect();
        let person = rig.hips().is_some();
        let main = (0..rig.nodes.len())
            .map(|i| {
                let line = std::iter::successors(Some(i), |i| rig.nodes[*i].up);
                line.into_iter().find(|at| role.contains_key(at) || (!person && rig.nodes[*at].bone && !is_helper(&rig.nodes[*at].label))).unwrap_or(i)
            })
            .collect();
        let trunk: Vec<usize> = [rig.hips()].into_iter().flatten().chain(rig.spine()).chain([Part::Neck, Part::Head].iter().filter_map(|p| rig.slot(Side::Center, *p))).collect();
        let under = |i: usize, above: usize| i > above && i < rig.nodes[above].end;
        let next = (0..rig.nodes.len())
            .map(|i| {
                let chain: &[Part] = match role.get(&i) {
                    Some((_, Part::Shoulder)) => &[Part::UpperArm],
                    Some((_, Part::UpperArm)) => &[Part::LowerArm],
                    Some((_, Part::LowerArm)) => &[Part::Hand],
                    Some((_, Part::UpperLeg)) => &[Part::LowerLeg],
                    Some((_, Part::LowerLeg)) => &[Part::Foot],
                    Some((_, Part::Foot)) => &[Part::Toes],
                    _ => &[],
                };
                let limb = chain.first().and_then(|p| rig.slot(role[&i].0, *p)).filter(|n| under(*n, i));
                let up = trunk.iter().position(|t| *t == i).and_then(|k| trunk[k + 1..].iter().copied().find(|n| under(*n, i)));
                let children = || rig.bones().filter(|c| rig.nodes[*c].up == Some(i));
                limb.or(up).or_else(|| children().find(|c| !is_helper(&rig.nodes[*c].label))).or_else(|| children().next())
            })
            .collect();
        let list: Vec<usize> = role.keys().copied().chain(rig.bones().filter(|i| !role.contains_key(i) && !is_helper(&rig.nodes[*i].label))).collect();
        let ys: Vec<f64> = if person { role.keys().map(|i| rig.nodes[*i].rest_p.y).collect() } else { list.iter().map(|i| rig.nodes[*i].rest_p.y).collect() };
        let span = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max) - ys.iter().copied().fold(f64::INFINITY, f64::min);
        // From the toes to the head's own joint is nearly nine tenths of a person.
        let height = if span > rig.height * 0.2 { span * 1.12 } else { rig.height };
        let mut list = list;
        list.sort_unstable();
        Joints { rig, role, main, next, list, height: height as f32 }
    }

    /// The main joint a bone goes with.
    pub fn main(&self, bone: usize) -> usize {
        self.main[bone]
    }

    pub fn name(&self, bone: usize) -> String {
        self.rig.human.iter().find(|(_, i)| **i == bone).map_or_else(|| self.rig.nodes[bone].label.clone(), |(s, _)| slot_name(*s))
    }

    /// What people call the limb a joint is in: its left arm.
    pub fn limb_name(&self, bone: usize) -> String {
        match self.region(bone) {
            Some(Region::LeftArm) => "left arm".into(),
            Some(Region::RightArm) => "right arm".into(),
            Some(Region::LeftLeg) => "left leg".into(),
            Some(Region::RightLeg) => "right leg".into(),
            _ => self.name(bone),
        }
    }

    pub fn region(&self, bone: usize) -> Option<Region> {
        let (side, part) = *self.role.get(&bone)?;
        Some(match (part, side) {
            (Part::UpperArm | Part::LowerArm | Part::Hand, Side::Left) => Region::LeftArm,
            (Part::UpperArm | Part::LowerArm | Part::Hand, Side::Right) => Region::RightArm,
            (Part::UpperLeg | Part::LowerLeg | Part::Foot | Part::Toes, Side::Left) => Region::LeftLeg,
            (Part::UpperLeg | Part::LowerLeg | Part::Foot | Part::Toes, Side::Right) => Region::RightLeg,
            _ => Region::Trunk,
        })
    }

    /// The joints of the limb a joint is in, or it alone on the trunk.
    pub fn limb(&self, bone: usize) -> Vec<usize> {
        match self.region(bone) {
            None | Some(Region::Trunk) => vec![bone],
            r => self.list.iter().copied().filter(|i| self.region(*i) == r).collect(),
        }
    }

    /// Whether two joints have no place on one stretch of surface: different limbs, or a hand,
    /// forearm, shin or foot against the trunk. The thighs meet at the crotch, and an upper arm or a
    /// thigh meets the trunk.
    pub fn apart(&self, a: usize, b: usize) -> bool {
        let (Some(one), Some(two)) = (self.region(a), self.region(b)) else { return self.steps(a, b) >= 3 };
        let root = |i: usize| self.role.get(&i).is_some_and(|r| matches!(r.1, Part::UpperArm | Part::UpperLeg));
        let leg = |r: Region| matches!(r, Region::LeftLeg | Region::RightLeg);
        match (one == Region::Trunk, two == Region::Trunk) {
            _ if one == two => false,
            (false, false) => !(leg(one) && leg(two) && root(a) && root(b)),
            (first, _) => !root(if first { b } else { a }),
        }
    }

    /// Joints from one to the other along the skeleton.
    fn steps(&self, a: usize, b: usize) -> usize {
        let line = |i: usize| -> Vec<usize> { std::iter::successors(Some(i), |i| self.rig.nodes[*i].up).filter(|i| self.main[*i] == *i).collect() };
        let (up, other) = (line(a), line(b));
        up.iter().enumerate().find_map(|(k, i)| other.iter().position(|o| o == i).map(|o| k + o)).unwrap_or(usize::MAX)
    }

    pub fn at(&self, bone: usize) -> Vec3 {
        self.rig.nodes[bone].rest_p.as_vec3()
    }

    /// The joint a joint's bone leads to.
    pub fn next(&self, bone: usize) -> Option<usize> {
        self.next[bone]
    }

    /// How far a point is from a joint's bone at rest.
    pub fn from_bone(&self, bone: usize, p: Vec3) -> f32 {
        let a = self.at(bone);
        let line = self.next[bone].map_or(Vec3::ZERO, |n| self.at(n) - a);
        let t = ((p - a).dot(line) / line.length_squared().max(1e-12)).clamp(0.0, 1.0);
        p.distance(a + line * t)
    }

    /// About how far a joint's own skin is from its bone.
    pub fn thick(&self, bone: usize) -> f32 {
        self.height
            * match self.role.get(&bone).map(|r| r.1) {
                Some(Part::Hand | Part::Foot | Part::Toes) => 0.022,
                Some(Part::UpperArm | Part::LowerArm) => 0.028,
                Some(Part::LowerLeg) => 0.035,
                Some(Part::UpperLeg) => 0.05,
                _ => 0.07,
            }
    }
}
