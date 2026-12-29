//! An animation being made: its tracks of keys, the pins that hold hands and feet, and where
//! props are. (From Neko Animator, MIT: see NOTICE.md.)

use std::collections::{BTreeMap, BTreeSet};

use super::curve::{Ease, Key, Track, sample, set_key};

/// What a track drives: a bone's rotation, place or size, or a face shape's weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Channel {
    Q,
    P,
    S,
    W,
}

impl Channel {
    pub fn letter(self) -> &'static str {
        match self {
            Channel::Q => "q",
            Channel::P => "p",
            Channel::S => "s",
            Channel::W => "w",
        }
    }
}

/// A track's name: a bone (or a face shape) and what it drives. Written `Hips|q`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id {
    pub node: String,
    pub channel: Channel,
}

impl Id {
    pub fn new(node: &str, channel: Channel) -> Id {
        Id { node: node.to_string(), channel }
    }

    pub fn parse(text: &str) -> Option<Id> {
        let (node, channel) = text.rsplit_once('|')?;
        let channel = match channel {
            "q" => Channel::Q,
            "p" => Channel::P,
            "s" => Channel::S,
            "w" => Channel::W,
            _ => return None,
        };
        Some(Id::new(node, channel))
    }

    pub fn turns(&self) -> bool {
        self.channel == Channel::Q
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}|{}", self.node, self.channel.letter())
    }
}

/// A hand or foot held at one spot in the scene, from `start` up to (not including) `end`.
#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    pub limb: String,
    pub start: i32,
    /// None: until the clip ends.
    pub end: Option<i32>,
    pub pos: [f64; 3],
    pub rot: [f64; 4],
    /// Holds the angle of the hand or foot too.
    pub hold_angle: bool,
    /// Frames to ease into and out of the pin.
    pub ease: i32,
}

/// From frame `f` on, a prop is somewhere else than its usual place: on another bone, or gone.
#[derive(Clone, Debug, PartialEq)]
pub struct Hold {
    pub prop: String,
    pub f: i32,
    pub bone: Option<String>,
    pub at: [f64; 3],
    pub turn: [f64; 3],
}

/// How a picture looks at the character: from which side (degrees round to its left), pixels for
/// each unit of the scene, and where the middle of the floor is in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub view: f64,
    pub scale: f64,
    pub x: f64,
    pub y: f64,
}

/// A picture to pose from, on the frame it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub f: i32,
    /// The picture's file, as the animation file writes it.
    pub file: String,
    pub view: f64,
    pub points: BTreeMap<String, Vec<f64>>,
    pub fit: Option<Fit>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub name: String,
    pub fps: i32,
    /// The last frame.
    pub length: i32,
    pub looping: bool,
    pub tracks: BTreeMap<Id, Track>,
    pub pins: Vec<Pin>,
    pub holds: Vec<Hold>,
    pub pictures: Vec<Picture>,
}

impl Clip {
    pub fn empty(name: &str, fps: i32, length: i32) -> Clip {
        Clip { name: name.into(), fps, length, looping: true, tracks: BTreeMap::new(), pins: vec![], holds: vec![], pictures: vec![] }
    }

    pub fn loop_length(&self) -> Option<i32> {
        self.looping.then_some(self.length)
    }

    pub fn value(&self, id: &Id, f: f64) -> Option<Vec<f64>> {
        self.tracks.get(id).map(|t| sample(t, f, id.turns(), self.loop_length()))
    }

    /// Writes one key. A new track keyed after frame 0 gets its resting value at frame 0 too, so
    /// the first pose made later in the clip moves there instead of replacing the start.
    pub fn write_key(&mut self, id: &Id, f: i32, v: Vec<f64>, rest: Option<Vec<f64>>) {
        let track = self.tracks.entry(id.clone()).or_default();
        if track.is_empty()
            && f > 0
            && let Some(rest) = rest
        {
            set_key(track, 0, rest, None);
        }
        set_key(track, f, v, None);
    }

    /// Every frame with a key.
    pub fn key_frames(&self) -> Vec<i32> {
        self.tracks.values().flatten().map(|k| k.f).collect::<BTreeSet<_>>().into_iter().collect()
    }

    pub fn key_count(&self) -> usize {
        self.tracks.values().map(Vec::len).sum()
    }

    /// Moves every prop change and picture to another frame, or drops it. When two land on one
    /// frame the later one counts.
    pub fn map_holds(&mut self, to: impl Fn(i32) -> Option<i32>) {
        let mut holds: Vec<Hold> = Vec::new();
        for h in std::mem::take(&mut self.holds) {
            if let Some(f) = to(h.f) {
                holds.retain(|x| x.prop != h.prop || x.f != f);
                holds.push(Hold { f, ..h });
            }
        }
        self.holds = holds;
        self.order_holds();
        let mut pictures: Vec<Picture> = Vec::new();
        for p in std::mem::take(&mut self.pictures) {
            if let Some(f) = to(p.f) {
                pictures.retain(|x| x.f != f);
                pictures.push(Picture { f, ..p });
            }
        }
        self.pictures = pictures;
    }

