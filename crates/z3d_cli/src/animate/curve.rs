//! Keys and the curves between them. (From Neko Animator, MIT: see NOTICE.md.)

/// How a key travels to the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Ease {
    /// Flows through the keys around it.
    #[default]
    Auto,
    Smooth,
    /// Starts slow and ends fast: a strike.
    In,
    /// Starts fast and ends slow: a landing.
    Out,
    Linear,
    /// Stays, then jumps at the next key.
    Hold,
}

pub const EASES: [&str; 6] = ["auto", "smooth", "in", "out", "linear", "hold"];

impl Ease {
    pub fn name(self) -> &'static str {
        EASES[match self {
            Ease::Auto => 0,
            Ease::Smooth => 1,
            Ease::In => 2,
            Ease::Out => 3,
            Ease::Linear => 4,
            Ease::Hold => 5,
        }]
    }

    pub fn parse(name: &str) -> Option<Ease> {
        Some([Ease::Auto, Ease::Smooth, Ease::In, Ease::Out, Ease::Linear, Ease::Hold][EASES.iter().position(|e| *e == name)?])
    }
}

/// A key: its frame, the value (a rotation x, y, z, w; a place or size; or one face weight).
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub f: i32,
    pub v: Vec<f64>,
    pub e: Ease,
}

pub type Track = Vec<Key>;

/// The last key at or before frame `f`.
pub fn key_index_at(track: &[Key], f: f64) -> Option<usize> {
    track.partition_point(|k| k.f as f64 <= f).checked_sub(1)
}

pub fn normalize_quat(v: Vec<f64>) -> Vec<f64> {
    let l = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if l < 1e-9 { vec![0.0, 0.0, 0.0, 1.0] } else { v.iter().map(|x| x / l).collect() }
}

pub fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// `b`, or its negative (the same rotation) when that's the short way round from `a`.
fn near(a: &[f64], b: &[f64], quat: bool) -> Vec<f64> {
    if quat && dot(a, b) < 0.0 { b.iter().map(|x| -x).collect() } else { b.to_vec() }
}

/// The slope at a key. It never overshoots: a key that is a peak, a dip or part of a hold is
/// flat, so a planted foot stays planted between two equal keys.
fn slope(prev: f64, cur: f64, next: f64, dt_prev: f64, dt_next: f64) -> f64 {
    let a = (cur - prev) / dt_prev;
    let b = (next - cur) / dt_next;
    if a * b <= 0.0 {
        return 0.0;
    }
    let m = (next - prev) / (dt_prev + dt_next);
    m.signum() * m.abs().min(3.0 * a.abs().min(b.abs()))
}

pub fn same_value(a: &[f64], b: &[f64], quat: bool) -> bool {
    a.iter().zip(near(a, b, quat)).all(|(x, y)| (x - y).abs() < 1e-4)
}

fn ease_time(e: Ease, t: f64) -> f64 {
    match e {
        Ease::Hold => (t >= 1.0) as u8 as f64,
        Ease::Linear => t,
        Ease::In => t * t * t,
        Ease::Out => 1.0 - (1.0 - t).powi(3),
        Ease::Auto | Ease::Smooth => t * t * (3.0 - 2.0 * t),
    }
}

/// A value on the way from `a` (0) to `b` (1), or a little before or past them.
pub fn blend_value(a: &[f64], b: &[f64], w: f64, quat: bool) -> Vec<f64> {
    let to = near(a, b, quat);
    if !quat {
        return a.iter().zip(&to).map(|(x, y)| x + (y - x) * w).collect();
    }
    let d = dot(a, &to).min(1.0);
    if d > 0.9995 {
        return normalize_quat(a.iter().zip(&to).map(|(x, y)| x + (y - x) * w).collect());
    }
    let th = d.acos();
    let (wa, wb) = (((1.0 - w) * th).sin() / th.sin(), (w * th).sin() / th.sin());
    a.iter().zip(&to).map(|(x, y)| x * wa + y * wb).collect()
}

/// A track's value at a (possibly fractional) frame. With `loop_length`, and a first and last
/// key that match, the curve runs through the loop point without a stop.
pub fn sample(track: &[Key], f: f64, quat: bool, loop_length: Option<i32>) -> Vec<f64> {
    let last = track.len() - 1;
    let Some(i) = key_index_at(track, f) else { return track[0].v.clone() };
    if i >= last {
        return track[last].v.clone();
    }
    let (a, b) = (&track[i], &track[i + 1]);
    let dt = (b.f - a.f) as f64;
    let t = (f - a.f as f64) / dt;
    if a.e == Ease::Hold || t == 0.0 {
        return a.v.clone();
    }
    let bv = near(&a.v, &b.v, quat);
    if a.e != Ease::Auto {
        return blend_value(&a.v, &bv, ease_time(a.e, t), quat);
    }
    let wraps = loop_length.is_some_and(|l| last > 1 && track[0].f == 0 && track[last].f == l && same_value(&track[0].v, &track[last].v, quat));
    let before = if i > 0 {
        Some((&track[i - 1], (a.f - track[i - 1].f) as f64))
    } else if wraps {
        Some((&track[last - 1], (track[last].f - track[last - 1].f) as f64))
    } else {
        None
    };
    let after = if i + 1 < last {
        Some((&track[i + 2], (track[i + 2].f - b.f) as f64))
    } else if wraps {
        Some((&track[1], track[1].f as f64))
    } else {
        None
    };
    let pv = before.map(|(k, d)| (near(&a.v, &k.v, quat), d));
    let nv = after.map(|(k, d)| (near(&bv, &k.v, quat), d));
    let (t2, t3) = (t * t, t * t * t);
    let out = (0..a.v.len())
        .map(|k| {
            let (x, y) = (a.v[k], bv[k]);
            let ma = pv.as_ref().map_or(0.0, |(v, d)| slope(v[k], x, y, *d, dt) * dt);
            let mb = nv.as_ref().map_or(0.0, |(v, d)| slope(x, y, v[k], dt, *d) * dt);
            (2.0 * t3 - 3.0 * t2 + 1.0) * x + (t3 - 2.0 * t2 + t) * ma + (-2.0 * t3 + 3.0 * t2) * y + (t3 - t2) * mb
        })
        .collect();
    if quat { normalize_quat(out) } else { out }
}

