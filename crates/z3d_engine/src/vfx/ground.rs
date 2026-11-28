//! The ground field: what effects leave on the floor, after Ultra Elements' GroundField. Two
//! sets of channels over a square of the floor:
//! - A: heat, char, wet, frost;
//! - B: crack, acid, corruption, glow.
//!
//! Every frame the field reacts:
//! - heat diffuses and fades, dries water and melts frost, and chars dry stone;
//! - frost grows in dendrites (a snowflake rule), cracks run along a vein network, and
//!   corruption spreads as a lobed stain;
//! - acid creeps, glow fades fast, and holy glow burns corruption away.
//!
//! Frost, crack and corruption above 1 are potential: how far their front can still reach.
//!
//! Effects [`splat`](GroundField::splat) onto it, with one of the patterns radial, lichtenberg,
//! ring, noise or line. They read it back with [`at`](GroundField::at). An overlay drawn over
//! the game's own floor (`ground.wesl`) shows it: scorch, puddles, hoarfrost, cracks, crater
//! fractures, fissure vents, acid stains, corruption veins, glowing heat and holy light.
//!
//! The field runs on the CPU. Each frame it steps only the areas that splats keep live (up to 4
//! boxes), plus one of 32 rotating row bands, which carries the slow decays everywhere else. It
//! is drawn from one RGBA16F texture, [`GroundField::texture`]: A in its top half, B in its
//! bottom half (`ground_field.wesl` reads it).
//!
//! ```ignore
//! fx.ground.splat(Splat { x: 2.0, z: -1.0, radius: 1.5, heat: 0.6, char: 0.4, ..default() });
//! fx.ground.splat(Splat { pattern: Pattern::Line, x, z, x2, z2, width: 0.3, crack: 2.0, heat: 0.8, ..default() });
//! let [heat, char, wet, frost, crack, acid, corruption, glow] = fx.ground.at(x, z);
//! ```

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

use super::shapes::{FxBlend, FxShapes, ShapeDesc, ShapeId};

/// Splats a frame can take (more are dropped, as the original's).
pub const MAX_SPLATS: usize = 16;
const MAX_REGIONS: usize = 32;
const MAX_BOXES: usize = 4;
const BANDS: usize = 32;
const STONE_SIZE: u32 = 256;

/// The overlay's shader.
pub const SHADER: &str = "embedded://z3d_engine/vfx/ground.wesl";

/// How a splat lies on the floor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Pattern {
    /// A soft, ragged disc.
    #[default]
    Radial,
    /// Branching channels out from the centre (lightning burns).
    Lichtenberg,
    /// A ring at `radius`, `width` wide (`lobe` > 0: wandering and broken).
    Ring,
    /// Noisy patches inside the radius.
    Noise,
    /// A jagged band from (x, z) to (x2, z2), `width` half-wide, tapered at its ends.
    Line,
}

impl Pattern {
    /// The original's pattern names (anything else is radial, as there).
    pub fn from_name(name: &str) -> Pattern {
        match name {
            "lichtenberg" => Pattern::Lichtenberg,
            "ring" => Pattern::Ring,
            "noise" => Pattern::Noise,
            "line" => Pattern::Line,
            _ => Pattern::Radial,
        }
    }
}

/// What a splat leaves. Amounts add (heat, char, wet, acid, glow) or raise the potential
/// (frost, crack, corruption: the front reaches about `amount / drop` metres; negative erases).
#[derive(Clone, Debug, PartialEq)]
pub struct Splat {
    pub x: f32,
    pub z: f32,
    pub radius: f32,
    pub heat: f32,
    pub char: f32,
    pub wet: f32,
    pub frost: f32,
    pub crack: f32,
    pub acid: f32,
    pub corruption: f32,
    pub glow: f32,
    pub pattern: Pattern,
    /// Its noise (NaN: a fresh one).
    pub seed: f32,
    /// Radians the pattern turns.
    pub angle: f32,
    /// A line's far end (NaN: the start).
    pub x2: f32,
    pub z2: f32,
    /// A line's half width or a ring's width, in metres (0: radius for a line, 0.18 x radius
    /// for a ring).
    pub width: f32,
    /// How much a ring wanders and breaks.
    pub lobe: f32,
}

impl Default for Splat {
    fn default() -> Self {
        Splat { x: 0.0, z: 0.0, radius: 1.0, heat: 0.0, char: 0.0, wet: 0.0, frost: 0.0, crack: 0.0, acid: 0.0, corruption: 0.0, glow: 0.0, pattern: Pattern::Radial, seed: f32::NAN, angle: 0.0, x2: f32::NAN, z2: f32::NAN, width: 0.0, lobe: 0.0 }
    }
}

/// The field's rates (world units, seconds), as the original's tuning.
#[derive(Clone, Debug, Reflect)]
pub struct GroundParams {
    pub heat_tau: f32,
    pub heat_diffusion: f32,
    pub char_rate: f32,
    pub char_tau: f32,
    pub evaporation: f32,
    pub wet_tau: f32,
    pub melt: f32,
    pub frost_tau: f32,
    pub frost_speed: f32,
    pub frost_drop: f32,
    pub frost_threshold: f32,
    pub frost_water_drop: f32,
    pub crack_speed: f32,
    pub crack_drop: f32,
    pub crack_tau: f32,
    pub corruption_speed: f32,
    pub corruption_drop: f32,
    pub corruption_tau: f32,
    pub acid_tau: f32,
    pub acid_spread: f32,
    pub glow_tau: f32,
    pub cleanse: f32,
}

