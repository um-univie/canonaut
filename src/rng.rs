/// State for nauty's KISS generator (Marsaglia), owned per-instance instead of
/// static mutables so multiple generators can run independently.
#[derive(Debug, Clone)]
pub struct RngState {
    kissx: u64,
    kissc: u64,
    kissy: u64,
    kissz: u64,
    kisst: u64,
}

impl RngState {
    pub fn new() -> Self {
        Self {
            kissx: 1234567890987654321_u64,
            kissc: 123456123456123456_u64,
            kissy: 362436362436362436_u64,
            kissz: 1066149217761810_u64,
            kisst: 0,
        }
    }

    pub fn next_random(&mut self) -> usize {
        self.kisst = (self.kissx << 58).wrapping_add(self.kissc);
        self.kissc = self.kissx >> 6;
        self.kissx = self.kissx.wrapping_add(self.kisst);
        self.kissc = self.kissc.wrapping_add((self.kissx < self.kisst) as u64);
        self.kissy ^= self.kissy << 13;
        self.kissy ^= self.kissy >> 17;
        self.kissy ^= self.kissy << 43;
        self.kissz = 6906969069_u64
            .wrapping_mul(self.kissz)
            .wrapping_add(1234567);

        self.kissx.wrapping_add(self.kissy).wrapping_add(self.kissz) as usize
    }
}

impl Default for RngState {
    fn default() -> Self {
        Self::new()
    }
}

/// The xoshiro256++ generator (Blackman and Vigna, "Scrambled linear
/// pseudorandom number generators", ACM TOMS 47, 2021), seeded with
/// SplitMix64 as its authors recommend. All arithmetic is on `u64`, so a seed
/// gives the same stream on every target.
#[derive(Debug, Clone)]
pub(crate) struct Xoshiro256PlusPlus {
    state: [u64; 4],
}

impl Xoshiro256PlusPlus {
    pub(crate) fn from_seed(mut seed: u64) -> Self {
        // SplitMix64: Steele, Lea and Flood, OOPSLA 2014, with the
        // constants of Vigna's reference implementation.
        let state = std::array::from_fn(|_| {
            seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = seed;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        });
        Self { state }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        let s = &mut self.state;
        let result = s[0].wrapping_add(s[3]).rotate_left(23).wrapping_add(s[0]);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        result
    }

    /// A uniform multiple of 2^-53 in `[0, 1)`.
    pub(crate) fn next_f64(&mut self) -> f64 {
        const SCALE: f64 = 1.0 / (1u64 << f64::MANTISSA_DIGITS) as f64;
        (self.next_u64() >> (u64::BITS - f64::MANTISSA_DIGITS)) as f64 * SCALE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `rand`'s `SmallRng` is this generator on 64-bit targets.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn xoshiro_matches_rand() {
        use rand::{Rng, SeedableRng, rngs::SmallRng};
        for seed in [0, 1, 42, u64::MAX] {
            let mut ours = Xoshiro256PlusPlus::from_seed(seed);
            let mut reference = SmallRng::seed_from_u64(seed);
            for _ in 0..100 {
                assert_eq!(ours.next_u64(), reference.random::<u64>());
                assert_eq!(ours.next_f64(), reference.random::<f64>());
            }
        }
    }

    #[test]
    fn test_rng_state_initialization() {
        let generator = RngState::new();
        assert_eq!(generator.kissx, 1234567890987654321);
        assert_eq!(generator.kissc, 123456123456123456);
        assert_eq!(generator.kissy, 362436362436362436);
        assert_eq!(generator.kissz, 1066149217761810);
        assert_eq!(generator.kisst, 0);
    }

    #[test]
    fn test_rng_randomness() {
        let mut generator = RngState::new();

        let first = generator.next_random();
        let second = generator.next_random();
        let third = generator.next_random();

        // Should generate different values
        assert_ne!(first, second);
        assert_ne!(second, third);
        assert_ne!(first, third);
    }

    #[test]
    fn test_rng_deterministic() {
        let mut first_generator = RngState::new();
        let mut second_generator = RngState::new();

        // Generators in the same state produce the same sequence
        for _ in 0..10 {
            assert_eq!(
                first_generator.next_random(),
                second_generator.next_random()
            );
        }
    }
}