    fn order_holds(&mut self) {
        self.holds.sort_by_key(|h| h.f);
        let mut out: Vec<Hold> = Vec::new();
        for h in std::mem::take(&mut self.holds) {
            // Going where it already is says nothing.
            let same = out.iter().rfind(|x| x.prop == h.prop).is_some_and(|now| now.bone == h.bone && (h.bone.is_none() || (now.at == h.at && now.turn == h.turn)));
            if !same {
                out.push(h);
            }
        }
        self.holds = out;
    }

    /// Where a prop is at a frame, or None for its usual place.
    pub fn hold_at(&self, prop: &str, f: f64) -> Option<&Hold> {
        self.holds.iter().rfind(|h| h.prop == prop && h.f as f64 <= f + 1e-6)
    }

    /// Puts a prop somewhere else from `hold.f` up to `end`; then it's back where it would be.
    pub fn set_hold(&mut self, hold: Hold, end: Option<i32>, usual: Hold) {
        let after = end.filter(|e| *e <= self.length).map(|e| Hold { f: e, ..self.hold_at(&hold.prop, e as f64).cloned().unwrap_or(usual) });
        self.holds.retain(|h| h.prop != hold.prop || h.f < hold.f || after.as_ref().is_some_and(|a| h.f > a.f));
        self.holds.push(hold);
        self.holds.extend(after);
        self.order_holds();
    }

    /// Changes the last frame, dropping keys and pins that would fall outside.
    pub fn set_length(&mut self, length: i32) {
        let n = length.clamp(1, 100_000);
        for t in self.tracks.values_mut() {
            t.retain(|k| k.f <= n);
        }
        self.tracks.retain(|_, t| !t.is_empty());
        self.pins.retain(|p| p.start <= n);
        for p in &mut self.pins {
            p.end = p.end.filter(|e| *e <= n);
        }
        self.length = n;
        self.map_holds(|f| (f <= n).then_some(f));
    }

    /// Changes the frame rate and keeps the timing: a key at one second stays at one second.
    pub fn set_fps(&mut self, fps: i32) {
        let to = fps.clamp(1, 240);
        if to == self.fps {
            return;
        }
        let s = to as f64 / self.fps as f64;
        let at = |f: i32| (f as f64 * s).round() as i32;
        for t in self.tracks.values_mut() {
            let mut next = Track::new();
            for k in std::mem::take(t) {
                set_key(&mut next, at(k.f), k.v, Some(k.e));
            }
            *t = next;
        }
        for p in &mut self.pins {
            p.start = at(p.start);
            p.end = p.end.map(|e| at(e).max(p.start + 1));
        }
        self.length = at(self.length).max(1);
        self.fps = to;
        self.map_holds(|f| Some(at(f)));
    }

    // ---------- pins ----------

    pub fn pin_end(&self, pin: &Pin) -> i32 {
        pin.end.unwrap_or(self.length + 1)
    }

    /// The pin that holds a limb at a frame.
    pub fn pin_at(&self, limb: &str, f: i32) -> Option<usize> {
        self.pins.iter().position(|p| p.limb == limb && f >= p.start && f < self.pin_end(p))
    }

    /// Adds a pin and trims any other pin of the same limb that it runs into.
    pub fn add_pin(&mut self, mut pin: Pin) {
        let next = self.pins.iter().filter(|p| p.limb == pin.limb && p.start > pin.start).map(|p| p.start).min();
        if let Some(next) = next
            && self.pin_end(&pin) > next
        {
            pin.end = Some(next);
        }
        self.pins.retain(|p| p.limb != pin.limb || p.start != pin.start);
        let length = self.length;
        for p in &mut self.pins {
            if p.limb == pin.limb && p.start < pin.start && p.end.unwrap_or(length + 1) > pin.start {
                p.end = Some(pin.start);
            }
        }
        self.pins.push(pin);
        self.pins.sort_by(|a, b| (&a.limb, a.start).cmp(&(&b.limb, b.start)));
    }

    /// 0: the animation decides; 1: fully held.
    pub fn pin_weight(&self, pin: &Pin, f: f64) -> f64 {
        let (start, end) = (pin.start as f64, self.pin_end(pin) as f64);
        let ramp = |x: f64| x * x * (3.0 - 2.0 * x);
        if f >= start && f < end {
            return 1.0;
        }
        let ease = pin.ease as f64;
        if ease <= 0.0 {
            return 0.0;
        }
        if f < start {
            return if f > start - ease { ramp(1.0 - (start - f) / ease) } else { 0.0 };
        }
        if f < end + ease { ramp(1.0 - (f - end) / ease) } else { 0.0 }
    }

    // ---------- between poses ----------

    /// The key poses on both sides of a frame, not counting one on the frame itself.
    pub fn poses_around(&self, f: f64) -> Option<(i32, i32)> {
        let frames = self.key_frames();
        Some((*frames.iter().rfind(|k| (**k as f64) < f)?, *frames.iter().find(|k| (**k as f64) > f)?))
    }

