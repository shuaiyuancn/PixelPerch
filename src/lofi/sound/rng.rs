/// Small, fast, deterministic PRNG (Xoroshiro128++ seeded via SplitMix64).
#[derive(Clone, Debug)]
pub struct Rng {
    s0: u64,
    s1: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut z = seed;
        let s0 = splitmix64(&mut z);
        let s1 = splitmix64(&mut z);
        // Guard against the all-zero state.
        if s0 == 0 && s1 == 0 {
            Self {
                s0: 0x9E37_79B9_7F4A_7C15,
                s1: 0xBF58_476D_1CE4_E5B9,
            }
        } else {
            Self { s0, s1 }
        }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let s0 = self.s0;
        let mut s1 = self.s1;
        let result = s0.wrapping_add(s1).rotate_left(17).wrapping_add(s0);

        s1 ^= s0;
        self.s0 = s0.rotate_left(49) ^ s1 ^ (s1 << 21);
        self.s1 = s1.rotate_left(28);
        result
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// Uniform f32 in [0.0, 1.0).
    #[inline]
    pub fn f32(&mut self) -> f32 {
        let bits = self.next_u32() >> 8;
        (bits as f32) * (1.0 / 16_777_216.0)
    }

    /// Uniform f32 in [-1.0, 1.0).
    #[inline]
    pub fn f32_signed(&mut self) -> f32 {
        self.f32() * 2.0 - 1.0
    }

    /// Uniform f32 in [lo, hi).
    #[inline]
    pub fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.f32() * (hi - lo)
    }

    /// Uniform usize in [lo, hi). Panics if lo >= hi.
    #[inline]
    pub fn range_usize(&mut self, lo: usize, hi: usize) -> usize {
        debug_assert!(lo < hi);
        let span = (hi - lo) as u64;
        lo + (self.next_u64() % span) as usize
    }

    /// Uniform i32 in [lo, hi] (inclusive).
    #[inline]
    pub fn range_i32_inclusive(&mut self, lo: i32, hi: i32) -> i32 {
        debug_assert!(lo <= hi);
        let span = (hi - lo + 1) as u64;
        lo + (self.next_u64() % span) as i32
    }

    #[inline]
    pub fn chance(&mut self, probability: f32) -> bool {
        self.f32() < probability
    }

    #[inline]
    pub fn choose<'a, T>(&mut self, slice: &'a [T]) -> &'a T {
        let idx = self.range_usize(0, slice.len());
        &slice[idx]
    }
}

#[inline]
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
