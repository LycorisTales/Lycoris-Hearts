use std::io;

pub const TABLE_WORDS: usize = 56;

const INITIAL_POSITION: u32 = 55;

pub fn boot_seed(count: u32) -> u32 {
    count
        .wrapping_add(1)
        .wrapping_mul(0x0953_4C85)
        .wrapping_add(0x0CAD)
}

/// `afx.cpp`'s `Random()` state: `gdwRBuf` plus `gnRandPos`.
///
/// Cloneable so a `SessionCheckpoint` can store it by value; there is no
/// interior mutability and no global, unlike the engine's own file-scope pair.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EngineRandom {
    #[serde_as(as = "[_; TABLE_WORDS]")]
    table: [u32; TABLE_WORDS],
    position: u32,
}

impl EngineRandom {
    pub fn from_seed(seed: u32) -> Self {
        let mut table = [0u32; TABLE_WORDS];
        table[55] = seed;
        // `mj`/`mk` are the two pipelined registers; the engine keeps them in
        // `$a2`/`$t7` and rotates through `$t5`/`$t3`/`$t1`. The recurrence is
        // the same either way: store `mk`, then `mk' = mj - mk`, `mj' = mk`.
        let mut mj = seed;
        let mut mk = 1u32;
        for i in 1..=54u32 {
            let ii = ((21u32.wrapping_mul(i)) % 55) as usize;
            table[ii] = mk;
            let next = mj.wrapping_sub(mk);
            mj = mk;
            mk = next;
        }
        let mut random = Self {
            table,
            position: INITIAL_POSITION,
        };
        for _ in 0..3 {
            random.shuffle();
        }
        random
    }

    /// Restore a checkpointed state. The position is bounded because
    /// `Random()` indexes the table with it unconditionally after the
    /// `< 56` test; a restored value outside `1..=55` could never have been
    /// produced by the engine and is refused rather than clamped.
    pub fn from_state(table: [u32; TABLE_WORDS], position: u32) -> io::Result<Self> {
        if !(1..TABLE_WORDS as u32).contains(&position) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("gnRandPos {position} is outside the engine's 1..=55 range"),
            ));
        }
        Ok(Self { table, position })
    }

    /// The exact pair a checkpoint stores.
    pub fn state(&self) -> ([u32; TABLE_WORDS], u32) {
        (self.table, self.position)
    }

    pub fn shuffle(&mut self) {
        for i in 1..=24usize {
            self.table[i] = self.table[i].wrapping_sub(self.table[i + 31]);
        }
        for i in 25..=55usize {
            self.table[i] = self.table[i].wrapping_sub(self.table[i - 24]);
        }
    }

    pub fn draw(&mut self) -> u32 {
        self.position = self.position.wrapping_add(1);
        if self.position >= TABLE_WORDS as u32 {
            self.shuffle();
            self.position = 1;
        }
        self.table
            .get(self.position as usize)
            .copied()
            // `position` is 1..=55 on every path above; the table is 56 long.
            .unwrap_or(0)
    }

    pub fn next_event_value(&mut self) -> u32 {
        self.draw() & 0x7fff_ffff
    }

    /// USA `Random(unsigned)` 0x1239F0. Zero consumes no table word.
    pub fn draw_modulo(&mut self, upper: u32) -> u32 {
        if upper == 0 { 0 } else { self.draw() % upper }
    }

    /// USA `RandomFloat()` 0x123940, using the same table as [`Self::draw`].
    ///
    /// The sign-bit path at 0x1239B0 converts the rounded half-word, then
    /// doubles it. The native scale 0x2F800001 is slightly above 2^-32;
    /// preserve it rather than clamping the occasional result above 1.0.
    /// Particle `FastRandom` is a separate inlined LCG.
    pub fn draw_float(&mut self) -> f32 {
        let word = self.draw();
        let value = if word & 0x8000_0000 == 0 {
            word as f32
        } else {
            (((word >> 1) | (word & 1)) as f32) * 2.0
        };
        value * f32::from_bits(0x2f80_0001)
    }
}

impl AsMut<EngineRandom> for EngineRandom {
    fn as_mut(&mut self) -> &mut EngineRandom {
        self
    }
}

#[cfg(test)]
#[path = "../tests/unit/rng/native_random_tests.rs"]
mod native_random_tests;
