//! Weights a part again from the bones: every point goes with the bones nearest to it, but never with a
//! limb the part doesn't go round. For weights too far gone to mend.

use std::collections::BTreeSet;

use glam::Vec3;

use super::joints::Joints;
use super::names::{Part, Side, is_helper, words};
use super::rig::LimbKind;
use super::skin::{Held, Mix, Skin};
use super::wraps::{self, ROUND, SECTORS};

/// How fast a bone's hold falls off with distance, and how near is as good as on it.
const POWER: i32 = 4;
const SOFT: f32 = 0.006;
const PASSES: usize = 3;
/// How much of its own weights a point keeps in each pass that evens them out.
const KEEP: f32 = 0.5;
/// Places filled in between the points, so a part with few still shows what it goes round.
const BETWEEN: f32 = 0.006;
const BETWEEN_MOST: usize = 200_000;
/// A piece is a limb's own when this much of it is nearest that limb, and it all lies this near.
const PIECE_SHARE: f32 = 0.8;
const ON_LIMB: f32 = 0.05;
/// A limb's own skin and clothes are those its bones carry at least this much of.
const OWN: f32 = 0.9;

struct Bone {
    node: usize,
    lines: Vec<(Vec3, Vec3)>,
    limb: Option<usize>,
    trunk: bool,
    /// Neither on a limb nor the trunk (hair, a tail, a cape's own bones): it carries only this part.
    only: Option<Option<u16>>,
}

impl Bone {
    fn far(&self, p: Vec3) -> f32 {
        self.lines.iter().map(|(a, line)| p.distance(*a + *line * ((p - *a).dot(*line) / line.length_squared()).clamp(0.0, 1.0))).fold(f32::INFINITY, f32::min)
    }
}

fn top_four(mix: Mix) -> Option<Held> {
    let mut held = mix.settle()?;
    held.shares.iter_mut().filter(|s| **s <= 0.005).for_each(|s| *s = 0.0);
    let total: f32 = held.shares.iter().sum();
    held.shares.iter_mut().for_each(|s| *s /= total);
    Some(held)
}

/// Places inside the triangles, `spacing` apart.
pub fn fill(skin: &Skin, faces: &[[u32; 3]], spacing: f32) -> Vec<Vec3> {
    let mut out = Vec::new();
    for f in faces {
        let [a, b, c] = f.map(|v| skin.rest[v as usize]);
        let steps = (a.distance(b).max(b.distance(c)).max(c.distance(a)) / spacing).ceil() as usize;
        if steps < 2 {
            continue;
        }
        for i in 0..=steps {
            for j in 0..=steps - i {
                let (u, v) = (i as f32 / steps as f32, j as f32 / steps as f32);
                if u.max(v).max(1.0 - u - v) < 1.0 {
                    out.push(a + (b - a) * u + (c - a) * v);
                }
            }
        }
        if out.len() >= BETWEEN_MOST {
            break;
        }
    }
    out
}

