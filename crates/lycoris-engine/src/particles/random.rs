use crate::rng::EngineRandom;

pub const LCG_MULTIPLIER: u32 = 1_664_525;

pub const LCG_INCREMENT: u32 = 0x3c6e_f35f;

pub const LCG_MANTISSA_MASK: u32 = 0x007f_ffff;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FastRandom {
    seed: u32,
}

impl FastRandom {
    /// The seed is a session input.
    pub fn from_seed(seed: u32) -> Self {
        Self { seed }
    }
    pub fn seed(self) -> u32 {
        self.seed
    }
    /// One draw: advance, then read the advanced word.
    pub fn next_bits(&mut self) -> u32 {
        self.seed = self
            .seed
            .wrapping_mul(LCG_MULTIPLIER)
            .wrapping_add(LCG_INCREMENT);
        self.seed
    }
    /// The float `Emit` actually uses, on `[0, 1)`.
    pub fn next_unit(&mut self) -> f32 {
        f32::from_bits(0x3f80_0000 | (self.next_bits() & LCG_MANTISSA_MASK)) - 1.0
    }
}

pub fn with_range(base: f32, range: f32, unit: f32) -> f32 {
    (base + range * unit) - 0.5 * range
}

/// How many draws one spawn or tick consumed, per generator.
///
/// The plan's correctness gate asks for exact births and deaths *and* the RNG
/// sequence, so the two streams are counted separately: they are independent,
/// and interleaving between them is not observable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DrawCounts {
    /// `gdwFastRandomSeed` advances.
    pub fast: u32,
    /// `afx.cpp` `Random()` advances, including those inside `Random(n)`.
    pub knuth: u32,
}

impl DrawCounts {
    pub fn add(&mut self, other: Self) {
        self.fast += other.fast;
        self.knuth += other.knuth;
    }
}

/// Generator access with particle-specific accounting. `K` is an owned
/// generator for standalone fixtures, an exclusive borrow during a session
/// particle task, or `None` in the persistent session particle state. A session
/// checkpoint therefore stores exactly one Knuth table in its interpreter.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParticleRandom<K = EngineRandom> {
    fast: FastRandom,
    knuth: K,
    counts: DrawCounts,
    /// Order-sensitive recipient history. Counts alone miss a permutation.
    #[serde(default)]
    recipients: u64,
}

impl ParticleRandom {
    /// Both seeds are explicit session inputs.
    pub fn new(fast_seed: u32, knuth_seed: u32) -> Self {
        Self {
            fast: FastRandom::from_seed(fast_seed),
            knuth: EngineRandom::from_seed(knuth_seed),
            counts: DrawCounts::default(),
            recipients: 0,
        }
    }
    /// Restore both generators from checkpointed state.
    pub fn from_parts(fast: FastRandom, knuth: EngineRandom) -> Self {
        Self {
            fast,
            knuth,
            counts: DrawCounts::default(),
            recipients: 0,
        }
    }
}

impl<K> ParticleRandom<K> {
    pub fn parts(&self) -> (FastRandom, K)
    where
        K: Clone,
    {
        (self.fast, self.knuth.clone())
    }

    pub(crate) fn borrowed<'a>(
        &self,
        knuth: &'a mut EngineRandom,
    ) -> ParticleRandom<&'a mut EngineRandom> {
        ParticleRandom {
            fast: self.fast,
            knuth,
            counts: self.counts,
            recipients: self.recipients,
        }
    }
    pub(crate) fn finish_borrow(&mut self, borrowed: ParticleRandom<&mut EngineRandom>) {
        self.fast = borrowed.fast;
        self.counts = borrowed.counts;
        self.recipients = borrowed.recipients;
    }
    /// Replace the one engine-global `gdwFastRandomSeed` word between task
    /// consumers. Face and camera draws are not particle draws, so this does
    /// not change [`DrawCounts`]. The word itself is shared; only the
    /// subsystem-specific accounting remains separate.
    pub fn set_fast_state(&mut self, state: FastRandom) {
        self.fast = state;
    }
    /// One inlined-LCG float on `[0, 1)`.
    pub fn unit(&mut self) -> f32 {
        self.counts.fast += 1;
        self.fast.next_unit()
    }
    /// [`with_range`] driven by one [`Self::unit`].
    pub fn ranged(&mut self, base: f32, range: f32) -> f32 {
        let unit = self.unit();
        with_range(base, range, unit)
    }
    pub(crate) fn recipient_order(&self) -> u64 {
        self.recipients
    }
    pub(crate) fn record_draws(&mut self, tag: u8, owner: usize, before: DrawCounts) {
        let fast = self.counts.fast.wrapping_sub(before.fast);
        let table = self.counts.knuth.wrapping_sub(before.knuth);
        if fast | table == 0 {
            return;
        }
        let key =
            (u64::from(tag) << 56) ^ (owner as u64).rotate_left(32) ^ u64::from(self.fast.seed());
        let delta = (u64::from(fast) << 32) | u64::from(table);
        self.recipients =
            (self.recipients.rotate_left(17) ^ key).wrapping_mul(0x9e3779b185ebca87) ^ delta;
    }

    pub fn counts(&self) -> DrawCounts {
        self.counts
    }
    /// Take and reset the running counts, so a caller can attribute one spawn
    /// or one tick.
    pub fn take_counts(&mut self) -> DrawCounts {
        std::mem::take(&mut self.counts)
    }
}

impl<K: AsMut<EngineRandom>> ParticleRandom<K> {
    pub(super) fn generator(&mut self) -> &mut EngineRandom {
        self.knuth.as_mut()
    }

    pub fn table_float(&mut self) -> f32 {
        self.counts.knuth += 1;
        self.knuth.as_mut().draw_float()
    }

    pub fn knuth(&mut self) -> u32 {
        self.counts.knuth += 1;
        self.knuth.as_mut().draw()
    }

    pub fn knuth_modulo(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        self.knuth() % n
    }

    pub fn sign(&mut self) -> f32 {
        if self.knuth() & 1 != 0 { -1.0 } else { 1.0 }
    }
}

impl ParticleRandom<Option<EngineRandom>> {
    pub(crate) fn standalone(fast_seed: u32, knuth_seed: u32) -> Self {
        Self {
            fast: FastRandom::from_seed(fast_seed),
            knuth: Some(EngineRandom::from_seed(knuth_seed)),
            counts: DrawCounts::default(),
            recipients: 0,
        }
    }
    pub(crate) fn shared(fast_seed: u32) -> Self {
        Self {
            fast: FastRandom::from_seed(fast_seed),
            knuth: None,
            counts: DrawCounts::default(),
            recipients: 0,
        }
    }
    pub(crate) fn take_standalone(&mut self) -> EngineRandom {
        match self.knuth.take() {
            Some(random) => random,
            None => panic!("session particles require the shared EngineRandom"),
        }
    }
    pub(crate) fn restore_standalone(&mut self, random: EngineRandom) {
        self.knuth = Some(random);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/particles/random/shared_tests.rs"]
mod shared_tests;