    /// Keys a pose between the two around it: 0 is the one before, 1 the one after. Below 0 it
    /// winds up a little further back, above 1 it goes past.
    pub fn in_between(&mut self, f: i32, w: f64) {
        let Some((from, to)) = self.poses_around(f as f64) else { return };
        let looped = self.loop_length();
        for (id, track) in &mut self.tracks {
            let rest: Track = track.iter().filter(|k| k.f != f).cloned().collect();
            if rest.is_empty() {
                continue;
            }
            let quat = id.turns();
            let (a, b) = (sample(&rest, from as f64, quat, looped), sample(&rest, to as f64, quat, looped));
            // What stands still between the two poses needs no key.
            if rest.len() == track.len() && super::curve::same_value(&a, &b, quat) {
                continue;
            }
            // The way out of the new pose is the way that led here.
            let e = super::curve::key_index_at(track, f as f64).map(|i| track[i].e);
            set_key(track, f, super::curve::blend_value(&a, &b, w, quat), e);
        }
    }

    /// Shapes the time between the poses around a frame.
    pub fn ease_at(&mut self, f: i32, e: Ease) {
        for t in self.tracks.values_mut() {
            if let Some(i) = super::curve::key_index_at(t, f as f64)
                && i + 1 < t.len()
            {
                t[i].e = e;
            }
        }
    }

    /// Makes the end meet the start.
    pub fn close_loop(&mut self) {
        let length = self.length;
        for t in self.tracks.values_mut().filter(|t| t.len() > 1) {
            let v = if t[0].f == 0 { t[0].v.clone() } else { t[t.len() - 1].v.clone() };
            set_key(t, length, v, None);
        }
    }

    /// Keeps only the frames from `from` to `to`.
    pub fn cut(&mut self, from: i32, to: i32) -> Result<(), String> {
        if to - from < 1 {
            return Err("Keep at least two frames.".into());
        }
        let looped = self.loop_length();
        for (id, t) in &mut self.tracks {
            let mut next: Track = t.iter().filter(|k| k.f >= from && k.f <= to).map(|k| Key { f: k.f - from, ..k.clone() }).collect();
            // Where a curve is cut through, every frame gets a key, so it keeps its shape.
            let mut fill = |a: i32, b: i32| {
                for f in a.max(from)..=b.min(to) {
                    if !next.iter().any(|k| k.f == f - from) {
                        set_key(&mut next, f - from, sample(t, f as f64, id.turns(), looped), Some(Ease::Linear));
                    }
                }
            };
            if t.len() > 1 {
                if !t.iter().any(|k| k.f == from) {
                    fill(from, t.iter().find(|k| k.f > from).map_or(from, |k| k.f));
                }
                if !t.iter().any(|k| k.f == to) {
                    fill(t.iter().rfind(|k| k.f < to).map_or(to, |k| k.f), to);
                }
            }
            if next.is_empty() {
                next.push(Key { f: 0, ..t[0].clone() });
            }
            *t = next;
        }
        self.pins.retain(|p| p.start <= to && p.end.is_none_or(|e| e > from));
        for p in &mut self.pins {
            p.start = (p.start - from).max(0);
            p.end = p.end.filter(|e| *e <= to).map(|e| e - from);
        }
        self.length = to - from;
        self.looping = false;
        // Whatever was in hand at the first frame that's kept still is.
        self.map_holds(|f| (f <= to).then_some((f - from).max(0)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip() -> Clip {
        let mut c = Clip::empty("a", 30, 60);
        let id = Id::new("Hips", Channel::P);
        c.write_key(&id, 30, vec![0.0, 1.0, 0.0], Some(vec![0.0; 3]));
        c.write_key(&id, 60, vec![0.0, 0.0, 0.0], None);
        c
    }

    fn pin(start: i32, end: Option<i32>) -> Pin {
        Pin { limb: "left-foot".into(), start, end, pos: [0.0; 3], rot: [0.0, 0.0, 0.0, 1.0], hold_angle: true, ease: 4 }
    }

    #[test]
    fn the_frame_rate_keeps_the_timing() {
        let mut c = clip();
        c.add_pin(pin(10, Some(20)));
        c.set_fps(60);
        assert_eq!((c.length, c.key_frames()), (120, vec![0, 60, 120]));
        assert_eq!((c.pins[0].start, c.pins[0].end), (20, Some(40)));
    }

    #[test]
    fn pins_of_one_limb_never_overlap() {
        let mut c = clip();
        c.add_pin(pin(0, None));
        c.add_pin(pin(20, None));
        c.add_pin(pin(10, None));
        let spans: Vec<_> = c.pins.iter().map(|p| (p.start, p.end)).collect();
        assert_eq!(spans, vec![(0, Some(10)), (10, Some(20)), (20, None)]);
        assert_eq!(c.pin_weight(&c.pins[2], 19.0), 0.84375);
        assert_eq!(c.pin_at("left-foot", 15), Some(1));
    }

    #[test]
    fn a_cut_keeps_the_shape() {
        let mut c = clip();
        let id = Id::new("Hips", Channel::P);
        let want = c.value(&id, 20.0).unwrap();
        c.cut(10, 40).unwrap();
        assert_eq!(c.length, 30);
        assert!((c.value(&id, 10.0).unwrap()[1] - want[1]).abs() < 1e-9);
    }
}