fn bones(skin: &Skin, joints: &Joints, limbs: &[LimbJoints]) -> Vec<Bone> {
    let rig = joints.rig;
    let all = skin.bones();
    let known: BTreeSet<usize> = all.iter().copied().collect();
    let up = |i: usize| std::iter::successors(rig.nodes[i].up, |i| rig.nodes[*i].up).find(|i| known.contains(i));
    let within = |i: usize, top: usize| i >= top && i < rig.nodes[top].end;
    let line = |i: usize| std::iter::successors(Some(i), |i| rig.nodes[*i].up);
    // The trunk: from the hips to the head, and out to each limb.
    let mut trunk: BTreeSet<usize> = BTreeSet::new();
    let mut above: BTreeSet<usize> = BTreeSet::new();
    if let Some(hips) = rig.hips()
        && !limbs.is_empty()
    {
        let head = rig.slot(Side::Center, Part::Head).or_else(|| rig.slot(Side::Center, Part::Neck)).or_else(|| rig.spine().last().copied()).unwrap_or(hips);
        trunk.extend(line(head).take_while(|i| *i != hips));
        trunk.insert(hips);
        limbs.iter().for_each(|l| trunk.extend(line(l.0).skip(1).take_while(|i| *i != hips)));
        above.extend(line(hips).skip(1));
        trunk.retain(|i| !above.contains(i));
    }
    let mut out = Vec::new();
    for &i in &all {
        let children: Vec<usize> = all.iter().copied().filter(|c| up(*c) == Some(i)).collect();
        let ends = words(&rig.nodes[i].label).iter().any(|w| ["end", "nub", "tip", "topend"].contains(&w.as_str())) || rig.nodes[i].label.to_lowercase().ends_with("end");
        if above.contains(&i) || (children.is_empty() && (ends || is_helper(&rig.nodes[i].label))) {
            continue;
        }
        let at = joints.at(i);
        let mut lines: Vec<(Vec3, Vec3)> = children.iter().map(|c| (at, joints.at(*c) - at)).filter(|l| l.1.length() > 1e-6 * joints.height).collect();
        if lines.is_empty() {
            let along = up(i).map_or(Vec3::Y * 0.1 * joints.height, |u| at - joints.at(u));
            lines.push((at, along.normalize_or(Vec3::Y) * (along.length() * 0.5).max(0.01 * joints.height)));
        }
        let limb = limbs.iter().position(|l| within(i, l.0));
        let own = !trunk.is_empty() && limb.is_none() && !trunk.contains(&i);
        let mut bone = Bone { node: i, lines, limb, trunk: trunk.is_empty() || trunk.contains(&i), only: None };
        if own {
            let reach = 1.5 * bone.lines.iter().map(|l| l.1.length()).fold(0.0, f32::max) + 0.03 * joints.height;
            let mut near = vec![0usize; skin.parts.len()];
            (0..skin.rest.len()).filter(|v| bone.far(skin.rest[*v]) < reach).for_each(|v| near[skin.part_of[v] as usize] += 1);
            bone.only = Some((0..near.len()).max_by_key(|p| (near[*p], std::cmp::Reverse(*p))).filter(|p| near[*p] > 0).map(|p| p as u16));
        }
        out.push(bone);
    }
    out
}

type LimbJoints = (usize, usize, usize, bool);

/// Upper, middle, end, and whether it's a leg.
fn limbs(joints: &Joints) -> Vec<LimbJoints> {
    let (rig, height) = (joints.rig, joints.height);
    rig
        .limbs
        .iter()
        .filter(|l| l.kind != LimbKind::Custom)
        .map(|l| (l.upper, l.middle, l.end, l.kind == LimbKind::Leg))
        .filter(|l| joints.at(l.0).distance(joints.at(l.1)) > 0.04 * height && joints.at(l.1).distance(joints.at(l.2)) > 0.04 * height)
        .take(8)
        .collect()
}

fn tubes(joints: &Joints, bones: &[Bone], limbs: &[LimbJoints]) -> Vec<wraps::Limb> {
    let rig = joints.rig;
    limbs
        .iter()
        .map(|&(a, b, c, leg)| {
            // Past the wrist: twice as far as the middle of the hand's own bones.
            let own: Vec<Vec3> = bones.iter().filter(|b| b.node >= c && b.node < rig.nodes[c].end).flat_map(|b| b.lines.iter().flat_map(|(at, line)| (0..=4).map(move |k| *at + *line * (k as f32 / 4.0)))).collect();
            let tip = joints.at(c);
            let end = if own.is_empty() { tip + (tip - joints.at(b)) * 0.25 } else { own.iter().sum::<Vec3>() / own.len() as f32 * 2.0 - tip };
            wraps::Limb { line: [joints.at(a), joints.at(b), tip, end], leg }
        })
        .collect()
}

/// The part's points with the limbs that may not carry them, and those they're worn round.
fn worn(skin: &Skin, part: usize, tubes: &[wraps::Limb], height: f32) -> Vec<(usize, (u8, u8))> {
    let own: Vec<usize> = skin.points_of(part).collect();
    let faces: Vec<[u32; 3]> = skin.faces.iter().copied().filter(|f| skin.part_of[f[0] as usize] as usize == part).collect();
    let mut spacing = BETWEEN * height;
    let mut between = fill(skin, &faces, spacing);
    for _ in 0..10 {
        if between.len() < BETWEEN_MOST {
            break;
        }
        spacing *= 1.25;
        between = fill(skin, &faces, spacing);
    }
    let points: Vec<Vec3> = own.iter().map(|v| skin.rest[*v]).collect();
    own.into_iter().zip(wraps::worn(&points, &between, tubes, height)).collect()
}

