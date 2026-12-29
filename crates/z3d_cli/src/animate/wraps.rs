//! Which limbs a part of the surface goes round. A sleeve goes round an arm, so the arm may carry it;
//! the front of a coat only hangs beside one, so it may not. Along each limb the surface is looked at
//! in slices and all the way round: where nearly every side has surface near the bone, that's a tube.
//! (Zetta's rule for dressing bodies, for a character's own parts.)

use glam::Vec3;

/// Sides a slice of a limb is looked at from.
pub const SECTORS: usize = 12;
/// Slices from joint to joint, twice, and over the hand or foot.
const SLICES: [usize; 3] = [8, 8, 4];
const ALL: usize = 20;
/// No surface farther from the bone than this belongs to it (share of the height).
const FAR: f32 = 0.22;
/// Sides that have to be covered to call it a tube.
pub const ROUND: usize = 10;
/// Fewer points than this are a stray.
const SOME: usize = 3;
/// Between two legs, a leg's own cloth is nearer to it than this share of the way.
const INSIDE: f32 = 0.6;
const BINS: usize = 48;
/// Empty room that ends a layer.
const GAP: f32 = 0.012;
/// A side this many times farther than the middle one isn't part of the ring.
const RING: f32 = 3.2;

pub struct Limb {
    /// Shoulder, elbow, wrist and fingertips; or hip, knee, ankle and toes.
    pub line: [Vec3; 4],
    pub leg: bool,
}

/// For every point, the limbs (a bit each) that may not carry it, and those it's worn round, so that
/// it has to go where they go. `between` are more places on the same surface, so a part with few
/// points still shows where it is.
pub fn worn(points: &[Vec3], between: &[Vec3], limbs: &[Limb], height: f32) -> Vec<(u8, u8)> {
    let mut out = vec![(0u8, 0u8); points.len()];
    for (l, limb) in limbs.iter().enumerate() {
        let other = limb.leg.then(|| limbs.iter().enumerate().find(|(k, o)| *k != l && o.leg).map(|(_, o)| o)).flatten();
        for ((may, on), o) in around(points, between, limb, other, height).into_iter().zip(&mut out) {
            o.0 |= u8::from(!may) << l;
            o.1 |= u8::from(on) << l;
        }
    }
    out
}