/// Writes a key; one already on the frame keeps its easing unless `e` says otherwise.
pub fn set_key(track: &mut Track, f: i32, v: Vec<f64>, e: Option<Ease>) {
    let f = f.max(0);
    match track.binary_search_by_key(&f, |k| k.f) {
        Ok(i) => {
            track[i].v = v;
            if let Some(e) = e {
                track[i].e = e;
            }
        }
        Err(i) => track.insert(i, Key { f, v, e: e.unwrap_or_default() }),
    }
}

/// How far two values are apart: an angle in radians for rotations, else a distance.
pub fn apart(a: &[f64], b: &[f64], quat: bool) -> f64 {
    if quat { 2.0 * dot(a, b).abs().min(1.0).acos() } else { a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f64>().sqrt() }
}

/// Drops keys the curve doesn't need. Every key stays within `tolerance` of the new curve, so a
/// recorded animation becomes one that can be edited by hand.
pub fn reduce(track: &Track, quat: bool, tolerance: f64) -> Track {
    if track.len() < 3 {
        return track.clone();
    }
    let error = |kept: &[Key], key: &Key| apart(&sample(kept, key.f as f64, quat, None), &key.v, quat);
    let mut order = vec![0, track.len() - 1];
    loop {
        let mut kept: Track = order.iter().map(|i| Key { e: Ease::Auto, ..track[*i].clone() }).collect();
        let mut add = Vec::new();
        for pair in order.windows(2) {
            let mut worst = (tolerance, None);
            for i in pair[0] + 1..pair[1] {
                let err = error(&kept, &track[i]);
                if err > worst.0 {
                    worst = (err, Some(i));
                }
            }
            add.extend(worst.1);
        }
        if !add.is_empty() {
            order.extend(add);
            order.sort_unstable();
            continue;
        }
        // A value that never changes needs a single key.
        if kept.len() == 2 && same_value(&kept[0].v, &kept[1].v, quat) {
            kept.pop();
            return kept;
        }
        // Adding keys where the error is worst leaves some that later keys made pointless.
        let mut k = 1;
        while k + 1 < kept.len() {
            let mut fewer = kept.clone();
            fewer.remove(k);
            // A key shapes the curve up to two keys away on each side.
            let (from, to) = (order[k.saturating_sub(2)], order[(k + 2).min(order.len() - 1)]);
            if (from..=to).all(|i| error(&fewer, &track[i]) <= tolerance) {
                kept = fewer;
                order.remove(k);
            } else {
                k += 1;
            }
        }
        return kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(f: i32, v: f64, e: Ease) -> Key {
        Key { f, v: vec![v], e }
    }

    #[test]
    fn holds_stay_still_and_easings_do_what_they_say() {
        let track = vec![key(0, 0.0, Ease::Auto), key(10, 1.0, Ease::Auto), key(20, 1.0, Ease::Auto), key(30, 0.0, Ease::In), key(40, 1.0, Ease::Auto)];
        for f in 10..=20 {
            assert_eq!(sample(&track, f as f64, false, None), vec![1.0]);
        }
        assert!(sample(&track, 35.0, false, None)[0] < 0.2, "a strike starts slow");
        assert_eq!(sample(&track, 99.0, false, None), vec![1.0]);
    }

    #[test]
    fn a_loop_runs_through_its_seam() {
        let track: Track = (0..=4).map(|k| key(k * 10, (k as f64 * std::f64::consts::FRAC_PI_2).sin(), Ease::Auto)).collect();
        let speed = |f: f64, l| sample(&track, f + 0.01, false, l)[0] - sample(&track, f, false, l)[0];
        assert!(speed(0.0, Some(40)) > 10.0 * speed(0.0, None).abs());
    }

    #[test]
    fn a_recorded_curve_gets_few_keys_and_keeps_its_shape() {
        let track: Track = (0..=60).map(|f| key(f, (f as f64 / 10.0).sin(), Ease::Linear)).collect();
        let few = reduce(&track, false, 0.01);
        assert!(few.len() < 20, "{}", few.len());
        assert!(track.iter().all(|k| apart(&sample(&few, k.f as f64, false, None), &k.v, false) <= 0.01));
    }
}
