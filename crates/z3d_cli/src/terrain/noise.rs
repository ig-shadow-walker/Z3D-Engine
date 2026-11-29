//! Noise for terrain recipes: gradient noise (Ken Perlin's improved noise, 2002, in 2D) and
//! value noise on a lattice shuffled by a seed, summed in octaves as fractal Brownian motion,
//! ridged and billowed. The same seed always gives the same values, on every computer: it's
//! plain arithmetic, with nothing random from the system.

/// A small, fast random number generator (SplitMix64), for seeding and for recipe layers that
/// need random numbers (erosion's droplets).
#[derive(Clone, Debug)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Random(seed ^ 0x2545_F491_4F6C_DD1D)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0 up to (not including) 1.
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// The kinds of fractal noise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Rolling hills: octaves of gradient noise added up.
    Fbm,
    /// Sharp crests and valleys: each octave folded at zero and turned upside down.
    Ridged,
    /// Puffy, rounded bumps: each octave folded at zero.
    Billow,
    /// Blockier, softer hills: octaves of value noise.
    Value,
}

/// A seeded noise field.
#[derive(Clone)]
pub struct Noise {
    perm: [u8; 512],
}

/// Perlin's improved noise fades between lattice points with 6t⁵ - 15t⁴ + 10t³.
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl Noise {
    pub fn new(seed: u64) -> Noise {
        let mut table: Vec<u8> = (0..=255).collect();
        let mut random = Random::new(seed);
        // Fisher-Yates.
        for i in (1..256).rev() {
            let j = (random.next_u64() % (i as u64 + 1)) as usize;
            table.swap(i, j);
        }
        let mut perm = [0u8; 512];
        for i in 0..512 {
            perm[i] = table[i & 255];
        }
        Noise { perm }
    }

    fn hash(&self, x: i32, y: i32) -> u8 {
        self.perm[self.perm[(x & 255) as usize] as usize + (y & 255) as usize]
    }

    /// Gradient noise at a point, about -1 to 1 (0 at every lattice point).
    pub fn gradient(&self, x: f32, y: f32) -> f32 {
        let (xf, yf) = (x.floor(), y.floor());
        let (xi, yi) = (xf as i32, yf as i32);
        let (fx, fy) = (x - xf, y - yf);
        // Eight directions, as Perlin's 2D variants use.
        let grad = |h: u8, dx: f32, dy: f32| -> f32 {
            match h & 7 {
                0 => dx + dy,
                1 => -dx + dy,
                2 => dx - dy,
                3 => -dx - dy,
                4 => dx,
                5 => -dx,
                6 => dy,
                _ => -dy,
            }
        };
        let n00 = grad(self.hash(xi, yi), fx, fy);
        let n10 = grad(self.hash(xi + 1, yi), fx - 1.0, fy);
        let n01 = grad(self.hash(xi, yi + 1), fx, fy - 1.0);
        let n11 = grad(self.hash(xi + 1, yi + 1), fx - 1.0, fy - 1.0);
        let (u, v) = (fade(fx), fade(fy));
        // The diagonal directions reach √2 at most; scale back to about ±1.
        lerp(lerp(n00, n10, u), lerp(n01, n11, u), v) * std::f32::consts::FRAC_1_SQRT_2
    }

    /// Value noise at a point, 0 to 1: random values at lattice points, faded between.
    pub fn value(&self, x: f32, y: f32) -> f32 {
        let (xf, yf) = (x.floor(), y.floor());
        let (xi, yi) = (xf as i32, yf as i32);
        let (u, v) = (fade(x - xf), fade(y - yf));
        let at = |x: i32, y: i32| self.hash(x, y) as f32 / 255.0;
        lerp(lerp(at(xi, yi), at(xi + 1, yi), u), lerp(at(xi, yi + 1), at(xi + 1, yi + 1), u), v)
    }

    /// Fractal noise at a point, 0 to 1: `octaves` layers, each `lacunarity` times finer and
    /// `gain` times weaker than the last.
    pub fn fractal(&self, kind: Kind, x: f32, y: f32, octaves: u32, lacunarity: f32, gain: f32) -> f32 {
        let (mut sum, mut amplitude, mut frequency, mut total) = (0.0, 1.0, 1.0, 0.0);
        // Ridged noise weights each octave by the one before, so crests stay sharp and
        // valleys smooth (Musgrave's ridged multifractal, simplified).
        let mut weight = 1.0f32;
        for octave in 0..octaves.clamp(1, 16) {
            // Each octave from a shifted spot, so their lattices don't line up.
            let (ox, oy) = (octave as f32 * 17.13, octave as f32 * -9.71);
            let (px, py) = (x * frequency + ox, y * frequency + oy);
            let n = match kind {
                Kind::Fbm => self.gradient(px, py) * 0.5 + 0.5,
                Kind::Value => self.value(px, py),
                Kind::Billow => self.gradient(px, py).abs(),
                Kind::Ridged => {
                    let r = 1.0 - self.gradient(px, py).abs();
                    let r = r * r * weight;
                    weight = (r * 2.0).clamp(0.0, 1.0);
                    r
                }
            };
            sum += n * amplitude;
            total += amplitude;
            amplitude *= gain;
            frequency *= lacunarity;
        }
        let v = sum / total;
        // Octaves average out towards the middle; spread fBm and value noise back over most of
        // 0-1, so a layer's `height` is about how high it goes.
        let v = match kind {
            Kind::Fbm | Kind::Value => 0.5 + (v - 0.5) * 1.8,
            Kind::Ridged | Kind::Billow => v,
        };
        v.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_noise() {
        let (a, b, c) = (Noise::new(1), Noise::new(1), Noise::new(2));
        let mut differs = false;
        for i in 0..100 {
            let (x, y) = (i as f32 * 0.37, i as f32 * 0.11);
            assert_eq!(a.gradient(x, y), b.gradient(x, y));
            differs |= a.gradient(x, y) != c.gradient(x, y);
        }
        assert!(differs);
        assert_eq!(a.gradient(3.0, 4.0), 0.0, "zero at lattice points");
    }

    #[test]
    fn noise_stays_in_range_and_varies() {
        let n = Noise::new(9);
        for kind in [Kind::Fbm, Kind::Ridged, Kind::Billow, Kind::Value] {
            let (mut lo, mut hi) = (1.0f32, 0.0f32);
            for i in 0..2000 {
                let v = n.fractal(kind, i as f32 * 0.071, (i / 50) as f32 * 0.13, 5, 2.0, 0.5);
                assert!((0.0..=1.0).contains(&v), "{kind:?} {v}");
                lo = lo.min(v);
                hi = hi.max(v);
            }
            assert!(hi - lo > 0.3, "{kind:?} varies: {lo}..{hi}");
        }
        for i in 0..1000 {
            let v = n.gradient(i as f32 * 0.173, i as f32 * 0.091);
            assert!((-1.0..=1.0).contains(&v));
        }
    }

    #[test]
    fn random_numbers_repeat() {
        let (mut a, mut b) = (Random::new(5), Random::new(5));
        for _ in 0..10 {
            let v = a.next_f32();
            assert!((0.0..1.0).contains(&v));
            assert_eq!(v, b.next_f32());
        }
    }
}