impl Default for GroundParams {
    fn default() -> Self {
        GroundParams {
            heat_tau: 2.5,
            heat_diffusion: 0.012,
            char_rate: 1.4,
            char_tau: 25.0,
            evaporation: 0.9,
            wet_tau: 45.0,
            melt: 1.2,
            frost_tau: 7.0,
            frost_speed: 1.6,
            frost_drop: 0.4,
            frost_threshold: 0.88,
            frost_water_drop: 0.2,
            crack_speed: 4.0,
            crack_drop: 0.6,
            crack_tau: 9.0,
            corruption_speed: 1.1,
            corruption_drop: 0.4,
            corruption_tau: 14.0,
            acid_tau: 14.0,
            acid_spread: 0.0015,
            glow_tau: 1.0,
            cleanse: 1.5,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Region {
    x0: f32,
    z0: f32,
    x1: f32,
    z1: f32,
    until: f32,
}

/// A texel rect [x0, y0, x1, y1).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Rect {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

impl Rect {
    fn area(&self) -> usize {
        (self.x1.saturating_sub(self.x0)) * (self.y1.saturating_sub(self.y0))
    }
    fn union(&self, o: &Rect) -> Rect {
        Rect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
    fn empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
}

/// A splat as the step reads it.
#[derive(Clone, Copy)]
struct Queued {
    x: f32,
    z: f32,
    radius: f32,
    pattern: Pattern,
    a: Vec4,
    b: Vec4,
    seed: f32,
    angle: f32,
    x2: f32,
    z2: f32,
    width: f32,
    lobe: f32,
}

/// The ground field (a resource). See the module's docs.
#[derive(Resource)]
pub struct GroundField {
    /// The field's centre on the floor (x, z).
    center: Vec2,
    /// Metres across.
    size: f32,
    /// Texels across.
    n: usize,
    /// The floor's height (the overlay lies just above it).
    pub height: f32,
    /// Draw the overlay.
    pub visible: bool,
    pub params: GroundParams,
    a: Vec<Vec4>,
    b: Vec<Vec4>,
    /// r frost needles, g crack veins, b corruption veins, a tileable fbm.
    mask: Vec<Vec4>,
    scratch_a: Vec<Vec4>,
    scratch_b: Vec<Vec4>,
    stamp: Vec<u32>,
    frame: u32,
    queued: Vec<Queued>,
    regions: [Region; MAX_REGIONS],
    band: usize,
    band_dt: [f32; BANDS],
    time: f32,
    seed: f32,
    splat_seed: u32,
    /// Texels that may hold something (rows and columns); the bands skip the rest.
    live: Option<Rect>,
    live_seen: bool,
    /// Rows changed since the last upload.
    dirty: Option<(usize, usize)>,
    /// Craters (x, z, radius, strength fading with the cracks): where heavy radial cracks
    /// landed; the overlay draws fractures radiating from them.
    pub craters: [Vec4; 4],
    /// Hot line cracks (fissure vents): (x, z, x2, z2) and (half width, strength, seed, -).
    pub fissures: [(Vec4, Vec4); 4],
    texture: Option<Handle<Image>>,
    stone: Option<Handle<Image>>,
    shape: Option<ShapeId>,
    rebuild: bool,
}

impl Default for GroundField {
    fn default() -> Self {
        GroundField::new(Vec2::ZERO, 40.0, 512)
    }
}

impl GroundField {
    /// A field `size` metres across centred on `center`, `resolution` texels across (the original:
    /// 40 m at 512 to 2048; 512 is 8 cm texels).
    pub fn new(center: Vec2, size: f32, resolution: usize) -> GroundField {
        let n = resolution.max(8);
        GroundField {
            center,
            size,
            n,
            height: 0.0,
            visible: true,
            params: GroundParams::default(),
            a: vec![Vec4::ZERO; n * n],
            b: vec![Vec4::ZERO; n * n],
            mask: bake_mask(n, center - Vec2::splat(size * 0.5), size),
            scratch_a: Vec::new(),
            scratch_b: Vec::new(),
            stamp: vec![0; n * n],
            frame: 0,
            queued: Vec::new(),
            regions: [Region { until: -1.0, ..default() }; MAX_REGIONS],
            band: 0,
            band_dt: [0.0; BANDS],
            time: 0.0,
            seed: 0.0,
            splat_seed: 0,
            live: None,
            live_seen: false,
            dirty: Some((0, n)),
            craters: [Vec4::ZERO; 4],
            fissures: [(Vec4::ZERO, Vec4::ZERO); 4],
            texture: None,
            stone: None,
            shape: None,
            rebuild: false,
        }
    }

    /// Moves and resizes the field (it starts empty again).
    pub fn set_area(&mut self, center: Vec2, size: f32, resolution: usize) {
        let keep = (self.texture.clone(), self.stone.clone(), self.shape, self.height, self.visible, self.params.clone());
        *self = GroundField::new(center, size, resolution);
        (self.texture, self.stone, self.shape, self.height, self.visible, self.params) = keep;
        self.rebuild = true;
    }

    /// The field's corner (min x, min z).
    pub fn min(&self) -> Vec2 {
        self.center - Vec2::splat(self.size * 0.5)
    }

    pub fn size(&self) -> f32 {
        self.size
    }

    /// Texels across.
    pub fn resolution(&self) -> usize {
        self.n
    }

    /// (min x, min z, size, 1 / size): what `ground_field.wesl`'s `ground_uv` takes.
    pub fn rect(&self) -> Vec4 {
        let m = self.min();
        Vec4::new(m.x, m.y, self.size, 1.0 / self.size)
    }

    /// The field as a texture (A over B; see the module's docs), once it's set up.
    pub fn texture(&self) -> Option<&Handle<Image>> {
        self.texture.as_ref()
    }

    /// The stone noise the overlay reads (256² RGBA8, repeating, mipmapped: r and g fbm at 4
    /// cells a tile, a fbm at 32), once it's set up. Other shapes can borrow it.
    pub fn stone(&self) -> Option<&Handle<Image>> {
        self.stone.as_ref()
    }

    /// Empties the field.
    pub fn clear(&mut self) {
        self.a.fill(Vec4::ZERO);
        self.b.fill(Vec4::ZERO);
        self.queued.clear();
        self.craters = [Vec4::ZERO; 4];
        self.fissures = [(Vec4::ZERO, Vec4::ZERO); 4];
        for r in &mut self.regions {
            r.until = -1.0;
        }
        self.live = None;
        self.dirty = Some((0, self.n));
    }

    /// Queues a splat for the next step (up to 16 a frame; false when it's dropped).
    pub fn splat(&mut self, s: Splat) -> bool {
        if self.queued.len() >= MAX_SPLATS {
            return false;
        }
        let seed = if s.seed.is_nan() {
            self.splat_seed = super::noise::pcg(self.splat_seed.wrapping_add(0x9e37_79b9));
            (self.splat_seed % 10_000) as f32 / 100.0
        } else {
            s.seed
        };
        let x2 = if s.x2.is_nan() { s.x } else { s.x2 };
        let z2 = if s.z2.is_nan() { s.z } else { s.z2 };
        let width = if s.width != 0.0 {
            s.width
        } else if s.pattern == Pattern::Line {
            s.radius
        } else {
            s.radius * 0.18
        };
        self.queued.push(Queued { x: s.x, z: s.z, radius: s.radius, pattern: s.pattern, a: Vec4::new(s.heat, s.char, s.wet, s.frost), b: Vec4::new(s.crack, s.acid, s.corruption, s.glow), seed: seed.rem_euclid(100.0), angle: s.angle, x2, z2, width, lobe: s.lobe });
        if s.pattern == Pattern::Radial && s.crack >= 2.0 {
            let mut i = 0;
            for j in 1..4 {
                if self.craters[j].w < self.craters[i].w {
                    i = j;
                }
            }
            self.craters[i] = Vec4::new(s.x, s.z, s.radius, s.crack);
        }
        if s.pattern == Pattern::Line && s.crack >= 1.5 && s.heat > 0.1 && width >= 0.25 {
            // a growing vent re-splats from the same start every frame: update its slot, else the weakest
            let mut found = None;
            let mut weakest = 0;
            for j in 0..4 {
                let (a, b) = self.fissures[j];
                if b.y > 0.0 && (a.x - s.x).abs() < 0.05 && (a.y - s.z).abs() < 0.05 {
                    found = Some(j);
                }
                if b.y < self.fissures[weakest].1.y {
                    weakest = j;
                }
            }
            let i = found.unwrap_or_else(|| {
                self.fissures[weakest].1 = Vec4::ZERO;
                weakest
            });
            let old = self.fissures[i].1;
            self.fissures[i] = (Vec4::new(s.x, s.z, x2, z2), Vec4::new(width.max(old.x), s.crack.max(old.y), seed.rem_euclid(97.0), 0.0));
        }
        // the area its effects live in: its footprint plus how far fronts and heat can travel,
        // for as long as they keep moving (afterwards the bands carry the slow decay)
        let p = &self.params;
        let ext = if s.pattern == Pattern::Line { width * 2.5 } else { s.radius * 1.6 };
        let reach = (s.frost / p.frost_drop).max(s.crack / p.crack_drop).max(s.corruption / p.corruption_drop).max(0.0);
        let mut life = 0.5f32;
        if s.heat > 0.0 {
            life = life.max(3.0 * p.heat_tau);
        }
        if s.glow > 0.0 {
            life = life.max(3.0 * p.glow_tau);
        }
        if s.frost > 0.0 {
            life = life.max(reach / p.frost_speed * 1.5 + 1.0);
        }
        if s.crack > 0.0 {
            life = life.max(reach / p.crack_speed * 1.5 + 1.0);
        }
        if s.corruption > 0.0 {
            life = life.max(reach / p.corruption_speed * 2.0 + 1.0);
        }
        let life = life.min(20.0);
        let m = ext + reach + if s.heat > 0.0 { 0.6 } else { 0.1 };
        self.region(s.x.min(x2) - m, s.z.min(z2) - m, s.x.max(x2) + m, s.z.max(z2) + m, life);
        true
    }

    /// Keeps an area stepped every frame for `seconds` (where something keeps changing it).
    pub fn touch(&mut self, x: f32, z: f32, radius: f32, seconds: f32) {
        self.region(x - radius, z - radius, x + radius, z + radius, seconds);
    }

    fn region(&mut self, mut x0: f32, mut z0: f32, mut x1: f32, mut z1: f32, seconds: f32) {
        let time = self.time;
        let mut until = time + seconds;
        let slot = match self.regions.iter().position(|q| q.until < time) {
            Some(i) => i,
            None => {
                // all live: merge into the soonest-expiring one (a superset, still correct)
                let i = (0..MAX_REGIONS).min_by(|&a, &b| self.regions[a].until.total_cmp(&self.regions[b].until)).unwrap();
                let r = self.regions[i];
                x0 = x0.min(r.x0);
                z0 = z0.min(r.z0);
                x1 = x1.max(r.x1);
                z1 = z1.max(r.z1);
                until = until.max(r.until);
                i
            }
        };
        self.regions[slot] = Region { x0, z0, x1, z1, until };
    }

    /// The field at (x, z): heat, char, wet, frost, crack, acid, corruption, glow (zeros off it).
    pub fn at(&self, x: f32, z: f32) -> [f32; 8] {
        let n = self.n;
        let m = self.min();
        let fx = (x - m.x) / self.size * n as f32 - 0.5;
        let fz = (z - m.y) / self.size * n as f32 - 0.5;
        if fx < -0.5 || fz < -0.5 || fx > n as f32 - 0.5 || fz > n as f32 - 0.5 {
            return [0.0; 8];
        }
        let x0 = fx.floor().clamp(0.0, (n - 1) as f32) as usize;
        let z0 = fz.floor().clamp(0.0, (n - 1) as f32) as usize;
        let (x1, z1) = ((x0 + 1).min(n - 1), (z0 + 1).min(n - 1));
        let (tx, tz) = ((fx - x0 as f32).clamp(0.0, 1.0), (fz - z0 as f32).clamp(0.0, 1.0));
        let lerp = |f: &Vec<Vec4>| {
            let top = f[z0 * n + x0].lerp(f[z0 * n + x1], tx);
            let bottom = f[z1 * n + x0].lerp(f[z1 * n + x1], tx);
            top.lerp(bottom, tz)
        };
        let (a, b) = (lerp(&self.a), lerp(&self.b));
        [a.x, a.y, a.z, a.w, b.x, b.y, b.z, b.w]
    }

    /// Moves the field on by `dt` seconds.
    pub fn step(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        self.time += dt;
        let cd = (-dt / self.params.crack_tau).exp();
        for c in &mut self.craters {
            c.w *= cd;
        }
        for f in &mut self.fissures {
            f.1.y *= cd;
        }
        let boxes = self.cluster();
        for b in &boxes {
            self.grow_live(*b);
        }
        for d in &mut self.band_dt {
            *d += dt;
        }
        let fast = self.factors(dt, false);
        let band_dt = self.band_dt[self.band];
        let slow = self.factors(band_dt, true);
        self.band_dt[self.band] = 0.0;
        self.seed = (self.seed + 1.0) % 4096.0;
        self.frame = self.frame.wrapping_add(1);
        if self.frame == 0 {
            self.stamp.fill(0);
            self.frame = 1;
        }
        let queued = std::mem::take(&mut self.queued);
        for b in &boxes {
            self.step_rect(*b, &fast, &queued, true);
        }
        let n = self.n;
        let h = n / BANDS;
        let (y0, y1) = (self.band * h, if self.band == BANDS - 1 { n } else { (self.band + 1) * h });
        if self.band == 0 {
            // a whole cycle found nothing: the field is empty
            if !self.live_seen && boxes.is_empty() {
                self.live = None;
            }
            self.live_seen = false;
        }
        if let Some(live) = self.live {
            let band = Rect { x0: live.x0, y0: y0.max(live.y0), x1: live.x1, y1: y1.min(live.y1) };
            if !band.empty() {
                self.step_rect(band, &slow, &[], false);
            }
        }
        self.band = (self.band + 1) % BANDS;
    }

    fn grow_live(&mut self, r: Rect) {
        self.live = Some(self.live.map_or(r, |l| l.union(&r)));
    }

    /// Live regions -> up to 4 texel boxes, as the original clusters them.
    fn cluster(&self) -> Vec<Rect> {
        let n = self.n;
        let s = n as f32 / self.size;
        let m = self.min();
        let mut boxes: Vec<Rect> = Vec::new();
        for r in &self.regions {
            if r.until < self.time {
                continue;
            }
            let c = |v: f32| (v.round().max(0.0) as usize).min(n);
            let q = Rect { x0: c((r.x0 - m.x) * s), y0: c((r.z0 - m.y) * s), x1: c((r.x1 - m.x) * s), y1: c((r.z1 - m.y) * s) };
            if q.empty() {
                continue;
            }
            let full = boxes.len() == MAX_BOXES;
            let mut best = None;
            let mut extra = i64::MAX;
            for (i, b) in boxes.iter().enumerate() {
                let e = b.union(&q).area() as i64 - b.area() as i64 - q.area() as i64;
                if (e < 0 || full) && e < extra {
                    best = Some(i);
                    extra = e;
                }
            }
            match best {
                Some(i) => boxes[i] = boxes[i].union(&q),
                None => boxes.push(q),
            }
        }
        let mut i = 0;
        while i < boxes.len() {
            let mut j = i + 1;
            while j < boxes.len() {
                let u = boxes[i].union(&boxes[j]);
                if u.area() < boxes[i].area() + boxes[j].area() {
                    boxes[i] = u;
                    boxes.swap_remove(j);
                    j = i + 1;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        boxes
    }

    /// Per-step factors for a step of `dt` (the original's uK layout).
    fn factors(&self, dt: f32, band: bool) -> [Vec4; 7] {
        let p = &self.params;
        let dx = self.size / self.n as f32;
        let adv = dt / dx;
        let decay = |tau: f32| (-dt / tau).exp();
        let k1 = Vec4::new(p.evaporation * dt, decay(p.wet_tau), p.melt * dt, decay(p.frost_tau));
        let k3 = Vec4::new((p.crack_speed * adv).min(1.0), p.crack_drop * dx, decay(p.crack_tau), decay(p.acid_tau));
        let k4 = Vec4::new((p.corruption_speed * adv).min(1.0), p.corruption_drop * dx, decay(p.corruption_tau), decay(p.glow_tau));
        [
            Vec4::new(decay(p.heat_tau), (p.heat_diffusion * dt / (dx * dx)).min(0.2), p.char_rate * dt, decay(p.char_tau)),
            k1,
            Vec4::new((p.frost_speed * adv).min(1.0), p.frost_drop * dx, p.frost_threshold, p.frost_water_drop),
            k3,
            k4,
            Vec4::new((p.acid_spread * dt / (dx * dx)).min(0.2), 1.0, p.cleanse * dt, dt),
            if band { Vec4::new(k1.w, k3.z, k4.z, 0.0) } else { Vec4::new(1.0, 1.0, 1.0, 0.0) },
        ]
    }

    /// Mask channel a, bilinear and repeating, at uv (one unit across the field).
    fn mask_a(&self, uv: Vec2) -> f32 {
        sample_repeat(&self.mask, self.n, uv, |v| v.w)
    }

    /// Smooth tileable noise from the mask's fbm; x in noise cells (60 across the field).
    fn snoise(&self, x: Vec2) -> f32 {
        self.mask_a(x * (1.0 / 60.0))
    }

    /// Coverage of splat `s` at world xz `w`.
    fn splat_shape(&self, s: &Queued, w: Vec2) -> f32 {
        let big_r = s.radius;
        let seed = s.seed;
        let (sa, ca) = s.angle.sin_cos();
        let d = (w - Vec2::new(s.x, s.z)) / big_r;
        let nd = Vec2::new(ca * d.x - sa * d.y, sa * d.x + ca * d.y);
        let r = nd.length();
        let n = self.snoise(nd * 3.0 + seed * 7.31);
        let mut m = 0.0;
        if s.pattern == Pattern::Line {
            let o = Vec2::new(s.x, s.z);
            let ab = Vec2::new(s.x2, s.z2) - o;
            let q = w - o;
            let len = ab.length().max(1e-3);
            let t = ab / len;
            let along = q.dot(t);
            let off = q.dot(Vec2::new(-t.y, t.x)) + (self.snoise(Vec2::new(along * 2.2, seed * 7.31)) - 0.5) * s.width * 3.0;
            let h = (along / len).clamp(0.0, 1.0);
            let hw = s.width * (0.35 + 0.65 * (h.min(1.0 - h) * 6.0).clamp(0.0, 1.0).sqrt());
            m = smoothstep(hw, hw * 0.2, off.abs()) * (0.7 + 0.3 * self.snoise(w * 9.0 + seed)) * step(-hw, along) * step(along, len + hw);
        } else if r < 1.6 {
            match s.pattern {
                Pattern::Radial => m = smoothstep(1.0, 0.35, r + (n - 0.5) * 0.45) * (0.65 + 0.5 * n),
                Pattern::Ring => {
                    let cs = nd / r.max(1e-3);
                    let lob = (self.snoise(cs * 1.4 + seed * 3.7) - 0.5) * 3.0 * s.lobe;
                    let x = (r - 1.0 - lob) * big_r / s.width + (n - 0.5) * 1.2;
                    m = (-x * x * 2.0).exp() * (0.6 + 0.6 * n) * mix(1.0, smoothstep(0.3, 0.55, self.snoise(cs * 2.7 + seed * 1.9)), (s.lobe * 3.0).min(1.0));
                }
                Pattern::Noise => m = smoothstep(1.0, 0.6, r) * smoothstep(0.45, 0.62, self.snoise(nd * 2.2 + seed * 3.1 + 0.5) + (1.0 - r) * 0.15),
                _ => {
                    // lichtenberg: polar ridged noise stretched along the radius; each octave
                    // doubles the channels, starts further out and only shows near its parent
                    let th = nd.y.atan2(nd.x) / std::f32::consts::TAU + 0.5;
                    let lr = r.max(0.03).ln();
                    let mut near = 1.0;
                    for o in 0..4 {
                        let fo = o as f32;
                        let k = 7.0 * (1 << o) as f32;
                        let warp = (self.snoise(nd * (1.5 + fo) + seed + fo * 3.3) - 0.5) * (0.25 / k + 0.02);
                        let ridge = 1.0 - (vnoise_p(Vec2::new((th + warp) * k, lr * 0.6 + seed * 13.0 + fo * 5.1), k, 0.0) * 2.0 - 1.0).abs();
                        let reach = smoothstep(0.05 + fo * 0.12, 0.15 + fo * 0.15, r);
                        m = f32::max(m, ridge.powf((30.0 + fo * 12.0) * (0.5 + 1.5 * r)) * near * reach * (1.0 - fo * 0.1));
                        near *= smoothstep(0.2, 0.6, ridge);
                    }
                    let core = smoothstep(0.32, 0.0, r + (n - 0.5) * 0.3);
                    m = core.max(m) * smoothstep(1.0, 0.55, r + (n - 0.5) * 0.3);
                }
            }
        }
        m
    }

    /// Steps the texels of `rect` not yet stepped this frame, reading a snapshot of it (and a
    /// texel round it), so each reads its neighbours' values from before the step.
    fn step_rect(&mut self, rect: Rect, k: &[Vec4; 7], splats: &[Queued], fast: bool) {
        let n = self.n;
        let sx0 = rect.x0.saturating_sub(1);
        let sy0 = rect.y0.saturating_sub(1);
        let sx1 = (rect.x1 + 1).min(n);
        let sy1 = (rect.y1 + 1).min(n);
        let sw = sx1 - sx0;
        let mut sa = std::mem::take(&mut self.scratch_a);
        let mut sb = std::mem::take(&mut self.scratch_b);
        sa.clear();
        sb.clear();
        for y in sy0..sy1 {
            sa.extend_from_slice(&self.a[y * n + sx0..y * n + sx1]);
            sb.extend_from_slice(&self.b[y * n + sx0..y * n + sx1]);
        }
        let at = |f: &Vec<Vec4>, x: usize, y: usize| f[(y - sy0) * sw + (x - sx0)];
        let hi = n - 1;
        let (k0, k1, k2, k3, k4, k5, k6) = (k[0], k[1], k[2], k[3], k[4], k[5], k[6]);
        let min = self.min();
        let texel = self.size / n as f32;
        let mut any = false;
        let frame = self.frame;
        for y in rect.y0..rect.y1 {
            for x in rect.x0..rect.x1 {
                let i = y * n + x;
                if self.stamp[i] == frame {
                    continue;
                }
                self.stamp[i] = frame;
                let a = at(&sa, x, y);
                let b = at(&sb, x, y);
                if !fast && a == Vec4::ZERO && b == Vec4::ZERO {
                    // nothing here, and nothing a neighbour could spread in this step matters
                    // unless a neighbour holds something
                    let (xl, xr, yd, yu) = (x.saturating_sub(1), (x + 1).min(hi), y.saturating_sub(1), (y + 1).min(hi));
                    let empty = [(xl, y), (xr, y), (x, yd), (x, yu)].iter().all(|&(px, py)| at(&sa, px, py) == Vec4::ZERO && at(&sb, px, py) == Vec4::ZERO);
                    if empty {
                        continue;
                    }
                }
                let (pl, pr, pd, pu) = ((x.saturating_sub(1), y), ((x + 1).min(hi), y), (x, y.saturating_sub(1)), (x, (y + 1).min(hi)));
                let (al, ar, ad, au) = (at(&sa, pl.0, pl.1), at(&sa, pr.0, pr.1), at(&sa, pd.0, pd.1), at(&sa, pu.0, pu.1));
                let (bl, br, bd, bu) = (at(&sb, pl.0, pl.1), at(&sb, pr.0, pr.1), at(&sb, pd.0, pd.1), at(&sb, pu.0, pu.1));
                let fdl = at(&sa, pl.0, pd.1).w;
                let fdr = at(&sa, pr.0, pd.1).w;
                let ful = at(&sa, pl.0, pu.1).w;
                let fur = at(&sa, pr.0, pu.1).w;
                let mask = self.mask[i];
                let fc = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let w = min + fc * texel;
                let rnd = hash33(Vec3::new(fc.x, fc.y, self.seed));

                let (mut heat, mut chr, mut wet, mut frost) = (a.x, a.y, a.z, a.w);
                let (mut crack, mut acid, mut corr, mut glow) = (b.x, b.y, b.z, b.w);
                let f_vis = frost.min(1.0);

                // heat: diffusion, decay, water evaporates (cooling), frost melts to wet
                heat += (al.x + ar.x + ad.x + au.x - 4.0 * heat) * k0.y;
                heat *= k0.x;
                let evap = wet.min(k1.x * heat);
                wet -= evap;
                heat -= evap * 0.35;
                if heat > 0.05 {
                    frost = frost.min(1.0);
                }
                let melt = frost.min(k1.z * heat);
                frost -= melt;
                wet += melt;
                heat = (heat - melt * 0.5).max(0.0);
                // char grows where hot and dry, then fades
                chr += k0.z * smoothstep(0.15, 0.7, heat) * (1.0 - wet.min(1.0));
                chr *= k0.w;
                wet *= k1.y;

                // frost front: dendrite tips advance at full rate, flat fronts rarely
                let frozen_n = [al.w, ar.w, ad.w, au.w, fdl, fdr, ful, fur].iter().map(|&v| step(0.2, v)).sum::<f32>();
                let f_max = al.w.max(ar.w).max(ad.w.max(au.w)).max(fdl.max(fdr).max(ful.max(fur)) - k2.y * 0.414);
                let on_water = wet > 0.3;
                let f_gate = if on_water || frost > 0.2 {
                    1.0
                } else {
                    step(k2.z, mask.x) * if frozen_n < 1.5 { 1.0 } else if frozen_n < 2.5 { 0.02 } else { 0.001 }
                };
                let f_reach = if on_water { k2.w } else { 0.55 + 1.05 * self.mask_a(w * (1.0 / 150.0)) };
                let f_grow = f_max * k6.x - k2.y * f_reach;
                let f_old = f_vis;
                frost *= k1.w;
                frost = frost.max(f_grow * step(rnd.x, k2.x * f_gate) * step(heat, 0.05));
                wet += (f_old - frost.min(1.0)).max(0.0) * 0.8 * step(heat, 0.05);

                // crack front along the vein network
                let c_max = bl.x.max(br.x).max(bd.x.max(bu.x));
                crack *= k3.z;
                crack = crack.max((c_max * k6.y - k3.y) * step(rnd.y, k3.x * step(0.45, mask.y)));

                // corruption: a lobed stain, faster where the fbm is high; holy glow burns it
                let v_max = bl.z.max(br.z).max(bd.z.max(bu.z));
                corr *= k4.z;
                let v_gate = 0.15 + 0.85 * mask.w * mask.w;
                corr = corr.max((v_max * k6.z - k4.y) * step(rnd.z, k4.x * v_gate));
                corr = (corr - k5.z * glow).max(0.0);

                // acid: slow decay, slight spread; glow: fast decay
                acid += (bl.y + br.y + bd.y + bu.y - 4.0 * acid) * k5.x;
                acid *= k3.w;
                glow *= k4.w;

                let mut na = Vec4::new(heat, chr, wet, frost);
                let mut nb = Vec4::new(crack, acid, corr, glow);
                if fast {
                    for s in splats {
                        let m = self.splat_shape(s, w);
                        if m <= 0.0 {
                            continue;
                        }
                        na += Vec4::new(s.a.x, s.a.y, s.a.z, 0.0) * m;
                        nb.y += s.b.y * m;
                        nb.w += s.b.w * m;
                        na.w = if s.a.w >= 0.0 { na.w.max(s.a.w * m) } else { na.w + s.a.w * m };
                        nb.x = if s.b.x >= 0.0 { nb.x.max(s.b.x * m) } else { nb.x + s.b.x * m };
                        nb.z = if s.b.z >= 0.0 { nb.z.max(s.b.z * m) } else { nb.z + s.b.z * m };
                    }
                }
                na = na.clamp(Vec4::ZERO, Vec4::new(2.0, 1.0, 1.0, 4.0));
                nb = nb.clamp(Vec4::ZERO, Vec4::new(4.0, 1.0, 4.0, 8.0));
                // dust snaps to exact zero so idle texels stay 0
                let snap = |v: Vec4| Vec4::select(v.cmpge(Vec4::splat(1.0 / 1024.0)), v, Vec4::ZERO);
                na = snap(na);
                nb = snap(nb);
                if na != a || nb != b {
                    any = true;
                }
                if na != Vec4::ZERO || nb != Vec4::ZERO {
                    self.live_seen = true;
                }
                self.a[i] = na;
                self.b[i] = nb;
            }
        }
        self.scratch_a = sa;
        self.scratch_b = sb;
        if any {
            self.dirty = Some(self.dirty.map_or((rect.y0, rect.y1), |(a, b)| (a.min(rect.y0), b.max(rect.y1))));
        }
    }

    /// Writes the changed rows into the field texture's bytes (RGBA16F, A over B).
    fn write_rows(&mut self, data: &mut [u8]) {
        let Some((y0, y1)) = self.dirty.take() else { return };
        let n = self.n;
        for (field, base) in [(&self.a, 0usize), (&self.b, n)] {
            for y in y0..y1 {
                let row = &mut data[(base + y) * n * 8..(base + y + 1) * n * 8];
                for x in 0..n {
                    let v = field[y * n + x];
                    for (c, value) in [v.x, v.y, v.z, v.w].into_iter().enumerate() {
                        row[x * 8 + c * 2..x * 8 + c * 2 + 2].copy_from_slice(&f16_bits(value).to_le_bytes());
                    }
                }
            }
        }
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn step(edge: f32, x: f32) -> f32 {
    if x >= edge { 1.0 } else { 0.0 }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

fn fract3(v: Vec3) -> Vec3 {
    v - v.floor()
}

/// Hash without Sine (Dave Hoskins, MIT), as the shaders' hash12.
fn hash12(p: Vec2) -> f32 {
    let mut p3 = fract3(Vec3::new(p.x, p.y, p.x) * 0.1031);
    p3 += p3.dot(Vec3::new(p3.y, p3.z, p3.x) + 33.33);
    fract((p3.x + p3.y) * p3.z)
}

/// As the shaders' hash33.
fn hash33(q: Vec3) -> Vec3 {
    let mut p3 = fract3(q * Vec3::new(0.1031, 0.1030, 0.0973));
    p3 += p3.dot(Vec3::new(p3.y, p3.x, p3.z) + 33.33);
    fract3((Vec3::new(p3.x, p3.x, p3.y) + Vec3::new(p3.y, p3.x, p3.x)) * Vec3::new(p3.z, p3.y, p3.x))
}

fn vnoise(x: Vec2) -> f32 {
    let i = x.floor();
    let f = x - i;
    let u = f * f * (Vec2::splat(3.0) - 2.0 * f);
    mix(mix(hash12(i), hash12(i + Vec2::X), u.x), mix(hash12(i + Vec2::Y), hash12(i + Vec2::ONE), u.x), u.y)
}

fn fbm2(x: Vec2) -> f32 {
    vnoise(x) * 0.5 + vnoise(x * 2.03 + 17.1) * 0.3 + vnoise(x * 4.11 + 3.7) * 0.2
}

fn gl_mod(x: f32, y: f32) -> f32 {
    x - y * (x / y).floor()
}

/// Value noise periodic in x (period `per`) and optionally y (`per_y` > 0).
fn vnoise_p(x: Vec2, per: f32, per_y: f32) -> f32 {
    let i = x.floor();
    let f = x - i;
    let u = f * f * (Vec2::splat(3.0) - 2.0 * f);
    let i0 = Vec2::new(gl_mod(i.x, per), if per_y > 0.0 { gl_mod(i.y, per_y) } else { i.y });
    let i1 = Vec2::new(gl_mod(i.x + 1.0, per), if per_y > 0.0 { gl_mod(i.y + 1.0, per_y) } else { i.y + 1.0 });
    mix(mix(hash12(i0), hash12(Vec2::new(i1.x, i0.y)), u.x), mix(hash12(Vec2::new(i0.x, i1.y)), hash12(i1), u.x), u.y)
}

/// Distance to the nearest voronoi edge (F2 - F1 bisector distance, Quilez), in cells.
fn voronoi_edge(x: Vec2, seed: f32) -> f32 {
    let i = x.floor();
    let fr = x - i;
    let mut md = 8.0;
    let mut mr = Vec2::ZERO;
    let mut mg = Vec2::ZERO;
    for y in -1..=1 {
        for k in -1..=1 {
            let g = Vec2::new(k as f32, y as f32);
            let o = hash33(Vec3::new(i.x + g.x, i.y + g.y, seed)).truncate();
            let r = g + o - fr;
            let d = r.dot(r);
            if d < md {
                md = d;
                mr = r;
                mg = g;
            }
        }
    }
    md = 8.0;
    for y in -2..=2 {
        for k in -2..=2 {
            let g = mg + Vec2::new(k as f32, y as f32);
            let o = hash33(Vec3::new(i.x + g.x, i.y + g.y, seed)).truncate();
            let r = g + o - fr;
            if (mr - r).dot(mr - r) > 1e-5 {
                md = f32::min(md, (0.5 * (mr + r)).dot((r - mr).normalize()));
            }
        }
    }
    md
}

/// The static gate mask at field resolution, world-locked (the original's MASK_FRAG): r frost
/// needles, g crack veins, b corruption veins, a tileable fbm.
fn bake_mask(n: usize, min: Vec2, size: f32) -> Vec<Vec4> {
    let needle = 9.0 * (n as f32 / 1024.0).min(1.0);
    let mut out = vec![Vec4::ZERO; n * n];
    let threads = std::thread::available_parallelism().map_or(4, |t| t.get()).clamp(1, 32);
    let per = n.div_ceil(threads);
    std::thread::scope(|scope| {
        for (chunk, part) in out.chunks_mut(n * per).enumerate() {
            scope.spawn(move || {
                for (row, line) in part.chunks_mut(n).enumerate() {
                    let y = chunk * per + row;
                    for (x, texel) in line.iter_mut().enumerate() {
                        let uv = Vec2::new((x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32);
                        *texel = mask_texel(min + uv * size, uv, needle);
                    }
                }
            });
        }
    });
    out
}

fn mask_texel(w: Vec2, uv: Vec2, needle: f32) -> Vec4 {
    let mut nv = [0.0f32; 5];
    for (j, v) in nv.iter_mut().enumerate() {
        let scale = if j < 2 { 0.9 } else if j < 4 { 1.7 } else { 5.0 };
        *v = fbm2(w * scale + j as f32 * 9.1);
    }
    let mut frost = 0.0f32;
    for k in 0..3 {
        let an = k as f32 * std::f32::consts::FRAC_PI_3;
        let (s, c) = an.sin_cos();
        // GLSL mat2(c, s, -s, c) * w
        let q = Vec2::new(c * w.x - s * w.y, s * w.x + c * w.y) + Vec2::new(0.0, (nv[4] - 0.5) * 0.25);
        frost = frost.max(1.0 - (vnoise(Vec2::new(q.x * 1.3, q.y * needle) + k as f32 * 31.7) * 2.0 - 1.0).abs());
    }
    let wc = w + (Vec2::new(nv[0], nv[1]) - 0.5) * 0.6;
    let wv = w + (Vec2::new(nv[2], nv[3]) - 0.5) * 1.4;
    let mut e = [0.0f32; 3];
    for (l, v) in e.iter_mut().enumerate() {
        let cell = [1.4, 0.45, 0.9][l];
        *v = voronoi_edge(if l == 2 { wv } else { wc } / cell, (l + 1) as f32) * cell;
    }
    let gaps = vnoise(w * 1.6 + 70.0);
    let crack = f32::max((1.0 - smoothstep(0.02, 0.08, e[0])) * smoothstep(0.25, 0.35, gaps), (1.0 - smoothstep(0.01, 0.06, e[1])) * 0.75 * smoothstep(0.5, 0.6, gaps));
    let corr = 1.0 - smoothstep(0.02, 0.08, e[2]);
    let mut a = 0.0;
    let mut amp = 0.5;
    for o in 0..3 {
        let per = 60.0 * (1 << o) as f32;
        a += vnoise_p(uv * per, per, per) * amp;
        amp *= if o == 0 { 0.6 } else { 0.67 };
    }
    Vec4::new(frost, crack, corr, ((a - 0.5) * 1.6 + 0.5).clamp(0.0, 1.0))
}

/// Bilinear, repeating sample of one channel of an n x n field.
fn sample_repeat(f: &[Vec4], n: usize, uv: Vec2, channel: impl Fn(Vec4) -> f32) -> f32 {
    let x = uv.x * n as f32 - 0.5;
    let y = uv.y * n as f32 - 0.5;
    let (xf, yf) = (x.floor(), y.floor());
    let (tx, ty) = (x - xf, y - yf);
    let w = |i: f32| (i as i64).rem_euclid(n as i64) as usize;
    let (x0, x1, y0, y1) = (w(xf), w(xf + 1.0), w(yf), w(yf + 1.0));
    let v = |xx: usize, yy: usize| channel(f[yy * n + xx]);
    mix(mix(v(x0, y0), v(x1, y0), tx), mix(v(x0, y1), v(x1, y1), tx), ty)
}

/// f32 to IEEE half, rounded to nearest.
fn f16_bits(v: f32) -> u16 {
    let x = v.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xff) as i32;
    let mant = x & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if mant != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1f {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = (mant | 0x80_0000) >> (1 - e);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    let half = sign | ((e as u16) << 10) | (mant >> 13) as u16;
    // round to nearest (carry into the exponent is the right result)
    if mant & 0x1000 != 0 { half + 1 } else { half }
}

/// The stone noise the overlay reads (the original arena's): 256² RGBA8, repeating, with mips.
/// r, g: value-noise fbm (two seeds), b: voronoi F2 - F1 (12 cells a tile), a: fine fbm.
pub fn stone_noise() -> Image {
    fn hashi(x: i32, y: i32, s: i32) -> f32 {
        let mut h = x.wrapping_mul(374_761_393).wrapping_add(y.wrapping_mul(668_265_263)).wrapping_add(s.wrapping_mul(1_274_126_177));
        h = (h ^ ((h as u32) >> 13) as i32).wrapping_mul(1_274_126_177);
        ((h ^ ((h as u32) >> 16) as i32) as u32) as f32 / 4_294_967_296.0
    }
    let n = STONE_SIZE as i32;
    let vnoise = |x: f32, y: f32, p: i32, s: i32| {
        let (xi, yi) = (x.floor() as i32, y.floor() as i32);
        let (fx, fy) = (x - xi as f32, y - yi as f32);
        let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
        let (x0, y0) = (xi.rem_euclid(p), yi.rem_euclid(p));
        let (x1, y1) = ((x0 + 1) % p, (y0 + 1) % p);
        let (a, b, c, d) = (hashi(x0, y0, s), hashi(x1, y0, s), hashi(x0, y1, s), hashi(x1, y1, s));
        a + (b - a) * ux + (c - a) * uy + (a - b - c + d) * ux * uy
    };
    let fbm = |u: f32, v: f32, base: i32, oct: i32, s: i32| {
        let (mut sum, mut amp, mut norm) = (0.0, 0.5, 0.0);
        for o in 0..oct {
            let f = base << o;
            sum += amp * vnoise(u * f as f32, v * f as f32, f, s + o * 31);
            norm += amp;
            amp *= 0.5;
        }
        sum / norm
    };
    const CELLS: i32 = 12;
    let mut pts = Vec::with_capacity((CELLS * CELLS * 2) as usize);
    for j in 0..CELLS {
        for i in 0..CELLS {
            pts.push(i as f32 + 0.1 + 0.8 * hashi(i, j, 91));
            pts.push(j as f32 + 0.1 + 0.8 * hashi(i, j, 92));
        }
    }
    let mut level = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let o = ((y * n + x) * 4) as usize;
            let (cx, cy) = (u * CELLS as f32, v * CELLS as f32);
            let (ix, iy) = (cx.floor() as i32, cy.floor() as i32);
            let (mut f1, mut f2) = (9.0f32, 9.0f32);
            for dj in -1..=1 {
                for di in -1..=1 {
                    let (gi, gj) = (ix + di, iy + dj);
                    let (wi, wj) = (gi.rem_euclid(CELLS), gj.rem_euclid(CELLS));
                    let px = pts[((wj * CELLS + wi) * 2) as usize] + (gi - wi) as f32;
                    let py = pts[((wj * CELLS + wi) * 2 + 1) as usize] + (gj - wj) as f32;
                    let d = (px - cx).hypot(py - cy);
                    if d < f1 {
                        f2 = f1;
                        f1 = d;
                    } else if d < f2 {
                        f2 = d;
                    }
                }
            }
            level[o] = (fbm(u, v, 4, 5, 1) * 255.0) as u8;
            level[o + 1] = (fbm(u, v, 4, 5, 7) * 255.0) as u8;
            level[o + 2] = ((f2 - f1).min(1.0) * 255.0) as u8;
            level[o + 3] = (fbm(u, v, 32, 2, 13) * 255.0) as u8;
        }
    }
    // mips: 2x2 box filter down to 1x1
    let base = level.clone();
    let mut data = level.clone();
    let mut size = n as usize;
    let mut levels = 1u32;
    while size > 1 {
        let half = size / 2;
        let mut next = vec![0u8; half * half * 4];
        for y in 0..half {
            for x in 0..half {
                for c in 0..4 {
                    let at = |xx: usize, yy: usize| level[(yy * size + xx) * 4 + c] as u32;
                    next[(y * half + x) * 4 + c] = ((at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1) + 2) / 4) as u8;
                }
            }
        }
        data.extend_from_slice(&next);
        level = next;
        size = half;
        levels += 1;
    }
    let mut image = Image::new(Extent3d { width: STONE_SIZE, height: STONE_SIZE, depth_or_array_layers: 1 }, TextureDimension::D2, base, TextureFormat::Rgba8Unorm, RenderAssetUsages::RENDER_WORLD);
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = levels;
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 4,
        ..default()
    });
    image
}

fn field_image(n: usize) -> Image {
    let mut image = Image::new(Extent3d { width: n as u32, height: 2 * n as u32, depth_or_array_layers: 1 }, TextureDimension::D2, vec![0u8; n * n * 2 * 8], TextureFormat::Rgba16Float, RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor { mag_filter: ImageFilterMode::Linear, min_filter: ImageFilterMode::Linear, ..default() });
    image
}

/// Steps the field by the game's time (after effects splat, so pausing and hitstop hold it).
fn step_field(time: Res<Time>, mut ground: ResMut<GroundField>) {
    ground.step(time.delta_secs());
}

/// Sets up the overlay and textures, uploads changed rows, and passes the craters and fissures.
fn draw_ground(mut ground: ResMut<GroundField>, mut shapes: ResMut<FxShapes>, mut images: ResMut<Assets<Image>>) {
    let n = ground.n;
    if ground.texture.is_none() || ground.rebuild {
        ground.texture = Some(images.add(field_image(n)));
        if ground.stone.is_none() {
            ground.stone = Some(images.add(stone_noise()));
        }
        ground.dirty = Some((0, n));
    }
    if ground.shape.is_none() {
        let mut desc = ShapeDesc::new("Ground field", Plane3d::new(Vec3::Y, Vec2::splat(0.5)).mesh().subdivisions(0).into(), SHADER, FxBlend::Premultiplied);
        desc.double_sided = false;
        desc.depth_bias = 2.0;
        desc.texture = ground.texture.clone();
        desc.texture2 = ground.stone.clone();
        ground.shape = Some(shapes.add(desc));
    }
    ground.rebuild = false;
    if ground.dirty.is_some() {
        let handle = ground.texture.clone().unwrap();
        if let Some(mut image) = images.get_mut(&handle)
            && let Some(data) = image.data.as_mut()
        {
            ground.write_rows(data);
        }
    }
    let rect = ground.rect();
    let id = ground.shape.unwrap();
    let shape = shapes.get_mut(id);
    shape.visible = ground.visible;
    shape.texture = ground.texture.clone();
    shape.texture2 = ground.stone.clone();
    let c = ground.center;
    shape.transform = Transform::from_xyz(c.x, ground.height + 0.004, c.y).with_scale(Vec3::new(ground.size, 1.0, ground.size));
    shape.params[0] = rect;
    shape.params[1] = Vec4::new(n as f32, ground.height, 0.0, 0.0);
    for i in 0..4 {
        shape.params[2 + i] = ground.craters[i];
        shape.params[6 + i] = ground.fissures[i].0;
        shape.params[10 + i] = ground.fissures[i].1;
    }
}

pub(super) fn plugin(app: &mut App) {
    bevy::asset::embedded_asset!(app, "ground.wesl");
    bevy::shader::load_shader_library!(app, "ground_field.wesl");
    app.init_resource::<GroundField>()
        .add_systems(Update, step_field.in_set(super::VfxSystems::Simulate))
        .add_systems(Update, draw_ground.in_set(super::VfxSystems::Draw).before(super::shapes::draw_shapes));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> GroundField {
        GroundField::new(Vec2::ZERO, 16.0, 64)
    }

    #[test]
    fn the_stone_noise_has_every_mip() {
        let image = stone_noise();
        assert_eq!(image.texture_descriptor.mip_level_count, 9);
        assert_eq!(image.data.as_ref().unwrap().len(), 4 * (4usize.pow(9) - 1) / 3);
    }

    #[test]
    fn halves_round_trip() {
        for v in [0.0f32, 1.0, 0.5, 2.0, 4.0, 1.0 / 1024.0, 0.333] {
            let h = f16_bits(v);
            // decode
            let e = ((h >> 10) & 0x1f) as i32;
            let m = (h & 0x3ff) as f32;
            let back = if e == 0 { m / 1024.0 * 2f32.powi(-14) } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) };
            assert!((back - v).abs() <= v * 0.001 + 1e-6, "{v} -> {back}");
        }
    }

    #[test]
    fn a_radial_splat_heats_its_centre_and_cools_off() {
        let mut g = small();
        g.splat(Splat { x: 1.0, z: -2.0, radius: 1.5, heat: 0.8, char: 0.5, seed: 3.0, ..default() });
        g.step(1.0 / 60.0);
        let [heat, char, ..] = g.at(1.0, -2.0);
        assert!(heat > 0.3, "heat {heat}");
        assert!(char > 0.1, "char {char}");
        assert_eq!(g.at(6.0, 6.0), [0.0; 8]);
        for _ in 0..600 {
            g.step(1.0 / 60.0);
        }
        let [later, char_later, ..] = g.at(1.0, -2.0);
        assert!(later < heat * 0.1, "heat after 10 s: {later}");
        assert!(char_later > char * 0.5, "char fades slowly: {char_later}");
    }

    #[test]
    fn a_line_splat_lies_along_its_line() {
        let mut g = small();
        g.splat(Splat { pattern: Pattern::Line, x: -4.0, z: 0.0, x2: 4.0, z2: 0.0, width: 0.4, wet: 1.0, seed: 1.0, ..default() });
        g.step(1.0 / 60.0);
        assert!(g.at(0.0, 0.0)[2] > 0.3);
        assert!(g.at(0.0, 2.0)[2] < 0.01);
        assert!(g.at(6.0, 0.0)[2] < 0.01);
    }

    #[test]
    fn frost_spreads_beyond_its_splat() {
        let mut g = small();
        g.splat(Splat { x: 0.0, z: 0.0, radius: 0.5, frost: 2.0, seed: 5.0, ..default() });
        let count = |g: &GroundField| g.a.iter().filter(|v| v.w > 0.2).count();
        g.step(1.0 / 60.0);
        let first = count(&g);
        for _ in 0..120 {
            g.step(1.0 / 60.0);
        }
        assert!(count(&g) > first, "frost grew from {first} to {}", count(&g));
    }

    #[test]
    fn heavy_cracks_mark_a_crater_and_vents_a_fissure() {
        let mut g = small();
        g.splat(Splat { x: 2.0, z: 1.0, radius: 2.0, crack: 2.5, ..default() });
        assert!(g.craters.iter().any(|c| c.w == 2.5));
        g.splat(Splat { pattern: Pattern::Line, x: 0.0, z: 0.0, x2: 3.0, z2: 0.0, width: 0.3, crack: 2.0, heat: 0.5, ..default() });
        assert!(g.fissures.iter().any(|f| f.1.y == 2.0));
    }

    #[test]
    fn every_pattern_covers_something() {
        let g = small();
        for pattern in [Pattern::Radial, Pattern::Lichtenberg, Pattern::Ring, Pattern::Noise] {
            let s = Queued { x: 0.0, z: 0.0, radius: 2.0, pattern, a: Vec4::ZERO, b: Vec4::ZERO, seed: 4.0, angle: 0.0, x2: 0.0, z2: 0.0, width: 0.36, lobe: 0.0 };
            let mut covered = 0;
            for y in -20..=20 {
                for x in -20..=20 {
                    if g.splat_shape(&s, Vec2::new(x as f32 * 0.12, y as f32 * 0.12)) > 0.2 {
                        covered += 1;
                    }
                }
            }
            assert!(covered > 5, "{pattern:?} covers {covered}");
        }
    }

    /// How long steps take at the default size: `cargo test --release -p z3d_engine --features
    /// vfx ground_timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn ground_timing() {
        let start = std::time::Instant::now();
        let mut g = GroundField::default();
        eprintln!("new (mask bake): {:?}", start.elapsed());
        for i in 0..10 {
            g.splat(Splat { x: i as f32 - 5.0, z: 0.0, radius: 1.5, heat: 0.8, char: 0.4, frost: if i % 3 == 0 { 2.0 } else { 0.0 }, pattern: if i % 2 == 0 { Pattern::Lichtenberg } else { Pattern::Radial }, ..default() });
        }
        let t = std::time::Instant::now();
        g.step(1.0 / 60.0);
        eprintln!("first step with 10 splats: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        for _ in 0..60 {
            g.step(1.0 / 60.0);
        }
        eprintln!("a live step: {:?}", t.elapsed() / 60);
        let mut bytes = vec![0u8; 512 * 1024 * 8];
        g.dirty = Some((0, 512));
        let t = std::time::Instant::now();
        g.write_rows(&mut bytes);
        eprintln!("writing every row: {:?}", t.elapsed());
    }

    #[test]
    fn an_empty_field_goes_idle() {
        let mut g = small();
        g.splat(Splat { glow: 1.0, ..default() });
        for _ in 0..(60 * 30) {
            g.step(1.0 / 60.0);
        }
        assert!(g.live.is_none(), "still live: {:?}", g.live);
    }
}
