//! Random numbers that can be repeated: the same seed gives the same numbers, on every
//! platform, so a game (or a playtest of it) can run the same way twice.
//!
//! ```ignore
//! fn spawn_enemy(mut random: ResMut<Random>) {
//!     let x = random.range(-5.0..5.0);
//!     if random.chance(0.1) { /* a rare one */ }
//! }
//! ```
//!
//! The seed is `seed` in `z3d.toml`, or a new one each run when it's not set. Playtests set
//! their own (`seed` in the playtest file, 0 by default).

use std::ops::Range;

use bevy::prelude::*;

/// A random number generator (xoshiro256**), as a resource.
#[derive(Resource, Clone, Debug)]
pub struct Random {
    state: [u64; 4],
    seed: u64,
}

impl Random {
    pub fn new(seed: u64) -> Self {
        // SplitMix64 spreads the seed over the whole state.
        let mut mix = seed;
        let mut next = || {
            mix = mix.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = mix;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        Random { state: [next(), next(), next(), next()], seed }
    }

    /// A seed from the clock, for runs that needn't repeat.
    pub fn from_time() -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            // In a browser: its clock, and its random numbers (there's no process id).
            let millis = js_sys::Date::now() as u64;
            Random::new(millis ^ ((js_sys::Math::random() * u32::MAX as f64) as u64).rotate_left(32))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
            Random::new(nanos ^ u64::from(std::process::id()).rotate_left(32))
        }
    }

    /// The seed this started from.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    pub fn next_u64(&mut self) -> u64 {
        let [s0, s1, s2, s3] = &mut self.state;
        let result = s1.wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = *s1 << 17;
        *s2 ^= *s0;
        *s3 ^= *s1;
        *s1 ^= *s2;
        *s0 ^= *s3;
        *s2 ^= t;
        *s3 = s3.rotate_left(45);
        result
    }

    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// A number from 0 (included) to 1 (not included).
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// A number from 0 (included) to 1 (not included).
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A value in `range`: `random.range(0.0..1.5)`, `random.range(1..7)`.
    pub fn range<T: RandomRange>(&mut self, range: Range<T>) -> T {
        T::pick(self, range)
    }

    /// True with probability `p` (0 to 1).
    pub fn chance(&mut self, p: f32) -> bool {
        self.f32() < p
    }

    /// One of `items`, or `None` when it's empty.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() { None } else { items.get(self.range(0..items.len())) }
    }

    /// Puts `items` in a random order.
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.range(0..i + 1);
            items.swap(i, j);
        }
    }

    /// A separate generator, seeded from this one: for a part of the game that should have
    /// its own numbers, unaffected by how many others take.
    pub fn fork(&mut self) -> Random {
        Random::new(self.next_u64())
    }
}

/// Types `Random::range` can pick.
pub trait RandomRange: Sized {
    fn pick(random: &mut Random, range: Range<Self>) -> Self;
}

impl RandomRange for f32 {
    fn pick(random: &mut Random, range: Range<Self>) -> Self {
        range.start + random.f32() * (range.end - range.start)
    }
}

impl RandomRange for f64 {
    fn pick(random: &mut Random, range: Range<Self>) -> Self {
        range.start + random.f64() * (range.end - range.start)
    }
}

macro_rules! integers {
    ($($t:ty),*) => {$(
        impl RandomRange for $t {
            fn pick(random: &mut Random, range: Range<Self>) -> Self {
                assert!(range.start < range.end, "an empty range has nothing to pick");
                let span = (range.end as i128 - range.start as i128) as u128;
                (range.start as i128 + (random.next_u64() as u128 % span) as i128) as $t
            }
        }
    )*};
}
integers!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_numbers() {
        let mut a = Random::new(42);
        let mut b = Random::new(42);
        let first: Vec<u64> = (0..5).map(|_| a.next_u64()).collect();
        assert_eq!(first, (0..5).map(|_| b.next_u64()).collect::<Vec<_>>());
        assert_ne!(first, (0..5).map(|_| Random::new(43).next_u64()).collect::<Vec<_>>());
        // Fixed numbers for a seed, so they're the same on every platform and version.
        assert_eq!(Random::new(0).next_u64(), 11091344671253066420);
    }

    #[test]
    fn ranges_stay_in_range() {
        let mut random = Random::new(1);
        for _ in 0..10_000 {
            let x = random.range(-2.0..3.0f32);
            assert!((-2.0..3.0).contains(&x));
            let n = random.range(1..7);
            assert!((1..7).contains(&n));
        }
        let mut items = [1, 2, 3, 4, 5];
        random.shuffle(&mut items);
        items.sort();
        assert_eq!(items, [1, 2, 3, 4, 5]);
    }
}