/// For every point the limb it's worn round, by its uppermost joint: a sleeve's arm, a boot's leg.
pub fn wearers(skin: &Skin, joints: &Joints) -> Vec<Option<usize>> {
    let limbs = limbs(joints);
    let mut out = vec![None; skin.rest.len()];
    if limbs.is_empty() {
        return out;
    }
    let tubes = tubes(joints, &bones(skin, joints, &limbs), &limbs);
    let all: Vec<_> = std::thread::scope(|s| {
        let tubes = &tubes;
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
        let work: Vec<_> = (0..threads).map(|t| s.spawn(move || (t..skin.parts.len()).step_by(threads).flat_map(|p| worn(skin, p, tubes, joints.height)).collect::<Vec<_>>())).collect();
        work.into_iter().flat_map(|w| w.join().expect("the search for sleeves stopped")).collect()
    });
    // Round two limbs at once is round neither, and what lies nearer to another limb is only beside this
    // one: a hand that hangs by the thigh.
    let line = |l: &LimbJoints| [(joints.at(l.0), joints.at(l.1) - joints.at(l.0)), (joints.at(l.1), joints.at(l.2) - joints.at(l.1))];
    let off = |l: usize, v: usize| joints.limb(limbs[l].0).iter().map(|b| joints.from_bone(*b, skin.rest[v])).fold(f32::INFINITY, f32::min);
    // On a body that's one surface the side of the chest beside the arm is the chest's, and round a shoulder
    // the two share it: only what the shape gives to the limb alone has to go with it.
    let shape = skin.shaped(joints);
    let goes_with = |v: usize, limb: usize| shape.is_none_or(|s| s.held[v].iter().filter(|(b, _)| joints.region(joints.main(*b)) == joints.region(limb)).map(|h| h.1).sum::<f32>() > OWN);
    let mut found: std::collections::BTreeMap<(u32, usize), Vec<u32>> = Default::default();
    for (v, (_, on)) in all.into_iter().filter(|(_, (_, on))| on.count_ones() == 1) {
        let l = on.trailing_zeros() as usize;
        let own = off(l, v);
        if (0..limbs.len()).all(|k| k == l || off(k, v) >= own) && goes_with(v, limbs[l].0) {
            found.entry((skin.piece[v], l)).or_default().push(v as u32);
        }
    }
    // Several pieces beside a limb aren't a tube: one has to go round it by itself.
    for ((_, l), points) in found {
        if goes_round(skin, &points, &line(&limbs[l])) {
            points.iter().for_each(|v| out[*v as usize] = Some(limbs[l].0));
        }
    }
    out
}

/// Whether a piece goes all round one of these lines.
fn goes_round(skin: &Skin, piece: &[u32], lines: &[(Vec3, Vec3)]) -> bool {
    lines.iter().any(|(a, line)| {
        let dir = line.normalize();
        let side = dir.any_orthonormal_vector();
        let other = dir.cross(side);
        let mut sides = [false; SECTORS];
        for v in piece {
            let off = skin.rest[*v as usize] - *a;
            let turn = off.dot(other).atan2(off.dot(side)) / std::f32::consts::TAU + 0.5;
            sides[((turn * SECTORS as f32) as usize).min(SECTORS - 1)] = true;
        }
        sides.iter().filter(|s| **s).count() >= ROUND
    })
}