fn around(points: &[Vec3], between: &[Vec3], limb: &Limb, other: Option<&Limb>, height: f32) -> Vec<(bool, bool)> {
    let far = FAR * height;
    let parts: Vec<(Vec3, Vec3, f32)> = (0..3)
        .map(|p| {
            let line = limb.line[p + 1] - limb.line[p];
            (limb.line[p], line.normalize_or(Vec3::NEG_Y), line.length().max(1e-9))
        })
        .collect();
    // Each slice counts its sides from the one towards the other leg.
    let mut frame = Vec::with_capacity(ALL);
    let mut apart = Vec::with_capacity(ALL);
    for (p, (from, along, length)) in parts.iter().enumerate() {
        for s in 0..SLICES[p] {
            let t = (s as f32 + 0.5) / SLICES[p] as f32;
            let (way, off) = match other.filter(|_| p < 2) {
                Some(o) => {
                    let way = o.line[p].lerp(o.line[p + 1], t) - (*from + *along * length * t);
                    (way, way.length())
                }
                None => (Vec3::NEG_Y, f32::INFINITY),
            };
            let mut side = way - *along * way.dot(*along);
            if side.length() < 0.2 * way.length() {
                side = if along.x.abs() < 0.9 { Vec3::X } else { Vec3::Z };
                side -= *along * side.dot(*along);
            }
            let side = side.normalize();
            frame.push((side, along.cross(side)));
            apart.push(off);
        }
    }
    // The slice (None: before the joint), side and distance of a place; nothing when it's too far.
    let locate = |at: Vec3| -> Option<(Option<usize>, usize, f32)> {
        let mut best = (f32::INFINITY, None, Vec3::ZERO);
        let mut first = 0;
        for (p, (from, dir, length)) in parts.iter().enumerate() {
            let along = (at - *from).dot(*dir);
            let held = along.clamp(0.0, *length);
            let off = at - *from - *dir * held;
            if off.length() < best.0 {
                let slice = first + ((held / length * SLICES[p] as f32) as usize).min(SLICES[p] - 1);
                best = (off.length(), (p > 0 || along >= 0.0).then_some(slice), off);
            }
            first += SLICES[p];
        }
        if best.0 > far {
            return None;
        }
        let sector = best.1.map_or(0, |s| {
            let turn = best.2.dot(frame[s].1).atan2(best.2.dot(frame[s].0)) / std::f32::consts::TAU;
            ((turn * SECTORS as f32).round() as i32).rem_euclid(SECTORS as i32) as usize
        });
        Some((best.1, sector, best.0))
    };
    let places: Vec<_> = points.iter().map(|p| locate(*p)).collect();
    let mut bins = vec![0usize; ALL * SECTORS * BINS];
    for (slice, sector, away) in places.iter().copied().chain(between.iter().map(|p| locate(*p))).flatten() {
        if let Some(s) = slice {
            bins[(s * SECTORS + sector) * BINS + ((away / far * BINS as f32) as usize).min(BINS - 1)] += 1;
        }
    }
    let gap = ((GAP * height) / (far / BINS as f32)).ceil().max(1.0) as usize;
    let mut nearest = vec![f32::INFINITY; ALL * SECTORS];
    let mut ends = vec![f32::INFINITY; ALL * SECTORS];
    let mut widest = [0.0f32; ALL];
    let mut wrapped = [false; ALL];
    for s in 0..ALL {
        for c in 0..SECTORS {
            let own = &bins[(s * SECTORS + c) * BINS..][..BINS];
            let mut b = 0;
            while b < BINS {
                if own[b] == 0 {
                    b += 1;
                    continue;
                }
                // One layer: up to the first real gap.
                let (begins, mut last, mut total, mut empty) = (b, b, 0, 0);
                while b < BINS && empty < gap {
                    if own[b] == 0 {
                        empty += 1;
                    } else {
                        (total, last, empty) = (total + own[b], b, 0);
                    }
                    b += 1;
                }
                if total < SOME {
                    continue;
                }
                let mut seen = 0;
                let at = (begins..=last).find(|k| {
                    seen += own[*k];
                    seen as f32 >= (total as f32 * 0.1).max(1.0)
                });
                nearest[s * SECTORS + c] = (at.unwrap_or(last) + 1) as f32 / BINS as f32 * far;
                ends[s * SECTORS + c] = (last + 1) as f32 / BINS as f32 * far;
                break;
            }
        }
        let ring = &mut nearest[s * SECTORS..][..SECTORS];
        let mut sorted: Vec<f32> = ring.iter().copied().filter(|n| n.is_finite()).collect();
        sorted.sort_by(f32::total_cmp);
        let middle = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
        ring.iter_mut().filter(|n| **n > RING * middle).for_each(|n| *n = f32::INFINITY);
        let covered = ring.iter().filter(|n| n.is_finite()).count();
        widest[s] = ring.iter().copied().filter(|n| n.is_finite()).fold(0.0, f32::max);
        wrapped[s] = covered >= ROUND && (apart[s].is_infinite() || ring[0] <= INSIDE * apart[s]);
    }
    let whole = wrapped;
    (1..ALL - 1).filter(|s| whole[s - 1] && whole[s + 1]).for_each(|s| wrapped[s] = true);
    // What lies behind the shoulder or hip goes with the limb only where its first stretch is a tube.
    let at_joint = whole[..3].contains(&true);
    places
        .iter()
        .map(|place| match place {
            None => (false, false),
            Some((None, ..)) => (at_joint, false),
            Some((Some(s), c, away)) => {
                let tube = nearest[s * SECTORS + c];
                let on = wrapped[*s] && tube.is_finite() && *away <= (tube * 1.25 + GAP * height).min(ends[s * SECTORS + c]);
                (on || (wrapped[*s] && !tube.is_finite() && *away <= widest[*s] * 1.25 + GAP * height), on)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tube round a line of points, `share` of the way round.
    fn tube(from: Vec3, to: Vec3, radius: f32, share: f32) -> Vec<Vec3> {
        let dir = (to - from).normalize();
        let side = dir.any_orthonormal_vector();
        (0..60).flat_map(|k| (0..48).map(move |r| (k, r))).map(|(k, r)| {
            let a = r as f32 / 48.0 * std::f32::consts::TAU * share;
            from.lerp(to, k as f32 / 59.0) + (side * a.cos() + dir.cross(side) * a.sin()) * radius
        }).collect()
    }

    #[test]
    fn a_sleeve_goes_round_an_arm_and_a_coat_does_not() {
        let arm = [Limb { line: [Vec3::new(0.2, 1.4, 0.0), Vec3::new(0.45, 1.4, 0.0), Vec3::new(0.7, 1.4, 0.0), Vec3::new(0.85, 1.4, 0.0)], leg: false }];
        let sleeve = tube(arm[0].line[0], arm[0].line[2], 0.05, 1.0);
        let flap = tube(arm[0].line[0], arm[0].line[2], 0.05, 0.4);
        assert!(worn(&sleeve, &[], &arm, 1.7).iter().filter(|b| **b == (0, 1)).count() > sleeve.len() * 9 / 10);
        assert!(worn(&flap, &[], &arm, 1.7).iter().all(|b| *b == (1, 0)));
    }
}
