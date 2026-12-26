use sp16_core::{RackId, TrackId};

/// Default non-zero seed for deterministic `#![no_std]` step probability evaluation.
pub const DEFAULT_RNG_SEED: u64 = 0x5160_9600_A5A5_5A5A;

const GOLDEN_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

#[inline]
const fn xorshift64_step(mut x: u64) -> u64 {
    if x == 0 {
        x = DEFAULT_RNG_SEED;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x
}

/// Deterministic `#![no_std]` xorshift64 PRNG for step probability evaluation.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct SeqRng {
    state: u64,
}

impl SeqRng {
    #[inline]
    pub const fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { DEFAULT_RNG_SEED } else { seed },
        }
    }

    #[inline]
    pub const fn state(&self) -> u64 {
        self.state
    }

    #[inline]
    pub const fn set_seed(&mut self, seed: u64) {
        self.state = if seed == 0 { DEFAULT_RNG_SEED } else { seed };
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let next = xorshift64_step(self.state);
        self.state = next;
        next
    }

    #[inline]
    pub fn roll_percent(&mut self, probability: u8) -> bool {
        if probability == 0 {
            return false;
        }
        if probability >= 100 {
            return true;
        }
        (self.next_u64() % 100) < u64::from(probability)
    }

    /// Pure deterministic xorshift64 roll keyed by `(seed, rack, track, pattern, step, start_ppq)`.
    ///
    /// Block-size invariant, mute-independent across racks, and consistent across all
    /// ratchet sub-hits of the same step even when ratchets span multiple audio blocks.
    #[inline]
    pub const fn step_probability_pass(
        &self,
        rack: RackId,
        track: TrackId,
        pattern_index: u8,
        global_step: u64,
        pattern_start_ppq: i64,
        probability: u8,
    ) -> bool {
        if probability == 0 {
            return false;
        }
        if probability >= 100 {
            return true;
        }

        let cell_tag =
            ((rack.get() as u64) << 16) | ((track.get() as u64) << 8) | (pattern_index as u64);

        let mut h = self.state ^ cell_tag.wrapping_mul(GOLDEN_GAMMA);
        h = xorshift64_step(h);
        h ^= global_step.wrapping_mul(GOLDEN_GAMMA);
        h = xorshift64_step(h);
        h ^= (pattern_start_ppq as u64).wrapping_mul(GOLDEN_GAMMA);
        h = xorshift64_step(h);
        h = xorshift64_step(h.wrapping_mul(0xBF58_476D_1CE4_E5B9));

        (h % 100) < (probability as u64)
    }
}

impl Default for SeqRng {
    #[inline]
    fn default() -> Self {
        Self::new(DEFAULT_RNG_SEED)
    }
}
