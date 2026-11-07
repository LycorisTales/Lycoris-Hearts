use crate::session::TickSnapshot;
use lycoris_core::{SessionGeneration, Tick};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// Plan section 3, "Cap tick history at 240 ticks".
pub const HISTORY_TICKS: usize = 240;
/// Plan section 3, "and 128 MiB".
pub const HISTORY_BYTES: usize = 128 * 1024 * 1024;

/// The two ceilings, as configuration rather than constants at the call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryLimits {
    pub ticks: usize,
    pub bytes: usize,
}

impl Default for HistoryLimits {
    fn default() -> Self {
        Self {
            ticks: HISTORY_TICKS,
            bytes: HISTORY_BYTES,
        }
    }
}

/// Why an append was refused. Each is a reportable state, never a silent drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HistoryError {
    /// The tick is not strictly greater than the newest retained tick.
    Order { newest: u64, offered: u64 },
    /// The oldest entry cannot be recycled because a lease still reads it, and
    /// the ring is at its tick or byte ceiling. The producer must apply
    /// backpressure; the reader owns the memory until it drops its lease.
    Leased { tick: u64 },
    /// One snapshot is larger than the whole byte budget, so no amount of
    /// eviction can admit it.
    TooLarge { bytes: usize, budget: usize },
    /// The history was closed. Existing leases stay readable.
    Closed,
}

impl HistoryError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Order { .. } => "session.history.out_of_order",
            Self::Leased { .. } => "session.history.leased_full",
            Self::TooLarge { .. } => "session.history.snapshot_too_large",
            Self::Closed => "session.history.closed",
        }
    }
}

impl std::fmt::Display for HistoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Order { newest, offered } => write!(
                f,
                "tick {offered} is not newer than the newest retained tick {newest}"
            ),
            Self::Leased { tick } => write!(
                f,
                "the oldest retained tick {tick} is leased and the history is at its ceiling; \
                 leased state is never overwritten"
            ),
            Self::TooLarge { bytes, budget } => write!(
                f,
                "a {bytes}-byte snapshot cannot fit a {budget}-byte history budget"
            ),
            Self::Closed => f.write_str("the history is closed"),
        }
    }
}

impl From<HistoryError> for std::io::Error {
    fn from(error: HistoryError) -> Self {
        std::io::Error::other(error.to_string())
    }
}

/// A reader's claim on one published tick.
///
/// The lease owns an `Arc` of the snapshot, so the bytes stay valid for exactly
/// as long as the reader holds it — the plan's "never overwrite leased state"
/// expressed as ownership rather than as a runtime assertion. Dropping the
/// lease releases the entry for recycling; there is no second release and no
/// collector involvement (`runtime-modules-audit.md` finding 11).
#[derive(Debug)]
pub struct TickLease {
    tick: Tick,
    generation: SessionGeneration,
    snapshot: Arc<TickSnapshot>,
    outstanding: Arc<AtomicUsize>,
}

impl TickLease {
    pub fn tick(&self) -> Tick {
        self.tick
    }
    /// The session generation the snapshot was published under. A lease whose
    /// generation differs from the live session's is stale: its bytes are still
    /// valid, but they describe a retired simulation.
    pub fn generation(&self) -> SessionGeneration {
        self.generation
    }
    pub fn snapshot(&self) -> &TickSnapshot {
        &self.snapshot
    }
    /// A second handle on the same tick. Counted separately, so a history that
    /// is still read by anyone still refuses to recycle the entry.
    pub fn clone_lease(&self) -> Self {
        self.outstanding.fetch_add(1, Ordering::AcqRel);
        Self {
            tick: self.tick,
            generation: self.generation,
            snapshot: Arc::clone(&self.snapshot),
            outstanding: Arc::clone(&self.outstanding),
        }
    }
}

impl Drop for TickLease {
    fn drop(&mut self) {
        self.outstanding.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug)]
struct Entry {
    tick: Tick,
    generation: SessionGeneration,
    bytes: usize,
    snapshot: Arc<TickSnapshot>,
    outstanding: Arc<AtomicUsize>,
}

