pub const LOADING_BITS: [&str; 16] = [
    "vibration data",
    "dialogue data",
    "primitive textures",
    "character models",
    "character animations",
    "background",
    "sound data",
    "character actions",
    "event scripts",
    "primitive animation files",
    "schedule list",
    "reserved (never clears)",
    "reserved (never clears)",
    "reserved (never clears)",
    "reserved (never clears)",
    "storage queue",
];

pub const LOADING_BIT_BACKGROUND: u32 = 5;

pub const LOADING_BITS_RESERVED: std::ops::RangeInclusive<u32> = 11..=14;

/// The loading subsystem for one mask index.
#[must_use]
pub fn loading_bit(bit: u32) -> &'static str {
    LOADING_BITS
        .get(bit as usize)
        .copied()
        .unwrap_or("undocumented")
}

/// How many rows of type-2 history one session keeps. A session that installs
/// more type-2 waits than this counts the rest instead of growing without
/// bound; no shipped event comes close.
pub const MAX_WAITS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LoadingWait {
    pub flags: u16,

    pub first_tick: u64,
    /// The last Run this mask was checked on.
    pub last_tick: u64,

    pub settled_tick: Option<u64>,
    /// Runs this wait held — the Runs it cost the script. **This is the number
    /// a report quotes**: on the console it is a disc read, and here it is
    /// whatever [`crate::world::PlaybackPolicy`] says.
    pub hold_runs: u32,
    /// Bits answered by owned readiness or native reserved-bit behavior.
    pub owned_bits: u16,
    /// Bits that were treated as clear because no host owns the field, not
    /// because a subsystem answered idle.
    pub policy_settled_bits: u16,
    /// Bits still held on the last check.
    pub held_bits: u16,
}

impl LoadingWait {
    #[must_use]
    pub fn bit_names(&self) -> Vec<(u32, &'static str)> {
        (0..16u32)
            .filter(|bit| self.flags & (1 << bit) != 0)
            .map(|bit| (bit, loading_bit(bit)))
            .collect()
    }
}

/// Every type-2 wait this session has seen, open and closed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadingWaits {
    waits: Vec<LoadingWait>,

    pub checks: u64,
    /// Runs the script was held by a type-2 wait, summed over every wait.
    pub hold_runs: u64,
    /// Rows past [`MAX_WAITS`] that were counted instead of kept.
    pub dropped: u64,
}

impl LoadingWaits {
    pub fn retained_bytes(&self) -> usize {
        self.waits.capacity() * std::mem::size_of::<LoadingWait>()
    }

    /// Every recorded wait, oldest first.
    #[must_use]
    pub fn waits(&self) -> &[LoadingWait] {
        &self.waits
    }

    /// Record identity lives with the wait, never with its changing mask.
    /// Accounting is bounded, but reaching the cap cannot affect duration.
    pub fn record_wait(
        &mut self,
        progress: &mut crate::wait::LoadingProgress,
        tick: u64,
        flags: u16,
        residual: u16,
        owned_bits: u16,
        policy_settled_bits: u16,
    ) {
        self.checks = self.checks.saturating_add(1);
        if flags == 0 {
            return;
        }
        if !progress.accounting_started {
            progress.accounting_started = true;
            if self.waits.len() < MAX_WAITS {
                progress.accounting_row = Some(self.waits.len());
                self.waits.push(LoadingWait {
                    flags,
                    first_tick: tick,
                    last_tick: tick,
                    ..LoadingWait::default()
                });
            } else {
                self.dropped = self.dropped.saturating_add(1);
            }
        }
        if residual != 0 && progress.last_held_tick != Some(tick) {
            progress.last_held_tick = Some(tick);
            progress.held_runs = progress.held_runs.saturating_add(1);
            self.hold_runs = self.hold_runs.saturating_add(1);
        }
        let Some(wait) = progress
            .accounting_row
            .and_then(|index| self.waits.get_mut(index))
        else {
            return;
        };
        wait.last_tick = tick;
        wait.owned_bits |= owned_bits;
        wait.policy_settled_bits |= policy_settled_bits;
        wait.held_bits = residual;
        wait.hold_runs = progress.held_runs;
        if residual == 0 {
            wait.settled_tick = Some(tick);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/loading/tests.rs"]
mod tests;
