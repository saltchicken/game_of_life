//! A tiny, dependency-free xorshift64* PRNG plus a wall-clock seeding helper.

use std::time::{SystemTime, UNIX_EPOCH};

/// A tiny, dependency-free xorshift64* PRNG.
#[derive(Debug)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform integer in `[0, n)`.
    pub(crate) fn below(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        (self.next_u64() % n as u64) as u32
    }

    /// Uniform float in `[0, 1)`.
    pub(crate) fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / 9_007_199_254_740_992.0)
    }

    /// Uniform float in `[lo, hi)`.
    pub(crate) fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + self.unit() * (hi - lo)
    }
}

/// Seed the PRNG from the wall clock so each run looks different.
pub(crate) fn seed_from_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x1234_5678_9ABC_DEF0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> Rng {
        Rng::new(0xDEAD_BEEF_CAFE_BABE)
    }

    #[test]
    fn rng_stays_in_range() {
        let mut rng = seeded();
        for _ in 0..10_000 {
            assert!(rng.below(64) < 64);
            assert!((0.0..1.0).contains(&rng.unit()));
            assert!((0.5..2.5).contains(&rng.range(0.5, 2.5)));
        }
    }

    #[test]
    fn rng_zero_n_is_safe() {
        let mut rng = seeded();
        assert_eq!(rng.below(0), 0);
    }
}