impl Entry {
    fn leased(&self) -> bool {
        self.outstanding.load(Ordering::Acquire) != 0
    }

    /// What one retained tick costs the 128 MiB budget.
    ///
    /// [`TickSnapshot::bytes`] covers the published state — the actor rows and,
    /// since the animation stage landed, every published pose track. This adds
    /// what the *ring* owns on top of it and nothing else owns for it: the
    /// `VecDeque` element, and the two `Arc` allocations the entry heads (the
    /// snapshot's and the lease counter's), each of which carries two `usize`
    /// of strong/weak counts in front of its value. Small per entry, 240 times
    /// over at the cap, and the same capacity-based rule
    /// [`crate::checkpoint::WorldState::retained_bytes`] follows: a buffer this
    /// type owns is a buffer this type counts.
    fn retained_bytes(snapshot: &TickSnapshot) -> usize {
        const ARC_HEADER: usize = 2 * std::mem::size_of::<usize>();
        snapshot.bytes()
            + std::mem::size_of::<Self>()
            + ARC_HEADER
            + ARC_HEADER
            + std::mem::size_of::<AtomicUsize>()
    }
}

/// Counters a report prints. Duplicates and skips are the producer's business;
/// this type reports only what the history itself did, which
/// `runtime-tests-audit.md` finding 1 requires to be separable from picture
/// counters and from UI redraws.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HistoryStats {
    pub appended: u64,
    pub evicted: u64,
    pub refused_order: u64,
    pub refused_leased: u64,
    pub refused_too_large: u64,
    pub refused_closed: u64,
    pub leases_issued: u64,
    /// Highest number of entries the ring ever held.
    pub peak_entries: usize,
    /// Highest retained byte total.
    pub peak_bytes: usize,
}

/// The single-producer bounded history.
#[derive(Debug)]
pub struct TickHistory {
    limits: HistoryLimits,
    entries: std::collections::VecDeque<Entry>,
    bytes: usize,
    newest: Option<u64>,
    closed: bool,
    stats: HistoryStats,
}

impl TickHistory {
    pub fn new(limits: HistoryLimits) -> Self {
        Self {
            limits,
            entries: std::collections::VecDeque::new(),
            bytes: 0,
            newest: None,
            closed: false,
            stats: HistoryStats::default(),
        }
    }

    pub fn limits(&self) -> HistoryLimits {
        self.limits
    }
    pub fn stats(&self) -> HistoryStats {
        self.stats
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// Bytes the ring itself retains. Leased entries are inside this figure
    /// because a leased entry is never evicted.
    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }
    pub fn newest_tick(&self) -> Option<Tick> {
        self.entries.back().map(|entry| entry.tick)
    }
    pub fn oldest_tick(&self) -> Option<Tick> {
        self.entries.front().map(|entry| entry.tick)
    }
    pub fn leases_outstanding(&self) -> usize {
        self.entries
            .iter()
            .map(|entry| entry.outstanding.load(Ordering::Acquire))
            .sum()
    }
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Stop accepting appends. Leases stay readable and existing entries stay
    /// addressable, which is the legacy `close keeps leases readable` rule.
    pub fn close(&mut self) {
        self.closed = true;
    }