/// New weights for these parts. Says how many points they have.
pub fn refine(skin: &mut Skin, joints: &Joints, parts: &[usize]) -> Result<usize, String> {
    let height = joints.height;
    let limbs = limbs(joints);
    let bones = bones(skin, joints, &limbs);
    if bones.is_empty() {
        return Err("no bone of this character can carry a part".into());
    }
    let tubes = tubes(joints, &bones, &limbs);
    let picked: Vec<usize> = (0..skin.rest.len()).filter(|v| parts.contains(&(skin.part_of[*v] as usize))).collect();
    let mut barred = vec![0u8; skin.rest.len()];
    for &part in parts {
        worn(skin, part, &tubes, height).into_iter().for_each(|(v, b)| barred[v] = b.0);
    }
    // A glove, a shin guard: a piece that's all one limb's goes with it, tube or not.
    let mut limb_piece: Vec<Option<usize>> = vec![None; skin.pieces.len()];
    let near = |v: usize| (0..bones.len()).min_by(|a, b| bones[*a].far(skin.rest[v]).total_cmp(&bones[*b].far(skin.rest[v]))).unwrap();
    let touched: BTreeSet<u32> = picked.iter().map(|v| skin.piece[*v]).collect();
    for p in touched.into_iter().filter(|_| !limbs.is_empty()) {
        let piece = &skin.pieces[p as usize];
        let nearest: Vec<usize> = piece.iter().map(|v| near(*v as usize)).collect();
        let count = |f: &dyn Fn(usize) -> bool| nearest.iter().filter(|b| f(**b)).count();
        let Some(limb) = (0..limbs.len()).max_by_key(|l| count(&|b| bones[b].limb == Some(*l))) else { continue };
        if (count(&|b| bones[b].limb == Some(limb)) as f32) < PIECE_SHARE * piece.len() as f32 {
            continue;
        }
        let own: Vec<&Bone> = bones.iter().filter(|b| b.limb == Some(limb)).collect();
        let main = (0..bones.len()).filter(|b| bones[*b].limb == Some(limb)).max_by_key(|b| count(&|n| n == *b)).unwrap();
        let on = piece.iter().all(|v| own.iter().any(|b| b.far(skin.rest[*v as usize]) <= ON_LIMB * height));
        if on || goes_round(skin, piece, &bones[main].lines) {
            limb_piece[p as usize] = Some(limb);
        }
    }
    let allowed = |v: usize, b: &Bone| {
        skin.may(v, b.node)
            && b.only.is_none_or(|p| p == Some(skin.part_of[v]))
            && b.limb.is_none_or(|l| barred[v] & (1 << l) == 0 || limb_piece[skin.piece[v] as usize] == Some(l))
    };
    let mut held = skin.held.clone();
    for &v in &picked {
        let pull = |some: &dyn Fn(&Bone) -> bool| {
            let mut mix = Mix::default();
            bones.iter().filter(|b| some(b)).for_each(|b| mix.add(b.node, ((b.far(skin.rest[v]) + SOFT * height) / height).powi(-POWER)));
            let total = mix.total();
            mix.0.iter_mut().for_each(|m| m.1 /= total);
            top_four(mix)
        };
        if let Some(h) = pull(&|b| allowed(v, b)).or_else(|| pull(&|b| b.trunk && skin.may(v, b.node))) {
            held[v] = h;
        }
    }
    let of: std::collections::HashMap<usize, &Bone> = bones.iter().map(|b| (b.node, b)).collect();
    for _ in 0..PASSES {
        let next: Vec<Option<Held>> = picked
            .iter()
            .map(|&v| {
                let around = skin.links.of(v);
                let mut mix = Mix::default();
                mix.add_all(held[v], if around.is_empty() { 1.0 } else { KEEP });
                for n in around {
                    held[*n as usize].iter().filter(|(b, _)| of.get(b).is_some_and(|b| allowed(v, b))).for_each(|(b, w)| mix.add(b, w * (1.0 - KEEP) / around.len() as f32));
                }
                top_four(mix)
            })
            .collect();
        picked.iter().zip(next).filter_map(|(v, h)| Some((*v, h?))).for_each(|(v, h)| held[v] = h);
    }
    for &v in &picked {
        // The two sides of a seam stay together.
        let first = skin.twin[v] as usize;
        skin.held[v] = if first != v && skin.may(v, held[first].bones[0] as usize) && parts.contains(&(skin.part_of[first] as usize)) && held[first].iter().all(|(b, _)| skin.may(v, b)) { held[first] } else { held[v] };
    }
    Ok(picked.len())
}