    /// Publish one tick.
    ///
    /// Ticks must strictly increase. Room is made by evicting the oldest
    /// *unleased* entries; the first leased entry stops the eviction walk, so a
    /// reader can never have its bytes recycled underneath it.
    pub fn append(&mut self, snapshot: TickSnapshot) -> Result<(), HistoryError> {
        if self.closed {
            self.stats.refused_closed = self.stats.refused_closed.saturating_add(1);
            return Err(HistoryError::Closed);
        }
        let tick = snapshot.tick.0;
        if let Some(newest) = self.newest
            && tick <= newest
        {
            self.stats.refused_order = self.stats.refused_order.saturating_add(1);
            return Err(HistoryError::Order {
                newest,
                offered: tick,
            });
        }
        let bytes = Entry::retained_bytes(&snapshot);
        if bytes > self.limits.bytes {
            self.stats.refused_too_large = self.stats.refused_too_large.saturating_add(1);
            return Err(HistoryError::TooLarge {
                bytes,
                budget: self.limits.bytes,
            });
        }
        while self.entries.len() + 1 > self.limits.ticks
            || self.bytes.saturating_add(bytes) > self.limits.bytes
        {
            let Some(front) = self.entries.front() else {
                break;
            };
            if front.leased() {
                let tick = front.tick.0;
                self.stats.refused_leased = self.stats.refused_leased.saturating_add(1);
                return Err(HistoryError::Leased { tick });
            }
            if let Some(entry) = self.entries.pop_front() {
                self.bytes = self.bytes.saturating_sub(entry.bytes);
                self.stats.evicted = self.stats.evicted.saturating_add(1);
            }
        }
        let generation = snapshot.generation;
        self.entries.push_back(Entry {
            tick: snapshot.tick,
            generation,
            bytes,
            snapshot: Arc::new(snapshot),
            outstanding: Arc::new(AtomicUsize::new(0)),
        });
        self.bytes = self.bytes.saturating_add(bytes);
        self.newest = Some(tick);
        self.stats.appended = self.stats.appended.saturating_add(1);
        self.stats.peak_entries = self.stats.peak_entries.max(self.entries.len());
        self.stats.peak_bytes = self.stats.peak_bytes.max(self.bytes);
        Ok(())
    }

    fn lease_of(&mut self, index: usize) -> Option<TickLease> {
        let entry = self.entries.get(index)?;
        entry.outstanding.fetch_add(1, Ordering::AcqRel);
        self.stats.leases_issued = self.stats.leases_issued.saturating_add(1);
        Some(TickLease {
            tick: entry.tick,
            generation: entry.generation,
            snapshot: Arc::clone(&entry.snapshot),
            outstanding: Arc::clone(&entry.outstanding),
        })
    }

    /// Lease exactly `tick`, when it is still retained.
    pub fn acquire(&mut self, tick: Tick) -> Option<TickLease> {
        let index = self.entries.iter().position(|entry| entry.tick == tick)?;
        self.lease_of(index)
    }

    /// Lease the newest retained tick.
    ///
    /// `acquire_latest` never selects a future tick because the history only
    /// ever holds published ones; the audio-gated selection the plan describes
    /// belongs to presentation, which calls [`Self::acquire_at_or_before`].
    pub fn acquire_latest(&mut self) -> Option<TickLease> {
        let index = self.entries.len().checked_sub(1)?;
        self.lease_of(index)
    }

    /// Lease the newest retained tick at or before `tick`: the presentation
    /// selection rule, driven by the audio timeline rather than by a redraw.
    pub fn acquire_at_or_before(&mut self, tick: Tick) -> Option<TickLease> {
        let index = self
            .entries
            .iter()
            .rposition(|entry| entry.tick.0 <= tick.0)?;
        self.lease_of(index)
    }

    /// Read a retained snapshot without taking a lease. Used by digests and
    /// tests; it borrows the history, so it cannot outlive an eviction.
    pub fn peek(&self, tick: Tick) -> Option<&TickSnapshot> {
        self.entries
            .iter()
            .find(|entry| entry.tick == tick)
            .map(|entry| entry.snapshot.as_ref())
    }

    /// Retained ticks, oldest first. An explicit ordered walk, never a map.
    pub fn ticks(&self) -> impl Iterator<Item = Tick> + '_ {
        self.entries.iter().map(|entry| entry.tick)
    }

    /// Retire the whole timeline: a restore or an invalidation replaces it.
    ///
    /// The ring is emptied and the ordering watermark reset so the new
    /// generation may republish from any tick. Outstanding leases are *not*
    /// touched: each holds its own `Arc`, so its bytes stay valid and readable
    /// until the reader drops it — the ring simply stops referring to them.
    /// That is the difference between retiring a timeline (explicit, at a
    /// generation boundary) and recycling a slot underneath a reader (refused
    /// by [`HistoryError::Leased`]).
    pub fn retire(&mut self) {
        let retired = self.entries.len() as u64;
        self.entries.clear();
        self.bytes = 0;
        self.newest = None;
        self.stats.evicted = self.stats.evicted.saturating_add(retired);
    }
}
