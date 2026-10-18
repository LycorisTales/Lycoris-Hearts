//! Deterministic clock credits and the source-work service boundary.
//!
//! This clock is the named portable 60 Hz IOP / 48 kHz DMA policy. Device queue
//! depth and endpoint consumption never produce credits or native readiness.
use crate::{
    bgm_control::{
        BgmControlSnapshot, BgmController, BgmOrigin, BgmReceipt, BgmReceiptKind, BgmSourceCommand,
        MAX_BGM_COMMANDS, MAX_BGM_EFFECTS, QualifiedBgmInit, StampedBgmEffect,
        StampedBgmSourceCommand,
    },
    bgm_source::{
        BgmBoundary, BgmBoundaryKind, BgmCheckedPredecessor, BgmOutputSpan, BgmOwnedHead,
        BgmPreparedAdmission, BgmRuntimeFingerprint, BgmSourceStep, BgmWorkBudget, BgmWorkState,
    },
};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard},
};

/// Optional bounded wall-time attribution. Never contributes to a source
/// checkpoint, credit, readiness predicate, digest, or PCM sample.
pub(super) struct BgmCostProbe {
    scope: &'static str,
    tick: u64,
    credit: Option<BgmClockCredit>,
    cursor: std::time::Instant,
    phases: [u128; 6],
    recorded: usize,
}
impl BgmCostProbe {
    pub(super) fn start(
        scope: &'static str,
        tick: u64,
        credit: Option<BgmClockCredit>,
    ) -> Option<Self> {
        use std::sync::{
            OnceLock,
            atomic::{AtomicU64, Ordering},
        };
        static ENABLED_RANGE: OnceLock<Option<(u64, u64)>> = OnceLock::new();
        static ROWS: AtomicU64 = AtomicU64::new(0);
        let range = *ENABLED_RANGE.get_or_init(|| {
            std::env::var_os("LYCORIS_BGM_COST_PROBE")
                .filter(|value| value != "0")
                .map(|_| {
                    let from = std::env::var("LYCORIS_BGM_COST_PROBE_START_TICK")
                        .ok()
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0);
                    let through = std::env::var("LYCORIS_BGM_COST_PROBE_END_TICK")
                        .ok()
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(u64::MAX);
                    (from, through)
                })
        });
        let (from, through) = range?;
        // Drain well after the selected native window. The field's bounded
        // picture queue cannot retain the window's pictures for 32 Runs.
        // No diagnostic file/stderr write occurs inside that window.
        if tick > through.saturating_add(32) {
            static FLUSHED_AFTER_RANGE: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !FLUSHED_AFTER_RANGE.swap(true, Ordering::Relaxed) {
                flush_bgm_cost_probe();
            }
        }
        if tick < from
            || tick > through
            || ROWS
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |rows| {
                    (rows < 4_096).then_some(rows + 1)
                })
                .is_err()
        {
            return None;
        }
        // Allocate the bounded host-only buffer before starting this scope.
        let _ = bgm_cost_rows();
        Some(Self {
            scope,
            tick,
            credit,
            cursor: std::time::Instant::now(),
            phases: [0; 6],
            recorded: 0,
        })
    }
    pub(super) fn mark(&mut self) {
        if let Some(phase) = self.phases.get_mut(self.recorded) {
            *phase = self.cursor.elapsed().as_micros();
            self.recorded += 1;
            self.cursor = std::time::Instant::now();
        }
    }
}
#[derive(Clone, Copy)]
struct BgmCostRecord {
    scope: &'static str,
    tick: u64,
    credit: Option<BgmClockCredit>,
    phases: [u128; 6],
    recorded: usize,
    tail_us: u128,
}

fn bgm_cost_rows() -> &'static Mutex<Vec<BgmCostRecord>> {
    static ROWS: std::sync::OnceLock<Mutex<Vec<BgmCostRecord>>> = std::sync::OnceLock::new();
    ROWS.get_or_init(|| Mutex::new(Vec::with_capacity(4_096)))
}

impl Drop for BgmCostProbe {
    fn drop(&mut self) {
        let row = BgmCostRecord {
            scope: self.scope,
            tick: self.tick,
            credit: self.credit,
            phases: self.phases,
            recorded: self.recorded,
            tail_us: self.cursor.elapsed().as_micros(),
        };
        // A poisoned or full diagnostic sink never changes source admission.
        if let Ok(mut rows) = bgm_cost_rows().lock()
            && rows.len() < 4_096
        {
            rows.push(row);
        }
    }
}

fn flush_bgm_cost_probe() {
    use std::io::Write;
    let Ok(mut rows) = bgm_cost_rows().lock() else {
        return;
    };
    if rows.is_empty() {
        return;
    }
    let write_rows = |writer: &mut dyn Write| -> io::Result<()> {
        for row in rows.iter() {
            let [p0, p1, p2, p3, p4, p5] = row.phases;
            writeln!(
                writer,
                "BGM_COST_PROBE scope={} tick={} serial={} kind={:?} recorded={} \
                 p0_us={p0} p1_us={p1} p2_us={p2} p3_us={p3} p4_us={p4} p5_us={p5} tail_us={}",
                row.scope,
                row.tick,
                row.credit.map_or(0, |credit| credit.serial),
                row.credit.map(|credit| credit.kind),
                row.recorded,
                row.tail_us,
            )?;
        }
        writer.flush()
    };
    let result = if let Some(path) = std::env::var_os("LYCORIS_BGM_COST_PROBE_FILE") {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|file| {
                let mut writer = std::io::BufWriter::with_capacity(1024 * 1024, file);
                write_rows(&mut writer)
            })
    } else {
        let stderr = std::io::stderr();
        let mut writer = std::io::BufWriter::with_capacity(1024 * 1024, stderr.lock());
        write_rows(&mut writer)
    };
    rows.clear();
    if let Err(error) = result {
        eprintln!("BGM_COST_PROBE_WRITE_FAILED {error}");
    }
}

pub const BGM_DMA_FRAMES_PER_CREDIT: u32 = 800;
/// Input guard on a supplied (lycostate/restore) clock journal, the same
/// budget as the lycostate's 20M-boundary transcript. It is not a play limit:
/// a live journal grows with the session like the transcript, by up to two
/// spans per held credit (a Run slower than 60 Hz alternates BeforeRun and
/// Held), and an over-budget session only refuses its lycostate save.
pub const MAX_BGM_CREDIT_SPANS: usize = 20_000_000;
pub const MAX_BGM_CALLBACKS: usize = 128;
pub const MAX_BGM_DELIVERY_BATCHES: usize = 8;
pub const MAX_BGM_DELIVERY_SPANS: usize = 8;
pub const MAX_BGM_DELIVERY_PCM_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmCreditKind {
    /// Before the named Run; after any held credits of the preceding Run.
    BeforeRun,
    /// After the named completed Run, without advancing its EE clock.
    Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmClockCredit {
    pub serial: u64,
    pub ee_tick: u64,
    pub iop_frame: u64,
    pub kind: BgmCreditKind,
    pub dma_frames: u32,
}

/// Lossless run-length encoding of explicit admitted clock inputs. Work stages
/// and decoded PCM are regenerated, never inferred from the span's count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmCreditSpan {
    pub first_serial: u64,
    pub first_tick: u64,
    pub first_iop_frame: u64,
    pub kind: BgmCreditKind,
    pub count: u32,
}

impl BgmCreditSpan {
    pub fn credit(self, index: u32) -> io::Result<BgmClockCredit> {
        if index >= self.count || self.count == 0 {
            return Err(invalid("BGM credit span index exceeds its admitted count"));
        }
        Ok(BgmClockCredit {
            serial: self
                .first_serial
                .checked_add(u64::from(index))
                .ok_or_else(|| invalid("BGM credit serial overflow"))?,
            ee_tick: match self.kind {
                BgmCreditKind::BeforeRun => self
                    .first_tick
                    .checked_add(u64::from(index))
                    .ok_or_else(|| invalid("BGM credit tick overflow"))?,
                BgmCreditKind::Held => self.first_tick,
            },
            iop_frame: self
                .first_iop_frame
                .checked_add(u64::from(index))
                .ok_or_else(|| invalid("BGM IOP ordinal overflow"))?,
            kind: self.kind,
            dma_frames: BGM_DMA_FRAMES_PER_CREDIT,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BgmClockState {
    pub accepted_serial: u64,
    pub iop_frame: u64,
    pub ee_tick: u64,
    pub held_at_tick: u32,
}

impl BgmClockState {
    pub fn next(&self, kind: BgmCreditKind, ee_tick: u64) -> io::Result<BgmClockCredit> {
        let credit = BgmClockCredit {
            serial: self
                .accepted_serial
                .checked_add(1)
                .ok_or_else(|| invalid("BGM clock serial overflow"))?,
            ee_tick,
            iop_frame: self
                .iop_frame
                .checked_add(1)
                .ok_or_else(|| invalid("BGM IOP clock overflow"))?,
            kind,
            dma_frames: BGM_DMA_FRAMES_PER_CREDIT,
        };
        self.accepted(credit)?;
        Ok(credit)
    }

    /// Validate a candidate before any mutable decoder or clock state commits.
    pub fn accepted(self, credit: BgmClockCredit) -> io::Result<Self> {
        if Some(credit.serial) != self.accepted_serial.checked_add(1)
            || Some(credit.iop_frame) != self.iop_frame.checked_add(1)
            || credit.dma_frames != BGM_DMA_FRAMES_PER_CREDIT
        {
            return Err(invalid(
                "BGM clock credit is stale, skipped or incompatible",
            ));
        }
        let held_at_tick = match credit.kind {
            BgmCreditKind::BeforeRun => {
                if Some(credit.ee_tick) != self.ee_tick.checked_add(1) {
                    return Err(invalid("BGM ordinary credit must name the next Run"));
                }
                0
            }
            // A host hold (the Settings screen, where the native camp config
            // kept running Runs) lasts as long as the player leaves it open;
            // only the counter's width bounds it.
            BgmCreditKind::Held => {
                if credit.ee_tick != self.ee_tick {
                    return Err(invalid("BGM held credit names another Run"));
                }
                self.held_at_tick
                    .checked_add(1)
                    .ok_or_else(|| invalid("BGM held credit count overflow"))?
            }
        };
        Ok(Self {
            accepted_serial: credit.serial,
            iop_frame: credit.iop_frame,
            ee_tick: credit.ee_tick,
            held_at_tick,
        })
    }

    /// [`Self::accepted`] over a whole span: its first credit is checked
    /// against this clock and the rest follow it by the span's construction.
    fn accepted_span(self, span: BgmCreditSpan) -> io::Result<Self> {
        let last = span
            .count
            .checked_sub(1)
            .ok_or_else(|| invalid("BGM credit span has an invalid count"))?;
        let first = self.accepted(span.credit(0)?)?;
        let end = span.credit(last)?;
        Ok(Self {
            accepted_serial: end.serial,
            iop_frame: end.iop_frame,
            ee_tick: end.ee_tick,
            held_at_tick: match span.kind {
                BgmCreditKind::BeforeRun => 0,
                BgmCreditKind::Held => first
                    .held_at_tick
                    .checked_add(last)
                    .ok_or_else(|| invalid("BGM held credit count overflow"))?,
            },
        })
    }

    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(0x4247_4331);
        for value in [self.accepted_serial, self.iop_frame, self.ee_tick] {
            word(value as u32);
            word((value >> 32) as u32);
        }
        word(self.held_at_tick);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BgmCreditJournal {
    spans: Vec<BgmCreditSpan>,
    clock: BgmClockState,
}

impl BgmCreditJournal {
    pub fn from_spans(spans: Vec<BgmCreditSpan>, target_tick: u64) -> io::Result<Self> {
        if spans.len() > MAX_BGM_CREDIT_SPANS {
            return Err(invalid("BGM credit journal exceeds its span bound"));
        }
        let mut journal = Self::default();
        // One check per span, so a multi-hour session restores in O(spans).
        for span in spans {
            let next = journal.clock.accepted_span(span)?;
            if next.ee_tick > target_tick {
                return Err(invalid("BGM credit exceeds the replay target"));
            }
            journal.append(span)?;
            journal.clock = next;
        }
        Ok(journal)
    }

    pub fn push(&mut self, credit: BgmClockCredit) -> io::Result<()> {
        let next = self.clock.accepted(credit)?;
        self.append(BgmCreditSpan {
            first_serial: credit.serial,
            first_tick: credit.ee_tick,
            first_iop_frame: credit.iop_frame,
            kind: credit.kind,
            count: 1,
        })?;
        self.clock = next;
        Ok(())
    }

    /// Coalesce an accepted span exactly as credit-by-credit pushes would:
    /// fill the last span to `u32::MAX`, then start another.
    fn append(&mut self, span: BgmCreditSpan) -> io::Result<()> {
        let moved = match self.spans.last() {
            Some(last) if extends(last, &span.credit(0)?) => {
                (u32::MAX - last.count).min(span.count)
            }
            _ => 0,
        };
        let rest = if moved < span.count {
            let start = span.credit(moved)?;
            Some(BgmCreditSpan {
                first_serial: start.serial,
                first_tick: start.ee_tick,
                first_iop_frame: start.iop_frame,
                kind: span.kind,
                count: span.count - moved,
            })
        } else {
            None
        };
        if let Some(last) = self.spans.last_mut()
            && moved > 0
        {
            last.count += moved;
        }
        self.spans.extend(rest);
        Ok(())
    }

    pub fn spans(&self) -> &[BgmCreditSpan] {
        &self.spans
    }
    pub fn clock(&self) -> BgmClockState {
        self.clock
    }

    pub fn credit(&self, serial: u64) -> Option<BgmClockCredit> {
        let index = self
            .spans
            .partition_point(|span| span.first_serial <= serial)
            .checked_sub(1)?;
        let span = self.spans[index];
        let offset = u32::try_from(serial.checked_sub(span.first_serial)?).ok()?;
        span.credit(offset).ok()
    }

    /// Fork at an exact accepted service cut, retaining pre-target held work.
    pub fn through(&self, serial: u64) -> io::Result<Self> {
        if serial > self.clock.accepted_serial {
            return Err(invalid("BGM fork is beyond retained clock history"));
        }
        let mut spans = Vec::new();
        for span in &self.spans {
            if span.first_serial > serial {
                break;
            }
            let mut kept = *span;
            kept.count = u32::try_from(serial - span.first_serial + 1)
                .unwrap_or(u32::MAX)
                .min(span.count);
            spans.push(kept);
        }
        Self::from_spans(spans, self.clock.ee_tick)
    }

    pub fn retained_bytes(&self) -> usize {
        self.spans.capacity() * std::mem::size_of::<BgmCreditSpan>()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmBarrierKind {
    Run,
    Save,
    Seek,
    Checkpoint,
    Shutdown,
    Hold,
}

/// Logical ownership cursor. The external attachment is deliberately separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BgmServiceCut {
    pub ee_tick: u64,
    pub service_serial: u64,
    pub accepted_credit: u64,
}

impl From<BgmClockState> for BgmServiceCut {
    fn from(clock: BgmClockState) -> Self {
        Self {
            ee_tick: clock.ee_tick,
            service_serial: clock.accepted_serial,
            accepted_credit: clock.accepted_serial,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BgmDispatch {
    #[default]
    LegacyRequests,
    NativeCommitted(BgmCommittedBatch),
}

impl BgmDispatch {
    pub fn retained_bytes(&self) -> usize {
        match self {
            Self::LegacyRequests => 0,
            Self::NativeCommitted(batch) => batch_retained_bytes(batch),
        }
    }
}

/// One accepted logical clock credit. Empty output still owns this ordinal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgmCommittedBatch {
    pub session_generation: u64,
    pub ee_tick: u64,
    pub service_serial: u64,
    pub control: BgmControlSnapshot,
    pub effects: Arc<[StampedBgmEffect]>,
    pub output: Arc<[BgmOutputSpan]>,
    pub sound_output: Option<crate::native_sound::NativeSoundPcm>,
}

impl BgmCommittedBatch {
    pub fn pcm_bytes(&self) -> usize {
        self.output
            .iter()
            .map(|span| span.pcm.len() * std::mem::size_of::<[i16; 2]>())
            .sum::<usize>()
            + self.sound_output.as_ref().map_or(0, |output| {
                output.pcm.len() * 4 + output.alternate_pcm.as_ref().map_or(0, |pcm| pcm.len() * 4)
            })
    }
    pub fn last_span_serial(&self) -> Option<u64> {
        self.output.last().map(|span| span.span_serial)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmBatchDisposition {
    Accepted,
    Duplicate,
    Discarded,
    DeliveryOverrun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmBatchAck {
    pub session_generation: u64,
    pub service_serial: u64,
    pub disposition: BgmBatchDisposition,
}

/// A physical delivery gap is reported without changing any logical credit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgmDeliveryOverrun {
    pub first_service_serial: u64,
    pub last_service_serial: u64,
    pub first_span_serial: Option<u64>,
    pub last_span_serial: Option<u64>,
    pub dropped_batches: u64,
    pub dropped_spans: u64,
    pub dropped_pcm_bytes: u64,
}

impl BgmDeliveryOverrun {
    fn include(&mut self, batch: &BgmCommittedBatch) {
        self.first_service_serial = self.first_service_serial.min(batch.service_serial);
        self.last_service_serial = self.last_service_serial.max(batch.service_serial);
        if let Some(first) = batch.output.first().map(|span| span.span_serial) {
            self.first_span_serial =
                Some(self.first_span_serial.map_or(first, |old| old.min(first)));
        }
        if let Some(last) = batch.last_span_serial() {
            self.last_span_serial = Some(self.last_span_serial.map_or(last, |old| old.max(last)));
        }
        self.dropped_batches = self.dropped_batches.saturating_add(1);
        self.dropped_spans = self.dropped_spans.saturating_add(batch.output.len() as u64);
        self.dropped_pcm_bytes = self
            .dropped_pcm_bytes
            .saturating_add(batch.pcm_bytes() as u64);
    }
    fn from_batch(batch: &BgmCommittedBatch) -> Self {
        let mut gap = Self {
            first_service_serial: batch.service_serial,
            last_service_serial: batch.service_serial,
            first_span_serial: None,
            last_span_serial: None,
            dropped_batches: 0,
            dropped_spans: 0,
            dropped_pcm_bytes: 0,
        };
        gap.include(batch);
        gap
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmRestoreDelivery {
    /// Canonical replay already consumed every through-cut DMA span.
    Discard,
    /// Explicit in-process attachment handoff, before canonical reconstruction.
    Retain,
}

#[derive(Debug, Clone)]
pub struct BgmServiceStatus {
    pub session_generation: u64,
    pub cut: BgmServiceCut,
    pub clock: BgmClockState,
    pub frozen: bool,
    pub in_flight: bool,
    pub staged_run: bool,
    pub barrier: Option<BgmBarrierKind>,
    pub failure: Option<String>,
    pub last_output_span_serial: u64,
    pub queued_batches: usize,
    pub queued_spans: usize,
    pub queued_pcm_bytes: usize,
    pub first_queued_service_serial: Option<u64>,
    pub last_queued_service_serial: Option<u64>,
    pub last_acknowledged_service_serial: u64,
    pub delivery_overrun: Option<BgmDeliveryOverrun>,
}

/// An owned numeric source checkpoint. Immutable source descriptors/PCM may be
/// shared, but no mutable service/provider is authoritative for this cut.
#[derive(Debug, Clone)]
pub struct BgmFrozenCut {
    pub cut: BgmServiceCut,
    pub work: BgmWorkState,
    pub control: BgmControlSnapshot,
    pub pending_commands: Vec<StampedBgmSourceCommand>,
    pub callbacks: Vec<BgmReceipt>,
    pub consumed_receipt: u64,
    pub last_operation_serial: u64,
    pub failure: Option<String>,
    /// Exact eligible immutable admissions at this cut. Provider cache warmth
    /// cannot add a future source through a restored held-credit boundary.
    pub prepared: Vec<BgmPreparedAdmission>,
    clock: BgmClockState,
    // Bounded physical transport is retained for an explicit direct handoff.
    // It never contributes to portable readiness or a future-state digest.
    held_batches: VecDeque<BgmCommittedBatch>,
    last_acknowledged_service_serial: u64,
    delivery_overrun: Option<BgmDeliveryOverrun>,
}

impl BgmFrozenCut {
    pub fn clock(&self) -> BgmClockState {
        self.clock
    }
    pub fn source_boundary(&self, ee_tick: u64) -> BgmBoundary {
        BgmBoundary {
            ee_tick,
            kind: BgmBoundaryKind::Sound,
            ..self.work.last_boundary
        }
    }
    pub fn last_output_span_serial(&self) -> u64 {
        self.work.next_span_serial.saturating_sub(1)
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        // BGS2 explicitly identifies the runtime RapidHash fingerprint fold.
        // Public mutable cuts freshly hash all current words, including shared
        // sound descendants. This is not a SHA-256-shaped token or a cache.
        word(0x4247_5332);
        self.clock.fold_digest(word);
        let work_fingerprint = self.work.runtime_fingerprint();
        fold64(work_fingerprint.0, word);
        self.control.fold_digest(word);
        fold64(self.consumed_receipt, word);
        fold64(self.last_operation_serial, word);
        word(self.pending_commands.len() as u32);
        for command in &self.pending_commands {
            fold_command(command, word);
        }
        word(self.callbacks.len() as u32);
        for receipt in &self.callbacks {
            fold_receipt(receipt, word);
        }
        word(self.prepared.len() as u32);
        for admission in &self.prepared {
            admission.descriptor.fold_digest(word);
        }
        // A refused attempt has no accepted credit and is recorded by the
        // accuracy-stop transcript. Neither that external admission fault nor
        // physical delivery changes the last accepted portable source head.
    }
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.work.retained_bytes()
            + self.control.retained_bytes()
            + self.pending_commands.capacity() * std::mem::size_of::<StampedBgmSourceCommand>()
            + self.callbacks.capacity() * std::mem::size_of::<BgmReceipt>()
            + self
                .callbacks
                .iter()
                .map(|receipt| match &receipt.kind {
                    BgmReceiptKind::Unsupported { reason } => reason.capacity(),
                    BgmReceiptKind::Sound(receipt) => receipt.retained_bytes(),
                    _ => 0,
                })
                .sum::<usize>()
            + self.failure.as_ref().map_or(0, String::capacity)
            + self.prepared.capacity() * std::mem::size_of::<BgmPreparedAdmission>()
            + self
                .prepared
                .iter()
                .map(|admission| {
                    admission.work.retained_bytes()
                        + std::mem::size_of::<crate::bgm_source::BgmSourceDescriptor>()
                        + admission
                            .descriptor
                            .source_revision
                            .as_ref()
                            .map_or(0, String::capacity)
                })
                .sum::<usize>()
            + self.held_batches.capacity() * std::mem::size_of::<BgmCommittedBatch>()
            + self
                .held_batches
                .iter()
                .map(batch_retained_bytes)
                .sum::<usize>()
    }
    pub fn validate(&self) -> io::Result<()> {
        self.work.validate()?;
        self.control
            .validate()
            .map_err(|error| invalid(&error.to_string()))?;
        if self.cut != self.clock.into()
            || self.work.profile != self.control.profile
            || self.work.last_boundary.ee_tick != self.clock.ee_tick
            || self.work.last_boundary.iop_frame != self.clock.iop_frame
            || self.work.last_credit_serial != self.clock.accepted_serial
            || self.work.controls.iop_frame != self.clock.iop_frame
            || self.pending_commands.len() > MAX_BGM_COMMANDS
            || self.callbacks.len() > MAX_BGM_CALLBACKS
            || self.prepared.len() > usize::from(self.control.profile.prepared_capacity)
            || self.work.next_receipt_serial == 0
            || self.work.next_span_serial == 0
            || self.consumed_receipt >= self.work.next_receipt_serial
            || self.control.last_receipt != self.consumed_receipt
            || self.last_operation_serial >= self.control.next_serial
        {
            return Err(invalid(
                "BGM cut clock, controller, source or retained cursor mismatch",
            ));
        }
        if self.work.sound.as_ref().map(|sound| sound.profile())
            != self.control.sound.as_ref().map(|sound| &sound.profile)
        {
            return Err(invalid(
                "native sound source and EE control have different qualification",
            ));
        }
        let mut command_serial = 0;
        for command in &self.pending_commands {
            if command.serial <= command_serial
                || command.serial > self.last_operation_serial
                || command.serial <= self.work.last_command_serial
                || command.boundary.ee_tick > self.clock.ee_tick
                || command.boundary.service_serial > self.work.last_boundary.service_serial
                || command.boundary.iop_frame > self.clock.iop_frame
            {
                return Err(invalid("BGM cut retains an out-of-order or future command"));
            }
            command_serial = command.serial;
        }
        let mut receipt_serial = self.consumed_receipt;
        for receipt in &self.callbacks {
            if receipt.serial
                != receipt_serial
                    .checked_add(1)
                    .ok_or_else(|| invalid("BGM receipt cursor overflow"))?
                || receipt.boundary.service_serial > self.work.last_boundary.service_serial
                || receipt.boundary.ee_tick > self.clock.ee_tick
                || receipt.boundary.iop_frame > self.clock.iop_frame
                || receipt
                    .command_serial
                    .is_some_and(|serial| serial == 0 || serial > self.last_operation_serial)
            {
                return Err(invalid(
                    "BGM cut retains a skipped or future source callback",
                ));
            }
            receipt_serial = receipt.serial;
        }
        if receipt_serial.checked_add(1) != Some(self.work.next_receipt_serial) {
            return Err(invalid("BGM cut lost an unconsumed source callback"));
        }
        let mut music = 0;
        for admission in &self.prepared {
            admission.validate()?;
            if admission.descriptor.music <= music {
                return Err(invalid(
                    "BGM cut eligible source identities are unordered or duplicated",
                ));
            }
            music = admission.descriptor.music;
        }
        for owner in self.work.current.iter() {
            let admission = self
                .prepared
                .iter()
                .find(|admission| admission.descriptor.music == owner.descriptor.music)
                .ok_or_else(|| {
                    invalid("BGM cut current source lost its eligible immutable admission")
                })?;
            if descriptor_digest(&admission.descriptor) != descriptor_digest(&owner.descriptor) {
                return Err(invalid(
                    "BGM cut current source eligibility identity differs",
                ));
            }
            admission.work.validate_checkpoint(&owner.checkpoint)?;
        }
        if let Some(owner) = &self.work.retained {
            if !self.prepared.iter().any(|admission| {
                descriptor_digest(&admission.descriptor) == descriptor_digest(&owner.descriptor)
            }) {
                return Err(invalid(
                    "BGM cut retained producer lost its eligible immutable admission",
                ));
            }
        }
        validate_delivery(&self.held_batches, self.clock.accepted_serial)?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct BgmStagedRun {
    pub from: BgmServiceCut,
    pub candidate: BgmFrozenCut,
}

#[derive(Debug, Clone)]
pub struct BgmRunCommit {
    pub from: BgmServiceCut,
    pub ee_tick: u64,
    pub controller: BgmControlSnapshot,
    pub consumed_receipt: u64,
    pub commands: Arc<[StampedBgmSourceCommand]>,
    pub effects: Arc<[StampedBgmEffect]>,
}

#[derive(Debug, Clone)]
pub struct BgmRunCommitted {
    pub frozen: BgmFrozenCut,
    pub batch: BgmCommittedBatch,
}

pub trait BgmServicePort: Send + Sync {
    fn profile(&self) -> QualifiedBgmInit;
    fn bind_prepared(&self, admission: BgmPreparedAdmission) -> io::Result<()>;
    fn prepared_demands(&self) -> io::Result<Vec<u32>>;
    fn bind_sound_bank(
        &self,
        _admission: crate::native_sound::NativeSoundBankAdmission,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "native sound bank has no source service",
        ))
    }
    fn sound_demands(&self) -> io::Result<Vec<crate::native_sound::NativeSePlay>> {
        Ok(Vec::new())
    }
    fn sound_bank_load_demands(&self) -> io::Result<Vec<crate::native_sound::NativeBankLoad>> {
        Ok(Vec::new())
    }
    fn admit_credit(&self, credit: BgmClockCredit) -> io::Result<()>;
    fn held_credit(&self, ee_tick: u64) -> io::Result<Option<BgmServiceCut>>;
    fn freeze(&self, kind: BgmBarrierKind) -> io::Result<BgmFrozenCut>;
    fn stage_before_run(&self, credit: BgmClockCredit) -> io::Result<BgmStagedRun>;
    fn commit_run(&self, commit: BgmRunCommit) -> io::Result<BgmRunCommitted>;
    fn abort_run(&self, from: BgmServiceCut) -> io::Result<()>;
    fn resume(&self, from: BgmServiceCut) -> io::Result<()>;
    fn restore(&self, saved: BgmFrozenCut, attachment: u64) -> io::Result<()>;
    fn restore_with_delivery(
        &self,
        saved: BgmFrozenCut,
        attachment: u64,
        delivery: BgmRestoreDelivery,
    ) -> io::Result<()>;
    fn restore_with_journal(
        &self,
        saved: BgmFrozenCut,
        attachment: u64,
        spans: Vec<BgmCreditSpan>,
        delivery: BgmRestoreDelivery,
    ) -> io::Result<()>;
    fn journal_through(&self, serial: u64) -> io::Result<Vec<BgmCreditSpan>>;
    fn cut(&self) -> io::Result<BgmServiceCut>;
    fn committed_control(&self) -> io::Result<Option<BgmControlSnapshot>>;
    fn status(&self) -> io::Result<BgmServiceStatus>;
    fn failure(&self) -> Option<String>;
    fn peek_batch(&self) -> io::Result<Option<BgmCommittedBatch>>;
    fn ack_batch(&self, ack: BgmBatchAck) -> io::Result<()>;
    /// Start a newer physical delivery epoch after a delivery overrun. None
    /// while a job, staged Run or barrier owns the head (retry later).
    fn rebind_delivery(&self, _attachment: u64) -> io::Result<Option<BgmDeliveryRebind>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "BGM service has no physical delivery rebind",
        ))
    }
}

/// Where a rebound physical consumer resumes: every batch through this cut
/// was produced under the previous epoch, and the next one continues it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmDeliveryRebind {
    pub ee_tick: u64,
    pub service_serial: u64,
    pub iop_frame: u64,
    pub span_serial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BgmLease {
    id: u64,
    attachment: u64,
    from: BgmServiceCut,
    before_fingerprint: BgmRuntimeFingerprint,
}

#[derive(Debug, Clone)]
struct BgmStagedCandidate {
    from: BgmServiceCut,
    credit: BgmClockCredit,
    work: Arc<BgmOwnedHead>,
    callbacks: Vec<BgmReceipt>,
    output: Arc<[BgmOutputSpan]>,
    sound_output: Option<crate::native_sound::NativeSoundPcm>,
    pending_commands: Vec<StampedBgmSourceCommand>,
    prepared: Vec<BgmPreparedAdmission>,
}

struct BgmJob {
    lease: BgmLease,
    credit: BgmClockCredit,
    head: BgmCheckedPredecessor,
    commands: Vec<StampedBgmSourceCommand>,
    prepared: Vec<BgmPreparedAdmission>,
    sound_banks: Vec<crate::native_sound::NativeSoundBankAdmission>,
}

#[derive(Debug)]
struct BgmLedger {
    attachment: u64,
    head: Arc<BgmOwnedHead>,
    journal: BgmCreditJournal,
    /// Retained canonical future, selected by a rewind without truncating it.
    /// None while it is exactly `journal`, so ordinary play keeps one copy.
    journal_tip: Option<BgmCreditJournal>,
    control: BgmControlSnapshot,
    pending_commands: Vec<StampedBgmSourceCommand>,
    callbacks: Vec<BgmReceipt>,
    consumed_receipt: u64,
    last_operation_serial: u64,
    prepared: BTreeMap<u32, BgmPreparedAdmission>,
    pending_prepared: Option<BTreeMap<u32, BgmPreparedAdmission>>,
    pending_sound_banks: Vec<crate::native_sound::NativeSoundBankAdmission>,
    frozen: bool,
    barrier: Option<BgmBarrierKind>,
    in_flight: Option<BgmLease>,
    next_lease: u64,
    staged: Option<BgmStagedCandidate>,
    failure: Option<String>,
    held_batches: VecDeque<BgmCommittedBatch>,
    last_acknowledged_service_serial: u64,
    delivery_overrun: Option<BgmDeliveryOverrun>,
}

impl BgmLedger {
    fn cut(&self) -> BgmServiceCut {
        self.journal.clock().into()
    }
    fn logical_failure(&self) -> Option<String> {
        self.failure
            .clone()
            .or_else(|| {
                self.callbacks
                    .iter()
                    .find_map(|receipt| match &receipt.kind {
                        BgmReceiptKind::Unsupported { reason } => Some(reason.clone()),
                        _ => None,
                    })
            })
            .or_else(|| {
                self.head
                    .current
                    .as_ref()
                    .and_then(|owner| owner.fault.clone())
            })
    }
    fn frozen_cut(&self) -> BgmFrozenCut {
        BgmFrozenCut {
            cut: self.cut(),
            work: self.head.as_work().clone(),
            control: self.control.clone(),
            pending_commands: self.pending_commands.clone(),
            callbacks: self.callbacks.clone(),
            consumed_receipt: self.consumed_receipt,
            last_operation_serial: self.last_operation_serial,
            failure: self.logical_failure(),
            clock: self.journal.clock(),
            prepared: self.prepared.values().cloned().collect(),
            held_batches: self.held_batches.clone(),
            last_acknowledged_service_serial: self.last_acknowledged_service_serial,
            delivery_overrun: self.delivery_overrun.clone(),
        }
    }
    fn enqueue_held(&mut self, batch: BgmCommittedBatch) {
        let spans: usize = self.held_batches.iter().map(|row| row.output.len()).sum();
        let bytes: usize = self
            .held_batches
            .iter()
            .map(BgmCommittedBatch::pcm_bytes)
            .sum();
        if self.delivery_overrun.is_some()
            || self.held_batches.len() >= MAX_BGM_DELIVERY_BATCHES
            || spans + batch.output.len() > MAX_BGM_DELIVERY_SPANS
            || bytes + batch.pcm_bytes() > MAX_BGM_DELIVERY_PCM_BYTES
        {
            match &mut self.delivery_overrun {
                Some(gap) => gap.include(&batch),
                None => self.delivery_overrun = Some(BgmDeliveryOverrun::from_batch(&batch)),
            }
        } else {
            self.held_batches.push_back(batch);
        }
    }
}

/// The only mutable BGM source driver. A finite pure job runs outside the lock;
/// a barrier closes admission before joining that one job.
#[derive(Debug)]
pub struct BgmService {
    profile: QualifiedBgmInit,
    ledger: Mutex<BgmLedger>,
    joined: Condvar,
}

// Final-owner destruction is a fallback for a bounded diagnostic stopped
// before its post-window drain. No source work is created or skipped here.
impl Drop for BgmService {
    fn drop(&mut self) {
        // Avoid allocating the diagnostic buffer for ordinary probe-off play.
        if std::env::var_os("LYCORIS_BGM_COST_PROBE").is_some_and(|value| value != "0") {
            flush_bgm_cost_probe();
        }
    }
}

impl BgmService {
    pub fn new(profile: QualifiedBgmInit) -> io::Result<Self> {
        Self::new_optional_sound(profile, None)
    }
    pub fn new_with_sound(
        profile: QualifiedBgmInit,
        sound: Arc<dyn crate::native_sound::NativeSoundWork>,
    ) -> io::Result<Self> {
        Self::new_optional_sound(profile, Some(sound))
    }
    fn new_optional_sound(
        profile: QualifiedBgmInit,
        sound: Option<Arc<dyn crate::native_sound::NativeSoundWork>>,
    ) -> io::Result<Self> {
        let mut controller =
            BgmController::new(profile).map_err(|error| invalid(&error.to_string()))?;
        if let Some(sound) = &sound {
            sound.validate()?;
            if sound.iop_frame() != 0 {
                return Err(invalid(
                    "native sound service must start at its cold IOP cut",
                ));
            }
            controller
                .install_sound(sound.profile().clone())
                .map_err(|error| invalid(&error.to_string()))?;
        }
        let control = controller.snapshot();
        let mut head = BgmWorkState::new(profile)?;
        head.sound = sound;
        Ok(Self {
            profile,
            ledger: Mutex::new(BgmLedger {
                attachment: 0,
                head: BgmOwnedHead::seal(head),
                journal: BgmCreditJournal::default(),
                journal_tip: None,
                control,
                pending_commands: Vec::new(),
                callbacks: Vec::new(),
                consumed_receipt: 0,
                last_operation_serial: 0,
                prepared: BTreeMap::new(),
                pending_prepared: None,
                pending_sound_banks: Vec::new(),
                frozen: true,
                barrier: Some(BgmBarrierKind::Checkpoint),
                in_flight: None,
                next_lease: 1,
                staged: None,
                failure: None,
                held_batches: VecDeque::new(),
                last_acknowledged_service_serial: 0,
                delivery_overrun: None,
            }),
            joined: Condvar::new(),
        })
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, BgmLedger>> {
        self.ledger
            .lock()
            .map_err(|_| io::Error::other("BGM service ledger lock is poisoned"))
    }

    fn begin_job(&self, credit: BgmClockCredit, staged: bool) -> io::Result<BgmJob> {
        let mut ledger = self.lock()?;
        if let Some(failure) = ledger.logical_failure() {
            return Err(invalid(&failure));
        }
        if ledger.in_flight.is_some()
            || ledger.staged.is_some()
            || (staged && !ledger.frozen)
            || (!staged && ledger.frozen)
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "BGM source admission is closed or leased",
            ));
        }
        if staged != (credit.kind == BgmCreditKind::BeforeRun) {
            return Err(invalid(
                "ordinary BGM credits must be staged with their Run",
            ));
        }
        check_journal_push(&ledger.journal, credit)?;
        let head = BgmCheckedPredecessor::lease(Arc::clone(&ledger.head))?;
        let lease = BgmLease {
            id: ledger.next_lease,
            attachment: ledger.attachment,
            from: ledger.cut(),
            before_fingerprint: head.fingerprint(),
        };
        ledger.next_lease = ledger
            .next_lease
            .checked_add(1)
            .ok_or_else(|| invalid("BGM lease ordinal overflow"))?;
        let prepared = if staged {
            ledger.pending_prepared.as_ref().unwrap_or(&ledger.prepared)
        } else {
            &ledger.prepared
        };
        let job = BgmJob {
            lease,
            credit,
            head,
            commands: ledger.pending_commands.clone(),
            prepared: prepared.values().cloned().collect(),
            sound_banks: if staged {
                ledger.pending_sound_banks.clone()
            } else {
                Vec::new()
            },
        };
        ledger.in_flight = Some(lease);
        Ok(job)
    }

    fn execute_job(&self, job: &BgmJob) -> io::Result<BgmSourceStep> {
        let mut cost = BgmCostProbe::start("service_execute", job.credit.ee_tick, Some(job.credit));
        let budget = BgmWorkBudget::default();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let step = job.head.execute_with_sound(
                &job.prepared,
                &job.sound_banks,
                &job.credit,
                &job.commands,
                budget,
            )?;
            if let Some(cost) = &mut cost {
                cost.mark();
            }
            job.head
                .validate_step(&step, &job.credit, &job.commands, budget)?;
            if let Some(cost) = &mut cost {
                cost.mark();
            }
            if step.before_fingerprint != job.lease.before_fingerprint
                || step.credit_serial != job.credit.serial
                || step.next.profile != self.profile
                || step.receipts.len() > budget.max_receipts as usize
                || step.output.len() > MAX_BGM_DELIVERY_SPANS
                || step
                    .output
                    .iter()
                    .map(|span| span.pcm.len() * 4)
                    .sum::<usize>()
                    > budget.max_output_bytes
            {
                return Err(invalid(
                    "BGM source job exceeded its lease, profile or output budget",
                ));
            }
            Ok(step)
        }));
        let result = result.unwrap_or_else(|_| {
            Err(io::Error::other(
                "BGM finite source job panicked; last complete head retained",
            ))
        });
        if let Some(cost) = &mut cost {
            cost.mark();
        }
        result
    }

    fn finish_job(
        &self,
        job: BgmJob,
        result: io::Result<BgmSourceStep>,
        staged: bool,
    ) -> io::Result<Option<BgmStagedRun>> {
        let mut ledger = self.lock()?;
        // Freshly hash every canonical predecessor word at acceptance. The
        // exact Arc lease and numeric cut remain separate lineage guards;
        // shared sound descendants cannot bypass the fresh traversal.
        if ledger.in_flight != Some(job.lease)
            || ledger.attachment != job.lease.attachment
            || ledger.cut() != job.lease.from
            || !job.head.still_owns(&ledger.head)
            || ledger.pending_commands != job.commands
        {
            if ledger.in_flight == Some(job.lease) {
                ledger.in_flight = None;
            }
            self.joined.notify_all();
            return Err(invalid(
                "BGM source completion no longer owns its predecessor lease",
            ));
        }
        ledger.in_flight = None;
        let completed = (|| {
            let step = result?;
            if ledger.callbacks.len() + step.receipts.len() > MAX_BGM_CALLBACKS {
                return Err(invalid(
                    "BGM unconsumed callback debt exceeds its retained bound",
                ));
            }
            let expected_first = ledger.head.next_receipt_serial;
            let mut serial = expected_first;
            for receipt in &step.receipts {
                if receipt.serial != serial {
                    return Err(invalid(
                        "BGM source callback sequence skipped or duplicated",
                    ));
                }
                serial = serial
                    .checked_add(1)
                    .ok_or_else(|| invalid("BGM callback ordinal overflow"))?;
            }
            if step.next.next_receipt_serial != serial {
                return Err(invalid("BGM source completion lost a generated callback"));
            }
            if step.next.last_command_serial < ledger.head.last_command_serial
                || step.next.last_command_serial
                    > job
                        .commands
                        .last()
                        .map_or(ledger.head.last_command_serial, |row| row.serial)
            {
                return Err(invalid(
                    "BGM source completion consumed commands outside its retained FIFO",
                ));
            }
            let remaining: Vec<_> = job
                .commands
                .iter()
                .filter(|row| row.serial > step.next.last_command_serial)
                .cloned()
                .collect();
            let mut callbacks = ledger.callbacks.clone();
            callbacks.extend(step.receipts);
            // Seal the complete new numeric owner once. No journal, callback
            // or physical output is accepted before its fingerprint is complete.
            let next_head = BgmOwnedHead::seal(step.next);
            if staged {
                let clock = ledger.journal.clock().accepted(job.credit)?;
                let mut candidate = ledger.frozen_cut();
                candidate.cut = clock.into();
                candidate.clock = clock;
                candidate.work = next_head.as_work().clone();
                candidate.callbacks = callbacks.clone();
                candidate.pending_commands = remaining.clone();
                candidate.prepared = job.prepared.clone();
                ledger.staged = Some(BgmStagedCandidate {
                    from: job.lease.from,
                    credit: job.credit,
                    work: next_head,
                    callbacks,
                    output: step.output.into(),
                    sound_output: step.sound_output,
                    pending_commands: remaining,
                    prepared: job.prepared,
                });
                Ok(Some(BgmStagedRun {
                    from: job.lease.from,
                    candidate,
                }))
            } else {
                // All checks precede this atomic acceptance. Delivery capacity
                // below cannot refuse or undo an otherwise valid credit.
                accept_journal_credit(&mut ledger, job.credit)?;
                ledger.head = next_head;
                ledger.callbacks = callbacks;
                ledger.pending_commands = remaining;
                let batch = BgmCommittedBatch {
                    session_generation: ledger.attachment,
                    ee_tick: job.credit.ee_tick,
                    service_serial: job.credit.serial,
                    control: ledger.control.clone(),
                    effects: Arc::from([]),
                    output: step.output.into(),
                    sound_output: step.sound_output,
                };
                ledger.enqueue_held(batch);
                if ledger.logical_failure().is_some() {
                    ledger.frozen = true;
                }
                Ok(None)
            }
        })();
        if let Err(error) = &completed {
            ledger.failure = Some(bounded_failure(&error.to_string()));
            ledger.frozen = true;
        }
        self.joined.notify_all();
        completed
    }

    fn run_credit(&self, credit: BgmClockCredit, staged: bool) -> io::Result<Option<BgmStagedRun>> {
        static PROBE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let start = PROBE
            .get_or_init(|| std::env::var_os("LYCORIS_BGM_WORK_PROBE").is_some())
            .then(std::time::Instant::now);
        let mut cost = BgmCostProbe::start("service_job", credit.ee_tick, Some(credit));
        let job = self.begin_job(credit, staged)?;
        let admitted = start.map(|_| std::time::Instant::now());
        if let Some(cost) = &mut cost {
            cost.mark();
        }
        let result = self.execute_job(&job);
        let executed = start.map(|_| std::time::Instant::now());
        if let Some(cost) = &mut cost {
            cost.mark();
        }
        let completed = self.finish_job(job, result, staged);
        if let Some(cost) = &mut cost {
            cost.mark();
        }
        if let (Some(start), Some(admitted), Some(executed)) = (start, admitted, executed) {
            eprintln!(
                "BGM_WORK tick={} staged={staged} admit_us={} execute_us={} finish_us={}",
                credit.ee_tick,
                admitted.duration_since(start).as_micros(),
                executed.duration_since(admitted).as_micros(),
                executed.elapsed().as_micros()
            );
        }
        completed
    }

    fn restore_owned(
        &self,
        saved: BgmFrozenCut,
        attachment: u64,
        delivery: BgmRestoreDelivery,
        supplied_journal: Option<BgmCreditJournal>,
    ) -> io::Result<()> {
        saved.validate()?;
        if saved.work.profile != self.profile {
            return Err(invalid("BGM restore init profile differs"));
        }
        if supplied_journal
            .as_ref()
            .is_some_and(|journal| journal.clock() != saved.clock)
        {
            return Err(invalid(
                "BGM restore supplied journal does not name the saved exact clock cut",
            ));
        }
        let mut ledger = self.lock()?;
        if !ledger.frozen || ledger.in_flight.is_some() || attachment <= ledger.attachment {
            return Err(invalid(
                "BGM restore requires a joined barrier and a newer external attachment",
            ));
        }
        let explicit = supplied_journal.is_some();
        let journal = match supplied_journal {
            Some(journal) => journal,
            None => {
                let active = ledger.journal.through(saved.cut.accepted_credit);
                match active {
                    Ok(journal) if journal.clock() == saved.clock => journal,
                    _ => ledger
                        .journal_tip
                        .as_ref()
                        .unwrap_or(&ledger.journal)
                        .through(saved.cut.accepted_credit)?,
                }
            }
        };
        if journal.clock() != saved.clock {
            return Err(invalid(
                "BGM restore has no exact retained/reconstructed clock prefix",
            ));
        }
        // A public saved work value can have changed since it was captured.
        // Restore always seals that validated value freshly.
        let restored_head = BgmOwnedHead::seal(saved.work);
        // All fallible checks finish before replacing this attachment. A seek
        // rollback can explicitly reinstall its once-captured canonical prefix
        // even after a new branch has replaced the retained tip.
        if explicit {
            // The tip becomes exactly the installed journal.
            ledger.journal_tip = None;
        } else if ledger.journal_tip.is_none() {
            // Truncating the journal leaves the canonical future in the tip.
            ledger.journal_tip = Some(std::mem::take(&mut ledger.journal));
        }
        ledger.attachment = attachment;
        ledger.head = restored_head;
        ledger.journal = journal;
        if ledger
            .journal_tip
            .as_ref()
            .is_some_and(|tip| tip.clock() == ledger.journal.clock())
        {
            ledger.journal_tip = None;
        }
        ledger.control = saved.control;
        ledger.pending_commands = saved.pending_commands;
        ledger.callbacks = saved.callbacks;
        ledger.prepared = saved
            .prepared
            .into_iter()
            .map(|admission| (admission.descriptor.music, admission))
            .collect();
        ledger.consumed_receipt = saved.consumed_receipt;
        ledger.last_operation_serial = saved.last_operation_serial;
        ledger.failure = match delivery {
            BgmRestoreDelivery::Discard => None,
            BgmRestoreDelivery::Retain => saved.failure,
        };
        ledger.staged = None;
        ledger.pending_prepared = None;
        ledger.pending_sound_banks.clear();
        ledger.barrier = Some(BgmBarrierKind::Seek);
        match delivery {
            BgmRestoreDelivery::Discard => {
                ledger.held_batches.clear();
                ledger.last_acknowledged_service_serial = saved.cut.accepted_credit;
                ledger.delivery_overrun = None;
            }
            BgmRestoreDelivery::Retain => {
                ledger.held_batches = saved.held_batches;
                for batch in &mut ledger.held_batches {
                    batch.session_generation = attachment;
                }
                ledger.last_acknowledged_service_serial = saved.last_acknowledged_service_serial;
                ledger.delivery_overrun = saved.delivery_overrun;
            }
        }
        Ok(())
    }
}

impl BgmServicePort for BgmService {
    fn profile(&self) -> QualifiedBgmInit {
        self.profile
    }

    fn bind_prepared(&self, admission: BgmPreparedAdmission) -> io::Result<()> {
        admission.validate()?;
        let mut ledger = self.lock()?;
        if !ledger.frozen || ledger.in_flight.is_some() || ledger.staged.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "BGM source eligibility binds only at a joined preparation barrier",
            ));
        }
        let tentative = ledger.barrier == Some(BgmBarrierKind::Run);
        if !tentative
            && !(ledger.journal.clock().accepted_serial == 0
                && ledger.barrier == Some(BgmBarrierKind::Checkpoint))
        {
            return Err(invalid(
                "BGM new source eligibility requires a Run candidate or initial qualified checkpoint",
            ));
        }
        let mut prepared = if tentative {
            ledger
                .pending_prepared
                .as_ref()
                .unwrap_or(&ledger.prepared)
                .clone()
        } else {
            ledger.prepared.clone()
        };
        let music = admission.descriptor.music;
        if let Some(old) = prepared.get(&music) {
            if descriptor_digest(&old.descriptor) != descriptor_digest(&admission.descriptor) {
                return Err(invalid(
                    "BGM immutable preparation conflicts with its bound catalog/source identity",
                ));
            }
            return Ok(());
        }
        for descriptor in ledger
            .head
            .current
            .iter()
            .map(|owner| &owner.descriptor)
            .chain(ledger.head.retained.iter().map(|owner| &owner.descriptor))
        {
            if descriptor.music == music
                && descriptor_digest(descriptor) != descriptor_digest(&admission.descriptor)
            {
                return Err(invalid(
                    "BGM preparation conflicts with a retained source incarnation",
                ));
            }
        }
        if prepared.len() >= usize::from(self.profile.prepared_capacity) {
            let mut pinned = command_demands(&ledger.pending_commands);
            if let Some(owner) = &ledger.head.current {
                pinned.push(owner.descriptor.music);
            }
            if let Some(owner) = &ledger.head.retained {
                pinned.push(owner.descriptor.music);
            }
            let evict = prepared
                .keys()
                .find(|key| !pinned.contains(key))
                .copied()
                .ok_or_else(|| {
                    invalid("BGM immutable source cache has no unused qualified slot")
                })?;
            prepared.remove(&evict);
        }
        prepared.insert(music, admission);
        if tentative {
            ledger.pending_prepared = Some(prepared);
        } else {
            ledger.prepared = prepared;
        }
        Ok(())
    }

    fn prepared_demands(&self) -> io::Result<Vec<u32>> {
        let ledger = self.lock()?;
        let mut demands = command_demands(&ledger.pending_commands);
        if let Some(owner) = &ledger.head.current {
            demands.push(owner.descriptor.music);
        }
        if let Some(owner) = &ledger.head.retained {
            demands.push(owner.descriptor.music);
        }
        demands.sort_unstable();
        demands.dedup();
        demands.retain(|music| !ledger.prepared.contains_key(music));
        Ok(demands)
    }

    fn bind_sound_bank(
        &self,
        admission: crate::native_sound::NativeSoundBankAdmission,
    ) -> io::Result<()> {
        admission.validate()?;
        let mut ledger = self.lock()?;
        if !ledger.frozen
            || ledger.in_flight.is_some()
            || ledger.staged.is_some()
            || ledger.barrier != Some(BgmBarrierKind::Run)
            || ledger.head.sound.is_none()
        {
            return Err(invalid(
                "native sound bank binds only to a joined qualified Run candidate",
            ));
        }
        if ledger.pending_sound_banks.len() >= 64 {
            return Err(invalid(
                "native sound bank preparation exceeds its bounded list",
            ));
        }
        if let Some(old) = ledger.pending_sound_banks.iter().find(|old| {
            old.slot == admission.slot && old.alias == admission.alias && old.kind == admission.kind
        }) {
            let same_vocal =
                |a: &Option<crate::native_sound::NativeVocalBank>,
                 b: &Option<crate::native_sound::NativeVocalBank>| match (a, b) {
                    (None, None) => true,
                    (Some(a), Some(b)) => {
                        a.content_sha256 == b.content_sha256 && a.programs == b.programs
                    }
                    _ => false,
                };
            if old.content_sha256 != admission.content_sha256
                || !same_vocal(&old.vocal, &admission.vocal)
                || !same_vocal(&old.alternate, &admission.alternate)
            {
                return Err(invalid(
                    "native sound preparation conflicts with an admitted source",
                ));
            }
            return Ok(());
        }
        ledger.pending_sound_banks.push(admission);
        Ok(())
    }

    fn sound_demands(&self) -> io::Result<Vec<crate::native_sound::NativeSePlay>> {
        let ledger = self.lock()?;
        let Some(sound) = &ledger.head.sound else {
            return Ok(Vec::new());
        };
        let mut demands = sound.pending_bank_demands();
        for row in &ledger.pending_commands {
            if let BgmSourceCommand::Sound(crate::native_sound::NativeSoundCommand::Play {
                request,
                ..
            }) = &row.command
            {
                // Joined admissions precede this credit's command prefix.
                // Re-reserve hot file banks as well: another admission may
                // collect an otherwise completed alias before its queued Play.
                if (request.bank < 0 || !sound.bank_prepared(*request))
                    && !demands.contains(request)
                {
                    demands.push(*request);
                }
            }
        }
        Ok(demands)
    }
    fn sound_bank_load_demands(&self) -> io::Result<Vec<crate::native_sound::NativeBankLoad>> {
        let ledger = self.lock()?;
        let mut demands = ledger
            .head
            .sound
            .as_ref()
            .map_or_else(Vec::new, |sound| sound.pending_bank_load_demands());
        for row in &ledger.pending_commands {
            if let BgmSourceCommand::Sound(crate::native_sound::NativeSoundCommand::LoadBank {
                request,
                slot,
                kind,
                alias,
                content_sha256,
            }) = &row.command
            {
                let source = crate::native_sound::NativeBankLoad {
                    request: *request,
                    slot: *slot,
                    kind: *kind,
                    alias: *alias,
                    content_sha256: *content_sha256,
                };
                if !demands.contains(&source) {
                    demands.push(source);
                }
            }
        }
        Ok(demands)
    }

    fn admit_credit(&self, credit: BgmClockCredit) -> io::Result<()> {
        if credit.kind != BgmCreditKind::Held {
            return Err(invalid("BeforeRun BGM admission requires stage_before_run"));
        }
        self.run_credit(credit, false).map(|_| ())
    }

    fn held_credit(&self, ee_tick: u64) -> io::Result<Option<BgmServiceCut>> {
        let credit = {
            let ledger = self.lock()?;
            if let Some(failure) = ledger.logical_failure() {
                return Err(invalid(&failure));
            }
            if ledger.frozen
                || ledger.in_flight.is_some()
                || ledger.staged.is_some()
                || ledger.journal.clock().ee_tick != ee_tick
            {
                return Ok(None);
            }
            ledger.journal.clock().next(BgmCreditKind::Held, ee_tick)?
        };
        match self.run_credit(credit, false) {
            Ok(_) => Ok(Some(BgmServiceCut {
                ee_tick,
                service_serial: credit.serial,
                accepted_credit: credit.serial,
            })),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn freeze(&self, kind: BgmBarrierKind) -> io::Result<BgmFrozenCut> {
        let mut ledger = self.lock()?;
        ledger.frozen = true;
        ledger.barrier = Some(kind);
        while ledger.in_flight.is_some() {
            ledger = self
                .joined
                .wait(ledger)
                .map_err(|_| io::Error::other("BGM source barrier lock is poisoned"))?;
        }
        // A failed job has no accepted credit. Save still owns the last good
        // numeric head and a named fault, so diagnostic capture remains usable.
        Ok(ledger.frozen_cut())
    }

    fn stage_before_run(&self, credit: BgmClockCredit) -> io::Result<BgmStagedRun> {
        self.run_credit(credit, true)?
            .ok_or_else(|| invalid("BGM ordinary job did not retain its staged candidate"))
    }

    fn commit_run(&self, commit: BgmRunCommit) -> io::Result<BgmRunCommitted> {
        commit
            .controller
            .validate()
            .map_err(|error| invalid(&error.to_string()))?;
        let mut ledger = self.lock()?;
        if !ledger.frozen || ledger.in_flight.is_some() || ledger.cut() != commit.from {
            return Err(invalid(
                "BGM Run commit does not own its frozen accepted predecessor",
            ));
        }
        if let Some(failure) = ledger.logical_failure() {
            return Err(invalid(&failure));
        }
        let staged = ledger
            .staged
            .as_ref()
            .ok_or_else(|| invalid("BGM Run commit has no staged ordinary credit"))?;
        if staged.from != commit.from
            || staged.credit.ee_tick != commit.ee_tick
            || commit.controller.profile != self.profile
            || !commit.controller.commands.is_empty()
            || !commit.controller.effects.is_empty()
        {
            return Err(invalid(
                "BGM Run commit differs from its staged tick/profile or drained control step",
            ));
        }
        if !staged.work.matches_fresh() {
            return Err(invalid("BGM Run candidate source changed before commit"));
        }
        let consumed = if commit.consumed_receipt == 0 && staged.callbacks.is_empty() {
            ledger.consumed_receipt
        } else {
            commit.consumed_receipt
        };
        let last_receipt = staged.work.next_receipt_serial - 1;
        if consumed < ledger.consumed_receipt
            || consumed != last_receipt
            || commit.controller.last_receipt != consumed
        {
            return Err(invalid(
                "BGM Run commit lost or invented a consumed callback cursor",
            ));
        }
        let next_operation = validate_run_commands(&commit, &ledger, staged)?;
        if staged.pending_commands.len() + commit.commands.len() > MAX_BGM_COMMANDS {
            return Err(invalid(
                "BGM Run would exceed the retained ordered source command queue",
            ));
        }
        let candidate = staged.clone();
        check_journal_push(&ledger.journal, candidate.credit)?;
        let batch = BgmCommittedBatch {
            session_generation: ledger.attachment,
            ee_tick: candidate.credit.ee_tick,
            service_serial: candidate.credit.serial,
            control: commit.controller.clone(),
            effects: commit.effects,
            output: candidate.output,
            sound_output: candidate.sound_output,
        };
        accept_journal_credit(&mut ledger, candidate.credit)?;
        ledger.head = candidate.work;
        ledger.callbacks = candidate
            .callbacks
            .into_iter()
            .filter(|row| row.serial > consumed)
            .collect();
        ledger.consumed_receipt = consumed;
        ledger.last_operation_serial = next_operation;
        ledger.control = commit.controller;
        ledger.pending_commands = candidate.pending_commands;
        ledger
            .pending_commands
            .extend(commit.commands.iter().cloned());
        ledger.prepared = candidate
            .prepared
            .into_iter()
            .map(|admission| (admission.descriptor.music, admission))
            .collect();
        ledger.staged = None;
        ledger.pending_prepared = None;
        ledger.pending_sound_banks.clear();
        Ok(BgmRunCommitted {
            frozen: ledger.frozen_cut(),
            batch,
        })
    }

    fn abort_run(&self, from: BgmServiceCut) -> io::Result<()> {
        let mut ledger = self.lock()?;
        if !ledger.frozen
            || ledger.in_flight.is_some()
            || ledger.cut() != from
            || ledger
                .staged
                .as_ref()
                .is_some_and(|staged| staged.from != from)
        {
            return Err(invalid(
                "BGM Run abort does not own its accepted frozen predecessor",
            ));
        }
        ledger.staged = None;
        ledger.pending_prepared = None;
        ledger.pending_sound_banks.clear();
        Ok(())
    }

    fn resume(&self, from: BgmServiceCut) -> io::Result<()> {
        let mut ledger = self.lock()?;
        if ledger.cut() != from
            || ledger.in_flight.is_some()
            || ledger.staged.is_some()
            || ledger.pending_prepared.is_some()
            || !ledger.pending_sound_banks.is_empty()
        {
            return Err(invalid(
                "BGM resume cursor is stale or a Run candidate still owns admission",
            ));
        }
        if let Some(failure) = ledger.logical_failure() {
            return Err(invalid(&failure));
        }
        ledger.frozen = false;
        ledger.barrier = None;
        Ok(())
    }

    fn restore(&self, saved: BgmFrozenCut, attachment: u64) -> io::Result<()> {
        self.restore_with_delivery(saved, attachment, BgmRestoreDelivery::Discard)
    }

    fn restore_with_delivery(
        &self,
        saved: BgmFrozenCut,
        attachment: u64,
        delivery: BgmRestoreDelivery,
    ) -> io::Result<()> {
        self.restore_owned(saved, attachment, delivery, None)
    }

    fn restore_with_journal(
        &self,
        saved: BgmFrozenCut,
        attachment: u64,
        spans: Vec<BgmCreditSpan>,
        delivery: BgmRestoreDelivery,
    ) -> io::Result<()> {
        let journal = BgmCreditJournal::from_spans(spans, saved.clock.ee_tick)?;
        self.restore_owned(saved, attachment, delivery, Some(journal))
    }

    fn journal_through(&self, serial: u64) -> io::Result<Vec<BgmCreditSpan>> {
        let ledger = self.lock()?;
        if serial > ledger.journal.clock().accepted_serial {
            return Err(invalid("BGM journal request exceeds its accepted cut"));
        }
        let mut spans = Vec::new();
        for span in ledger.journal.spans() {
            if span.first_serial > serial {
                break;
            }
            let mut kept = *span;
            kept.count = u32::try_from(serial - span.first_serial + 1)
                .unwrap_or(u32::MAX)
                .min(span.count);
            spans.push(kept);
        }
        Ok(spans)
    }

    fn cut(&self) -> io::Result<BgmServiceCut> {
        Ok(self.lock()?.cut())
    }
    fn committed_control(&self) -> io::Result<Option<BgmControlSnapshot>> {
        Ok(Some(self.lock()?.control.clone()))
    }

    fn status(&self) -> io::Result<BgmServiceStatus> {
        let ledger = self.lock()?;
        Ok(BgmServiceStatus {
            session_generation: ledger.attachment,
            cut: ledger.cut(),
            clock: ledger.journal.clock(),
            frozen: ledger.frozen,
            in_flight: ledger.in_flight.is_some(),
            staged_run: ledger.staged.is_some() || ledger.pending_prepared.is_some(),
            barrier: ledger.barrier,
            failure: ledger.logical_failure(),
            last_output_span_serial: ledger.head.next_span_serial.saturating_sub(1),
            queued_batches: ledger.held_batches.len(),
            queued_spans: ledger
                .held_batches
                .iter()
                .map(|batch| batch.output.len())
                .sum(),
            queued_pcm_bytes: ledger
                .held_batches
                .iter()
                .map(BgmCommittedBatch::pcm_bytes)
                .sum(),
            first_queued_service_serial: ledger
                .held_batches
                .front()
                .map(|batch| batch.service_serial),
            last_queued_service_serial: ledger
                .held_batches
                .back()
                .map(|batch| batch.service_serial),
            last_acknowledged_service_serial: ledger.last_acknowledged_service_serial,
            delivery_overrun: ledger.delivery_overrun.clone(),
        })
    }

    fn failure(&self) -> Option<String> {
        match self.lock() {
            Ok(ledger) => ledger.logical_failure(),
            Err(error) => Some(error.to_string()),
        }
    }
    fn peek_batch(&self) -> io::Result<Option<BgmCommittedBatch>> {
        Ok(self.lock()?.held_batches.front().cloned())
    }

    fn ack_batch(&self, ack: BgmBatchAck) -> io::Result<()> {
        let mut ledger = self.lock()?;
        if ack.session_generation != ledger.attachment {
            return Err(invalid(
                "BGM delivery acknowledgement belongs to an obsolete attachment",
            ));
        }
        if ack.disposition == BgmBatchDisposition::Duplicate
            && ack.service_serial == ledger.last_acknowledged_service_serial
        {
            return Ok(());
        }
        let front = ledger
            .held_batches
            .front()
            .ok_or_else(|| invalid("BGM delivery acknowledgement has no retained batch"))?;
        if front.service_serial != ack.service_serial {
            return Err(invalid(
                "BGM delivery acknowledgement skipped the retained front",
            ));
        }
        let batch = ledger
            .held_batches
            .pop_front()
            .expect("validated retained front");
        if ack.disposition == BgmBatchDisposition::DeliveryOverrun {
            match &mut ledger.delivery_overrun {
                Some(gap) => gap.include(&batch),
                None => ledger.delivery_overrun = Some(BgmDeliveryOverrun::from_batch(&batch)),
            }
        }
        ledger.last_acknowledged_service_serial = ack.service_serial;
        Ok(())
    }

    /// The contract's explicit rebind after a physical delivery overrun: the
    /// retained undelivered batches and the recorded gap belong to the old
    /// epoch and are dropped. No credit, journal row, head or digest changes;
    /// the logical service never depended on their delivery.
    fn rebind_delivery(&self, attachment: u64) -> io::Result<Option<BgmDeliveryRebind>> {
        let mut ledger = self.lock()?;
        if attachment <= ledger.attachment {
            return Err(invalid(
                "BGM delivery rebind requires a newer external attachment",
            ));
        }
        if ledger.frozen
            || ledger.in_flight.is_some()
            || ledger.staged.is_some()
            || ledger.barrier.is_some()
        {
            return Ok(None);
        }
        let clock = ledger.journal.clock();
        ledger.held_batches.clear();
        ledger.delivery_overrun = None;
        ledger.last_acknowledged_service_serial = clock.accepted_serial;
        ledger.attachment = attachment;
        Ok(Some(BgmDeliveryRebind {
            ee_tick: clock.ee_tick,
            service_serial: clock.accepted_serial,
            iop_frame: clock.iop_frame,
            span_serial: ledger.head.next_span_serial.saturating_sub(1),
        }))
    }
}

/// `credit` continues `last` as one coalesced span with room left.
fn extends(last: &BgmCreditSpan, credit: &BgmClockCredit) -> bool {
    last.kind == credit.kind
        && last.count < u32::MAX
        && last.first_serial.checked_add(u64::from(last.count)) == Some(credit.serial)
        && last.first_iop_frame.checked_add(u64::from(last.count)) == Some(credit.iop_frame)
        && match last.kind {
            BgmCreditKind::BeforeRun => {
                last.first_tick.checked_add(u64::from(last.count)) == Some(credit.ee_tick)
            }
            BgmCreditKind::Held => last.first_tick == credit.ee_tick,
        }
}

fn check_journal_push(journal: &BgmCreditJournal, credit: BgmClockCredit) -> io::Result<()> {
    journal.clock().accepted(credit).map(|_| ())
}

fn accept_journal_credit(ledger: &mut BgmLedger, credit: BgmClockCredit) -> io::Result<()> {
    check_journal_push(&ledger.journal, credit)?;
    let Some(tip) = ledger.journal_tip.as_mut() else {
        // The tip is the journal itself; one copy grows.
        return ledger.journal.push(credit);
    };
    let retained = tip.credit(credit.serial) == Some(credit);
    let append_tip = tip.clock().accepted_serial.checked_add(1) == Some(credit.serial);
    if !retained && append_tip {
        check_journal_push(tip, credit)?;
    }
    ledger.journal.push(credit)?;
    if !retained {
        if append_tip {
            tip.push(credit)?;
        } else {
            // A differing explicit clock input starts a new branch. Root keeps
            // a seek rollback prefix once per transaction, never once per Run.
            ledger.journal_tip = None;
        }
    }
    // A replay that reached the retained future's end holds the same credits.
    if ledger
        .journal_tip
        .as_ref()
        .is_some_and(|tip| tip.clock() == ledger.journal.clock())
    {
        ledger.journal_tip = None;
    }
    Ok(())
}

fn validate_run_commands(
    commit: &BgmRunCommit,
    ledger: &BgmLedger,
    staged: &BgmStagedCandidate,
) -> io::Result<u64> {
    if commit.commands.len() > MAX_BGM_COMMANDS || commit.effects.len() > MAX_BGM_EFFECTS {
        return Err(invalid(
            "BGM Run control step exceeds its command/effect bound",
        ));
    }
    let mut command_cursor = ledger.last_operation_serial;
    for row in commit.commands.iter() {
        if row.serial <= command_cursor {
            return Err(invalid("BGM Run command serial is stale or unordered"));
        }
        validate_operation_boundary(
            row.boundary,
            row.origin,
            commit.ee_tick,
            staged.work.last_boundary,
        )?;
        command_cursor = row.serial;
    }
    let mut effect_cursor = ledger.last_operation_serial;
    for row in commit.effects.iter() {
        if row.effect_serial <= effect_cursor {
            return Err(invalid("BGM Run effect serial is stale or unordered"));
        }
        validate_operation_boundary(
            row.boundary,
            row.origin,
            commit.ee_tick,
            staged.work.last_boundary,
        )?;
        effect_cursor = row.effect_serial;
    }
    let mut serials: Vec<_> = commit
        .commands
        .iter()
        .map(|row| row.serial)
        .chain(commit.effects.iter().map(|row| row.effect_serial))
        .collect();
    serials.sort_unstable();
    if serials.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid(
            "BGM command/effect interleaved serial was duplicated",
        ));
    }
    let last = serials
        .last()
        .copied()
        .unwrap_or(ledger.last_operation_serial);
    if commit.controller.next_serial <= last
        || commit.controller.next_serial < ledger.control.next_serial
    {
        return Err(invalid(
            "BGM controller operation cursor moved backwards or lost an emitted operation",
        ));
    }
    Ok(last)
}

fn validate_operation_boundary(
    boundary: BgmBoundary,
    origin: BgmOrigin,
    tick: u64,
    source: BgmBoundary,
) -> io::Result<()> {
    // Script commands can precede this Run's Sound boundary. They retain the
    // earlier accepted IOP cursor; neither endpoint generation nor wall time
    // replaces their saved producer lineage.
    if boundary.ee_tick != tick
        || origin.tick > tick
        || boundary.iop_frame > source.iop_frame
        || boundary.service_serial > source.service_serial
        || origin.session == 0
    {
        return Err(invalid(
            "BGM operation does not belong to its represented Run/source boundary",
        ));
    }
    Ok(())
}

fn command_demands(commands: &[StampedBgmSourceCommand]) -> Vec<u32> {
    commands
        .iter()
        .filter_map(|row| match &row.command {
            BgmSourceCommand::EnsurePrepared { music, .. }
            | BgmSourceCommand::Play { music, .. } => Some(*music),
            _ => None,
        })
        .collect()
}

fn validate_delivery(batches: &VecDeque<BgmCommittedBatch>, accepted: u64) -> io::Result<()> {
    if batches.len() > MAX_BGM_DELIVERY_BATCHES
        || batches
            .iter()
            .map(|batch| batch.output.len())
            .sum::<usize>()
            > MAX_BGM_DELIVERY_SPANS
        || batches
            .iter()
            .map(BgmCommittedBatch::pcm_bytes)
            .sum::<usize>()
            > MAX_BGM_DELIVERY_PCM_BYTES
    {
        return Err(invalid(
            "BGM cut physical outbox exceeds its fixed transport bound",
        ));
    }
    let mut serial = 0;
    for batch in batches {
        if batch.service_serial <= serial || batch.service_serial > accepted {
            return Err(invalid(
                "BGM cut physical outbox is unordered or exceeds the accepted clock",
            ));
        }
        for span in batch.output.iter() {
            span.validate()?;
            if span.ee_tick != batch.ee_tick || span.service_serial != batch.service_serial {
                return Err(invalid(
                    "BGM physical batch output belongs to another credit",
                ));
            }
        }
        if let Some(output) = &batch.sound_output {
            output.validate()?;
            if output.ee_tick != batch.ee_tick
                || output.service_serial != batch.service_serial
                || batch.control.sound.is_none()
            {
                return Err(invalid(
                    "native sound physical batch belongs to another credit or owner",
                ));
            }
        }
        serial = batch.service_serial;
    }
    Ok(())
}

fn batch_retained_bytes(batch: &BgmCommittedBatch) -> usize {
    batch.control.retained_bytes()
        + batch.effects.len() * std::mem::size_of::<StampedBgmEffect>()
        + batch.output.len() * std::mem::size_of::<BgmOutputSpan>()
        + batch.pcm_bytes()
        + batch.sound_output.as_ref().map_or(0, |output| {
            output.writes.len()
                * std::mem::size_of::<crate::native_sound::StampedNativeReverbWrite>()
        })
        + batch
            .output
            .iter()
            .map(|span| {
                span.provenance.capacity() * std::mem::size_of::<crate::bgm_source::BgmPcmOrigin>()
            })
            .sum::<usize>()
}

fn descriptor_digest(descriptor: &crate::bgm_source::BgmSourceDescriptor) -> [u8; 32] {
    let mut hash = lycoris_core::sha256::Sha256::new();
    descriptor.fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
    hash.finish()
}

fn fold64(value: u64, word: &mut dyn FnMut(u32)) {
    word(value as u32);
    word((value >> 32) as u32);
}
fn fold_hash(hash: [u8; 32], word: &mut dyn FnMut(u32)) {
    for bytes in hash.as_chunks::<4>().0 {
        word(u32::from_le_bytes(*bytes));
    }
}
fn fold_text(text: &str, word: &mut dyn FnMut(u32)) {
    word(text.len() as u32);
    for chunk in text.as_bytes().chunks(4) {
        let mut bytes = [0; 4];
        bytes[..chunk.len()].copy_from_slice(chunk);
        word(u32::from_le_bytes(bytes));
    }
}
fn fold_origin(origin: BgmOrigin, word: &mut dyn FnMut(u32)) {
    fold64(origin.session, word);
    fold64(origin.tick, word);
    word(origin.order);
    fold64(origin.serial, word);
}
fn fold_command(row: &StampedBgmSourceCommand, word: &mut dyn FnMut(u32)) {
    fold64(row.serial, word);
    fold_origin(row.origin, word);
    row.boundary.fold_digest(word);
    match &row.command {
        BgmSourceCommand::EnsurePrepared { token, music } => {
            word(0);
            token.fold_digest(word);
            word(*music);
        }
        BgmSourceCommand::Play {
            token,
            music,
            start_offset,
            resume,
            ramp,
        } => {
            word(1);
            token.fold_digest(word);
            word(*music);
            word(*start_offset);
            word(*resume as u32);
            word(*ramp as u32);
        }
        BgmSourceCommand::Stop {
            token,
            handle,
            fade,
        } => {
            word(2);
            token.fold_digest(word);
            word(*handle as u32);
            word(*fade as u32);
        }
        BgmSourceCommand::Push { token, handle } => {
            word(3);
            token.fold_digest(word);
            word(*handle as u32);
        }
        BgmSourceCommand::SetRegister { register } => {
            word(4);
            word(*register as u32);
        }
        BgmSourceCommand::QueryPlayed { token, handle } => {
            word(5);
            token.fold_digest(word);
            word(*handle as u32);
        }
        BgmSourceCommand::RequestLiveness { token, handle } => {
            word(6);
            token.fold_digest(word);
            word(*handle as u32);
        }
        BgmSourceCommand::Sound(command) => {
            word(7);
            command.fold_digest(word);
        }
    }
}
fn fold_receipt(row: &BgmReceipt, word: &mut dyn FnMut(u32)) {
    fold64(row.serial, word);
    row.token.fold_digest(word);
    row.boundary.fold_digest(word);
    word(row.command_serial.is_some() as u32);
    if let Some(serial) = row.command_serial {
        fold64(serial, word);
    }
    match &row.kind {
        BgmReceiptKind::Prepared { music } => {
            word(0);
            word(*music);
        }
        BgmReceiptKind::RequestAdmission { accepted } => {
            word(1);
            word(*accepted as u32);
        }
        BgmReceiptKind::PlayReply { handle } => {
            word(2);
            word(*handle as u32);
        }
        BgmReceiptKind::Liveness { playing } => {
            word(3);
            word(*playing as u32);
        }
        BgmReceiptKind::QuerySample { value } => {
            word(4);
            word(*value);
        }
        BgmReceiptKind::QueryComplete => word(5),
        BgmReceiptKind::SourceRetired => word(6),
        BgmReceiptKind::Unsupported { reason } => {
            word(7);
            fold_text(reason, word);
        }
        BgmReceiptKind::Sound(receipt) => {
            word(8);
            receipt.fold_digest(word);
        }
    }
}

fn bounded_failure(detail: &str) -> String {
    if detail.len() <= 512 {
        return detail.to_owned();
    }
    let mut end = 497;
    while !detail.is_char_boundary(end) {
        end -= 1;
    }
    format!("{} [truncated]", &detail[..end])
}

fn invalid(detail: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> BgmService {
        BgmService::new(QualifiedBgmInit::usa_small_ring(false)).unwrap()
    }

    fn cut_digest(cut: &BgmFrozenCut) -> [u8; 32] {
        let mut hash = lycoris_core::sha256::Sha256::new();
        cut.fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
        hash.finish()
    }

    fn stage_next(service: &BgmService) -> BgmStagedRun {
        let base = service.freeze(BgmBarrierKind::Run).unwrap();
        let credit = base
            .clock()
            .next(BgmCreditKind::BeforeRun, base.cut.ee_tick + 1)
            .unwrap();
        service.stage_before_run(credit).unwrap()
    }

    fn commit_idle(service: &BgmService, staged: &BgmStagedRun) -> BgmRunCommitted {
        let mut controller = BgmController::new(service.profile()).unwrap();
        controller.restore(&staged.candidate.control).unwrap();
        controller.observe(&staged.candidate.callbacks).unwrap();
        let step = controller
            .run_sound(
                1.0,
                staged
                    .candidate
                    .source_boundary(staged.candidate.cut.ee_tick),
            )
            .unwrap();
        service
            .commit_run(BgmRunCommit {
                from: staged.from,
                ee_tick: staged.candidate.cut.ee_tick,
                controller: step.snapshot,
                consumed_receipt: staged
                    .candidate
                    .callbacks
                    .last()
                    .map_or(staged.candidate.consumed_receipt, |row| row.serial),
                commands: step.commands.into(),
                effects: step.effects.into(),
            })
            .unwrap()
    }

    #[test]
    fn thirty_minutes_compact_without_losing_a_single_credit() {
        let mut journal = BgmCreditJournal::default();
        for tick in 1..=108_000 {
            let credit = journal
                .clock()
                .next(BgmCreditKind::BeforeRun, tick)
                .unwrap();
            journal.push(credit).unwrap();
        }
        assert_eq!(journal.spans().len(), 1);
        assert_eq!(journal.credit(108_000).unwrap().ee_tick, 108_000);
        assert!(journal.retained_bytes() < 512);
        assert_eq!(
            BgmCreditJournal::from_spans(journal.spans().to_vec(), 108_000).unwrap(),
            journal
        );
    }

    #[test]
    fn a_long_session_with_long_holds_restores_span_by_span() {
        // Three hours of Runs with a 70 s Settings hold every minute: past the
        // former 262,144-credit session and 4,096-credit hold caps.
        let mut journal = BgmCreditJournal::default();
        for tick in 1..=648_000 {
            let credit = journal
                .clock()
                .next(BgmCreditKind::BeforeRun, tick)
                .unwrap();
            journal.push(credit).unwrap();
            if tick % 3_600 == 0 {
                for _ in 0..4_200 {
                    let held = journal.clock().next(BgmCreditKind::Held, tick).unwrap();
                    journal.push(held).unwrap();
                }
            }
        }
        assert_eq!(journal.spans().len(), 360);
        assert_eq!(journal.clock().accepted_serial, 648_000 + 180 * 4_200);
        assert_eq!(journal.clock().held_at_tick, 4_200);
        assert_eq!(
            BgmCreditJournal::from_spans(journal.spans().to_vec(), 648_000).unwrap(),
            journal
        );
        let fork = journal.through(500_000).unwrap();
        assert_eq!(fork.credit(500_000), journal.credit(500_000));
        assert_eq!(fork.clock().accepted_serial, 500_000);
    }

    #[test]
    fn a_restored_span_fills_its_predecessor_to_the_count_width() {
        let full = u32::MAX - 1;
        let spans = vec![
            BgmCreditSpan {
                first_serial: 1,
                first_tick: 1,
                first_iop_frame: 1,
                kind: BgmCreditKind::BeforeRun,
                count: full,
            },
            BgmCreditSpan {
                first_serial: u64::from(full) + 1,
                first_tick: u64::from(full) + 1,
                first_iop_frame: u64::from(full) + 1,
                kind: BgmCreditKind::BeforeRun,
                count: 3,
            },
        ];
        let journal = BgmCreditJournal::from_spans(spans, u64::MAX).unwrap();
        assert_eq!(journal.spans().len(), 2);
        assert_eq!(journal.spans()[0].count, u32::MAX);
        assert_eq!(journal.spans()[1].first_serial, u64::from(u32::MAX) + 1);
        assert_eq!(journal.spans()[1].count, 2);
        assert_eq!(journal.clock().accepted_serial, u64::from(full) + 3);
    }

    #[test]
    fn held_cut_survives_fork_and_malformed_credit_is_transactional() {
        let mut journal = BgmCreditJournal::default();
        for (kind, tick) in [
            (BgmCreditKind::BeforeRun, 1),
            (BgmCreditKind::Held, 1),
            (BgmCreditKind::Held, 1),
            (BgmCreditKind::BeforeRun, 2),
        ] {
            journal
                .push(journal.clock().next(kind, tick).unwrap())
                .unwrap();
        }
        let fork = journal.through(3).unwrap();
        assert_eq!(fork.clock().ee_tick, 1);
        assert_eq!(fork.clock().held_at_tick, 2);
        assert_eq!(fork.credit(3), journal.credit(3));
        assert_eq!(fork.credit(4), None);
        let before = journal.clone();
        let mut wrong = journal.clock().next(BgmCreditKind::BeforeRun, 3).unwrap();
        wrong.dma_frames += 1;
        assert!(journal.push(wrong).is_err());
        assert_eq!(journal, before);
        assert!(BgmCreditJournal::from_spans(before.spans().to_vec(), 1).is_err());
        assert!(before.clock().next(BgmCreditKind::BeforeRun, 4).is_err());
    }

    #[test]
    fn strict_abort_discards_normal_candidate_and_preserves_accepted_holds() {
        let service = service();
        let initial = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
        service.resume(initial.cut).unwrap();
        service.held_credit(0).unwrap().unwrap();
        let accepted = service.freeze(BgmBarrierKind::Run).unwrap();
        let before_digest = cut_digest(&accepted);
        let staged = stage_next(&service);
        assert_eq!(
            staged.candidate.clock().accepted_serial,
            accepted.clock().accepted_serial + 1
        );
        assert_eq!(service.cut().unwrap(), accepted.cut);
        assert_eq!(
            service
                .journal_through(accepted.cut.accepted_credit)
                .unwrap()
                .len(),
            1
        );
        assert!(
            service
                .journal_through(staged.candidate.cut.accepted_credit)
                .is_err()
        );
        service.abort_run(staged.from).unwrap();
        let after = service.freeze(BgmBarrierKind::Save).unwrap();
        assert_eq!(cut_digest(&after), before_digest);
        assert_eq!(after.clock().held_at_tick, 1);
        assert_eq!(
            service.peek_batch().unwrap().unwrap().service_serial,
            accepted.cut.accepted_credit
        );
        assert!(service.status().unwrap().frozen);
        // The same ordinary credit remains valid after the rejected Run.
        let retry = stage_next(&service);
        assert_eq!(retry.candidate.clock(), staged.candidate.clock());
        let committed = commit_idle(&service, &retry);
        assert_eq!(
            committed.batch.service_serial,
            committed.frozen.cut.accepted_credit
        );
        assert_eq!(committed.batch.ee_tick, 1);
        committed.frozen.validate().unwrap();
        assert_eq!(service.status().unwrap().queued_batches, 1);
        assert!(service.status().unwrap().frozen);
    }

    // The contract's rebind after a physical overrun: a newer epoch resumes at
    // the produced cut with an empty outbox, without touching the credit
    // journal or the source head.
    #[test]
    fn delivery_rebind_drops_the_stalled_epoch_at_the_produced_cut() {
        let service = service();
        let committed = commit_idle(&service, &stage_next(&service));
        service.resume(committed.frozen.cut).unwrap();
        for _ in 0..12 {
            service.held_credit(1).unwrap().unwrap();
        }
        let before = service.status().unwrap();
        assert!(before.delivery_overrun.is_some());
        let journal = service
            .journal_through(before.clock.accepted_serial)
            .unwrap();
        assert!(service.rebind_delivery(before.session_generation).is_err());
        let rebind = service
            .rebind_delivery(before.session_generation + 1)
            .unwrap()
            .unwrap();
        assert_eq!(
            rebind,
            BgmDeliveryRebind {
                ee_tick: before.clock.ee_tick,
                service_serial: before.clock.accepted_serial,
                iop_frame: before.clock.iop_frame,
                span_serial: before.last_output_span_serial,
            }
        );
        let after = service.status().unwrap();
        assert_eq!(after.session_generation, before.session_generation + 1);
        assert_eq!(after.queued_batches, 0);
        assert!(after.delivery_overrun.is_none());
        assert_eq!(after.clock, before.clock);
        assert_eq!(
            service
                .journal_through(after.clock.accepted_serial)
                .unwrap(),
            journal
        );
        // The next credit's batch belongs to the new epoch and continues the cut.
        service.held_credit(1).unwrap().unwrap();
        let next = service.peek_batch().unwrap().unwrap();
        assert_eq!(next.session_generation, before.session_generation + 1);
        assert_eq!(next.service_serial, rebind.service_serial + 1);
        // A barrier or staged Run owns the head: retry later.
        service.freeze(BgmBarrierKind::Save).unwrap();
        assert_eq!(
            service
                .rebind_delivery(before.session_generation + 2)
                .unwrap(),
            None
        );
    }

    #[test]
    fn physical_idle_overrun_is_bounded_and_does_not_reject_logical_credits() {
        let service = service();
        let committed = commit_idle(&service, &stage_next(&service));
        service.resume(committed.frozen.cut).unwrap();
        for _ in 0..12 {
            service.held_credit(1).unwrap().unwrap();
        }
        let status = service.status().unwrap();
        assert_eq!(status.clock.held_at_tick, 12);
        assert_eq!(status.queued_batches, MAX_BGM_DELIVERY_BATCHES);
        assert_eq!(status.queued_spans, 0);
        assert_eq!(status.queued_pcm_bytes, 0);
        let gap = status.delivery_overrun.unwrap();
        assert_eq!(gap.dropped_batches, 4);
        let before = service.freeze(BgmBarrierKind::Save).unwrap();
        let before_digest = cut_digest(&before);
        let first = service.peek_batch().unwrap().unwrap();
        assert_eq!(first.service_serial, 2);
        assert!(
            service
                .ack_batch(BgmBatchAck {
                    session_generation: first.session_generation,
                    service_serial: first.service_serial + 1,
                    disposition: BgmBatchDisposition::Accepted
                })
                .is_err()
        );
        assert_eq!(service.status().unwrap().queued_batches, 8);
        service
            .ack_batch(BgmBatchAck {
                session_generation: first.session_generation,
                service_serial: first.service_serial,
                disposition: BgmBatchDisposition::Accepted,
            })
            .unwrap();
        service
            .ack_batch(BgmBatchAck {
                session_generation: first.session_generation,
                service_serial: first.service_serial,
                disposition: BgmBatchDisposition::Duplicate,
            })
            .unwrap();
        assert_eq!(
            cut_digest(&service.freeze(BgmBarrierKind::Save).unwrap()),
            before_digest
        );
        service.resume(before.cut).unwrap();
        service.held_credit(1).unwrap().unwrap();
        assert_eq!(service.status().unwrap().clock.held_at_tick, 13);
        assert_eq!(
            service
                .status()
                .unwrap()
                .delivery_overrun
                .unwrap()
                .dropped_batches,
            5
        );
    }

    #[test]
    fn failed_finite_job_keeps_capture_cut_and_fault_is_not_an_accepted_input() {
        let service = service();
        let initial = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
        service.resume(initial.cut).unwrap();
        let credit = initial.clock().next(BgmCreditKind::Held, 0).unwrap();
        let job = service.begin_job(credit, false).unwrap();
        assert!(
            service
                .finish_job(job, Err(invalid("qualified source proof refused")), false)
                .is_err()
        );
        let stopped = service.freeze(BgmBarrierKind::Save).unwrap();
        assert_eq!(stopped.clock(), initial.clock());
        assert_eq!(cut_digest(&stopped), cut_digest(&initial));
        assert!(service.failure().unwrap().contains("source proof refused"));
        assert!(service.journal_through(1).is_err());
        assert!(
            service
                .stage_before_run(initial.clock().next(BgmCreditKind::BeforeRun, 1).unwrap())
                .is_err()
        );
        service.restore(stopped, 1).unwrap();
        assert!(service.failure().is_none());
        let restored = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
        service.resume(restored.cut).unwrap();
        assert_eq!(service.held_credit(0).unwrap().unwrap().accepted_credit, 1);
    }

    #[test]
    fn cold_restore_discards_delivered_prefix_and_rejects_old_attachment_acks() {
        let service = service();
        let committed = commit_idle(&service, &stage_next(&service));
        service.resume(committed.frozen.cut).unwrap();
        service.held_credit(1).unwrap().unwrap();
        let saved = service.freeze(BgmBarrierKind::Save).unwrap();
        let old_batch = service.peek_batch().unwrap().unwrap();
        let digest = cut_digest(&saved);
        service.restore(saved.clone(), 1).unwrap();
        assert!(service.peek_batch().unwrap().is_none());
        let restored = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
        assert_eq!(cut_digest(&restored), digest);
        assert_eq!(
            service.status().unwrap().last_acknowledged_service_serial,
            saved.cut.accepted_credit
        );
        assert!(
            service
                .ack_batch(BgmBatchAck {
                    session_generation: old_batch.session_generation,
                    service_serial: old_batch.service_serial,
                    disposition: BgmBatchDisposition::Discarded
                })
                .is_err()
        );
        service.resume(restored.cut).unwrap();
        service.held_credit(1).unwrap().unwrap();
        let next = service.peek_batch().unwrap().unwrap();
        assert_eq!(next.session_generation, 1);
        assert_eq!(next.service_serial, saved.cut.accepted_credit + 1);
        service.freeze(BgmBarrierKind::Seek).unwrap();
        assert!(service.restore(saved.clone(), 1).is_err());
        service
            .restore_with_delivery(saved, 2, BgmRestoreDelivery::Retain)
            .unwrap();
        let retained = service.peek_batch().unwrap().unwrap();
        assert_eq!(retained.session_generation, 2);
        assert_eq!(retained.service_serial, old_batch.service_serial);
    }

    #[test]
    fn barrier_closes_admission_then_joins_the_finite_lease() {
        use std::{
            sync::mpsc,
            thread,
            time::{Duration, Instant},
        };
        let service = Arc::new(service());
        let initial = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
        service.resume(initial.cut).unwrap();
        let job = service
            .begin_job(initial.clock().next(BgmCreditKind::Held, 0).unwrap(), false)
            .unwrap();
        let waiter_service = service.clone();
        let (send, receive) = mpsc::channel();
        let waiter = thread::spawn(move || {
            send.send(waiter_service.freeze(BgmBarrierKind::Save))
                .unwrap()
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !service.status().unwrap().frozen {
            assert!(Instant::now() < deadline, "barrier never closed admission");
            thread::yield_now();
        }
        assert!(matches!(receive.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(service.held_credit(0).unwrap().is_none());
        let result = service.execute_job(&job);
        service.finish_job(job, result, false).unwrap();
        let saved = receive
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        waiter.join().unwrap();
        assert_eq!(saved.clock().accepted_serial, 1);
        assert!(!service.status().unwrap().in_flight);
        assert!(service.status().unwrap().frozen);
        assert!(service.held_credit(0).unwrap().is_none());
        saved.validate().unwrap();
    }

    #[test]
    fn stale_or_incompatible_inputs_do_not_acquire_a_lease() {
        let service = service();
        let initial = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
        let mut credit = initial.clock().next(BgmCreditKind::BeforeRun, 1).unwrap();
        credit.serial += 1;
        assert!(service.stage_before_run(credit).is_err());
        assert!(!service.status().unwrap().in_flight);
        assert_eq!(
            cut_digest(&service.freeze(BgmBarrierKind::Save).unwrap()),
            cut_digest(&initial)
        );
        assert!(
            service
                .admit_credit(initial.clock().next(BgmCreditKind::BeforeRun, 1).unwrap())
                .is_err()
        );
        assert!(!service.status().unwrap().in_flight);
        let staged = stage_next(&service);
        assert!(service.resume(staged.from).is_err());
        assert!(
            service
                .stage_before_run(
                    staged
                        .candidate
                        .clock()
                        .next(BgmCreditKind::BeforeRun, 2)
                        .unwrap()
                )
                .is_err()
        );
        service.abort_run(staged.from).unwrap();
    }

    #[test]
    fn rewind_keeps_later_canonical_cut_and_explicit_journal_rolls_back_a_divergent_seek() {
        let service = service();
        let initial = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
        let run = commit_idle(&service, &stage_next(&service));
        service.resume(run.frozen.cut).unwrap();
        service.held_credit(1).unwrap().unwrap();
        let later = service.freeze(BgmBarrierKind::Save).unwrap();
        let prefix = service.journal_through(later.cut.accepted_credit).unwrap();
        let later_digest = cut_digest(&later);
        service.restore(initial.clone(), 1).unwrap();
        // A later original cut remains selectable after the active prefix was
        // rewound; a cancelled seek need not manufacture missing credits.
        service.restore(later.clone(), 2).unwrap();
        assert_eq!(
            cut_digest(&service.freeze(BgmBarrierKind::Save).unwrap()),
            later_digest
        );
        service.restore(initial, 3).unwrap();
        let fork_base = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
        service.resume(fork_base.cut).unwrap();
        service.held_credit(0).unwrap().unwrap();
        let fork = service.freeze(BgmBarrierKind::Seek).unwrap();
        assert_eq!(fork.clock().ee_tick, 0);
        assert!(service.restore(later.clone(), 4).is_err());
        let mut short = prefix.clone();
        short.pop();
        assert!(
            service
                .restore_with_journal(later.clone(), 4, short, BgmRestoreDelivery::Discard)
                .is_err()
        );
        assert_eq!(service.cut().unwrap(), fork.cut);
        assert_eq!(service.status().unwrap().session_generation, 3);
        service
            .restore_with_journal(later, 4, prefix.clone(), BgmRestoreDelivery::Discard)
            .unwrap();
        let rollback = service.freeze(BgmBarrierKind::Save).unwrap();
        assert_eq!(cut_digest(&rollback), later_digest);
        assert_eq!(
            service
                .journal_through(rollback.cut.accepted_credit)
                .unwrap(),
            prefix
        );
        assert!(service.peek_batch().unwrap().is_none());
    }

    #[test]
    fn held_loading_executes_ready_prefix_and_retains_blocked_suffix_through_run_commit() {
        use crate::bgm_source::BgmToken;
        let service = service();
        let boundary = BgmBoundary::default();
        let token = BgmToken {
            reset_id: 1,
            source_incarnation: 1,
            slot_incarnation: 1,
            request_serial: 1,
        };
        let origin = BgmOrigin {
            session: 1,
            tick: 0,
            order: 0,
            serial: 1,
        };
        {
            let mut ledger = service.lock().unwrap();
            ledger.control.next_serial = 4;
            ledger.last_operation_serial = 3;
            ledger.pending_commands = vec![
                StampedBgmSourceCommand {
                    serial: 1,
                    origin,
                    boundary,
                    command: BgmSourceCommand::SetRegister { register: 0x1234 },
                },
                StampedBgmSourceCommand {
                    serial: 2,
                    origin,
                    boundary,
                    command: BgmSourceCommand::EnsurePrepared { token, music: 6 },
                },
                StampedBgmSourceCommand {
                    serial: 3,
                    origin,
                    boundary,
                    command: BgmSourceCommand::SetRegister { register: 0x2345 },
                },
            ];
        }
        let initial = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
        initial.validate().unwrap();
        service.resume(initial.cut).unwrap();
        service.held_credit(0).unwrap().unwrap();
        let held = service.freeze(BgmBarrierKind::Run).unwrap();
        assert_eq!(held.work.controls.register, 0x1234);
        assert_eq!(held.work.last_command_serial, 1);
        assert_eq!(
            held.pending_commands
                .iter()
                .map(|row| row.serial)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert_eq!(held.work.controls.iop_frame, 1);
        assert!(service.failure().is_none());
        assert_eq!(service.prepared_demands().unwrap(), vec![6]);
        let staged = stage_next(&service);
        assert_eq!(staged.candidate.pending_commands.len(), 2);
        let mut controller = BgmController::new(service.profile()).unwrap();
        controller.restore(&staged.candidate.control).unwrap();
        let mut step = controller
            .run_sound(1.0, staged.candidate.source_boundary(1))
            .unwrap();
        let sound_boundary = step.snapshot.last_boundary;
        step.snapshot.next_serial = 5;
        let command = StampedBgmSourceCommand {
            serial: 4,
            origin: BgmOrigin { tick: 1, ..origin },
            boundary: sound_boundary,
            command: BgmSourceCommand::SetRegister { register: 0x3456 },
        };
        let committed = service
            .commit_run(BgmRunCommit {
                from: staged.from,
                ee_tick: 1,
                controller: step.snapshot,
                consumed_receipt: 0,
                commands: Arc::from([command]),
                effects: Arc::from([]),
            })
            .unwrap();
        assert_eq!(
            committed
                .frozen
                .pending_commands
                .iter()
                .map(|row| row.serial)
                .collect::<Vec<_>>(),
            vec![2, 3, 4]
        );
        assert_eq!(committed.frozen.work.controls.register, 0x1234);
        committed.frozen.validate().unwrap();
        service.resume(committed.frozen.cut).unwrap();
        service.held_credit(1).unwrap().unwrap();
        let after = service.freeze(BgmBarrierKind::Save).unwrap();
        assert_eq!(after.pending_commands.len(), 3);
        assert_eq!(after.work.controls.iop_frame, 3);
        assert!(service.failure().is_none());
    }

    mod checked_predecessor_tests {
        use super::*;
        use crate::native_sound::{
            NativeSePlay, NativeSoundBankAdmission, NativeSoundCommand, NativeSoundPcm,
            NativeSoundProfile, NativeSoundStep, NativeSoundWork, RoomParameters,
        };
        use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

        /// Isolated service protocol fixture, not an authored sound driver.
        /// The fold counter is diagnostic only. The shared digest word is zero
        /// and immutable except in the explicit contract-violation regression.
        #[derive(Clone, Debug)]
        struct DigestSoundWork {
            profile: NativeSoundProfile,
            frame: u64,
            folds: Arc<AtomicUsize>,
            shared_digest_word: Arc<AtomicU32>,
            digest_word_count: Arc<AtomicUsize>,
            mutate_during_advance: bool,
        }

        impl DigestSoundWork {
            fn new(mutate_during_advance: bool) -> Self {
                Self {
                    profile: NativeSoundProfile {
                        libsd_sha256: [0; 32],
                        driver_sha256: [[0; 32]; 3],
                        rooms: [RoomParameters {
                            mode: 0,
                            depth: 0,
                            delay: 0,
                            feedback: 0,
                            distance_curve: [1, 126, 100, 2500],
                        }; 8],
                        room_table_sha256: [0; 32],
                    },
                    frame: 0,
                    folds: Arc::new(AtomicUsize::new(0)),
                    shared_digest_word: Arc::new(AtomicU32::new(0)),
                    digest_word_count: Arc::new(AtomicUsize::new(1)),
                    mutate_during_advance,
                }
            }
        }

        impl NativeSoundWork for DigestSoundWork {
            fn profile(&self) -> &NativeSoundProfile {
                &self.profile
            }

            fn iop_frame(&self) -> u64 {
                self.frame
            }

            fn bank_prepared(&self, _: NativeSePlay) -> bool {
                false
            }

            fn bind_bank(
                &self,
                _: &NativeSoundBankAdmission,
            ) -> io::Result<Arc<dyn NativeSoundWork>> {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "digest protocol fixture has no sound banks",
                ))
            }

            fn advance(
                &self,
                credit: &BgmClockCredit,
                commands: &[(u64, NativeSoundCommand)],
            ) -> io::Result<NativeSoundStep> {
                if Some(credit.iop_frame) != self.frame.checked_add(1) || !commands.is_empty() {
                    return Err(invalid(
                        "digest fixture requires its next empty sound credit",
                    ));
                }
                if self.mutate_during_advance {
                    // Deliberately break the immutable checkpoint contract.
                    // Final service acceptance must still reject this owner.
                    self.shared_digest_word.fetch_add(1, Ordering::SeqCst);
                }
                let mut next = self.clone();
                next.frame = credit.iop_frame;
                let pcm: Arc<[[i16; 2]]> = vec![[19, -19]; 800].into();
                let output = NativeSoundPcm {
                    ee_tick: credit.ee_tick,
                    iop_frame: credit.iop_frame,
                    service_serial: credit.serial,
                    sha256: lycoris_formats::sac::work::pcm_hash(&pcm),
                    pcm,
                    alternate_pcm: None,
                    alternate_sha256: None,
                    sounding_se: 0,
                    sounding_voice: 0,
                    writes: Arc::from([]),
                };
                Ok(NativeSoundStep {
                    next: Arc::new(next),
                    receipts: Vec::new(),
                    output,
                })
            }

            fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
                self.folds.fetch_add(1, Ordering::SeqCst);
                self.profile.fold_digest(word);
                word(self.frame as u32);
                word((self.frame >> 32) as u32);
                for _ in 0..self.digest_word_count.load(Ordering::SeqCst) {
                    word(self.shared_digest_word.load(Ordering::SeqCst));
                }
            }

            fn retained_bytes(&self) -> usize {
                std::mem::size_of::<Self>()
            }

            fn validate(&self) -> io::Result<()> {
                Ok(())
            }
        }

        fn counted_service(mutate_during_advance: bool) -> (BgmService, Arc<AtomicUsize>) {
            let sound = DigestSoundWork::new(mutate_during_advance);
            let folds = sound.folds.clone();
            let service = BgmService::new_with_sound(
                QualifiedBgmInit::usa_small_ring(false),
                Arc::new(sound),
            )
            .unwrap();
            service.resume(BgmServiceCut::default()).unwrap();
            // Construction seals the initial owner. Count the following job
            // separately from that initial canonical traversal.
            folds.store(0, Ordering::SeqCst);
            (service, folds)
        }

        fn first_credit() -> BgmClockCredit {
            BgmClockState::default()
                .next(BgmCreditKind::Held, 0)
                .unwrap()
        }

        #[test]
        fn checked_predecessor_matches_public_execution_and_exact_output() {
            let mut work = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
            work.sound = Some(Arc::new(DigestSoundWork::new(false)));
            let commands = [StampedBgmSourceCommand {
                serial: 1,
                origin: BgmOrigin::default(),
                boundary: BgmBoundary::default(),
                command: BgmSourceCommand::SetRegister { register: 0x1234 },
            }];
            let credit = first_credit();
            let budget = BgmWorkBudget::default();
            let uncached = work
                .execute_with_sound(&[], &[], &credit, &commands, budget)
                .unwrap();
            let checked = BgmCheckedPredecessor::capture(&work);
            let cached = checked
                .execute_with_sound(&[], &[], &credit, &commands, budget)
                .unwrap();
            assert_eq!(cached.before_fingerprint, uncached.before_fingerprint);
            assert_eq!(cached.next.digest(), uncached.next.digest());
            assert_eq!(cached.receipts, uncached.receipts);
            assert_eq!(cached.work_receipts, uncached.work_receipts);
            assert_eq!(cached.output, uncached.output);
            assert_eq!(cached.sound_output, uncached.sound_output);
            assert_eq!(cached.next.controls.register, 0x1234);
            assert_eq!(cached.next.last_command_serial, 1);
            work.validate_step(&cached, &credit, &commands, budget)
                .unwrap();
        }

        #[test]
        fn owned_job_reuses_fingerprint_but_freshly_compares_live_head_at_acceptance() {
            let (service, folds) = counted_service(false);
            let job = service.begin_job(first_credit(), false).unwrap();
            assert_eq!(folds.load(Ordering::SeqCst), 1);
            let step = service.execute_job(&job).unwrap();
            assert_eq!(folds.load(Ordering::SeqCst), 1);
            service.finish_job(job, Ok(step), false).unwrap();
            // Admission and acceptance compared the predecessor; the third
            // traversal sealed the newly accepted future exactly once.
            assert_eq!(folds.load(Ordering::SeqCst), 3);
            assert_eq!(service.cut().unwrap().accepted_credit, 1);
        }

        #[test]
        fn checked_worker_preserves_step_predicates_without_rehashing() {
            let (service, folds) = counted_service(false);
            let job = service.begin_job(first_credit(), false).unwrap();
            let step = service.execute_job(&job).unwrap();
            let mut malformed = vec![step.clone(); 5];
            malformed[0].before_fingerprint.0 ^= 1;
            malformed[1].credit_serial += 1;
            malformed[2].next.last_credit_serial += 1;
            malformed[3].next.profile.version += 1;
            malformed[4].next.next_receipt_serial += 1;
            for candidate in malformed {
                assert_eq!(
                    job.head
                        .validate_step(
                            &candidate,
                            &job.credit,
                            &job.commands,
                            BgmWorkBudget::default()
                        )
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::InvalidData,
                );
            }
            assert_eq!(folds.load(Ordering::SeqCst), 1);
            service.finish_job(job, Ok(step), false).unwrap();
        }

        #[test]
        fn public_step_validation_still_recomputes_a_mutable_predecessor() {
            let mut work = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
            let credit = first_credit();
            let budget = BgmWorkBudget::default();
            let step = work.execute(&[], &credit, &[], budget).unwrap();
            work.controls.register = 1;
            assert_eq!(
                work.validate_step(&step, &credit, &[], budget)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }

        #[test]
        fn checked_lease_rejects_changed_live_head_without_accepting_credit() {
            let (service, _) = counted_service(false);
            let job = service.begin_job(first_credit(), false).unwrap();
            let step = service.execute_job(&job).unwrap();
            {
                let mut ledger = service.lock().unwrap();
                let mut changed = ledger.head.as_work().clone();
                changed.controls.register = 1;
                ledger.head = BgmOwnedHead::seal(changed);
            }
            let error = service.finish_job(job, Ok(step), false).unwrap_err();
            assert!(error.to_string().contains("predecessor lease"));
            assert_eq!(service.cut().unwrap(), BgmServiceCut::default());
            assert!(!service.status().unwrap().in_flight);
            assert!(service.peek_batch().unwrap().is_none());
            assert!(service.lock().unwrap().callbacks.is_empty());
        }

        #[test]
        fn checked_lease_rejects_interior_mutation_and_public_validation_also_rehashes() {
            let (service, _) = counted_service(true);
            let public_predecessor = service.lock().unwrap().head.as_work().clone();
            let job = service.begin_job(first_credit(), false).unwrap();
            let step = service.execute_job(&job).unwrap();
            assert_eq!(
                public_predecessor
                    .validate_step(&step, &job.credit, &job.commands, BgmWorkBudget::default())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData,
            );
            let error = service.finish_job(job, Ok(step), false).unwrap_err();
            assert!(error.to_string().contains("predecessor lease"));
            assert_eq!(service.cut().unwrap(), BgmServiceCut::default());
            assert!(!service.status().unwrap().in_flight);
            assert!(service.peek_batch().unwrap().is_none());
        }

        #[test]
        fn fresh_fingerprint_rejects_missing_or_extra_shared_words_before_acceptance() {
            for count in [0, 2] {
                let sound = DigestSoundWork::new(false);
                let length = sound.digest_word_count.clone();
                let service = BgmService::new_with_sound(
                    QualifiedBgmInit::usa_small_ring(false),
                    Arc::new(sound),
                )
                .unwrap();
                service.resume(BgmServiceCut::default()).unwrap();
                let job = service.begin_job(first_credit(), false).unwrap();
                let step = service.execute_job(&job).unwrap();
                length.store(count, Ordering::SeqCst);
                let error = service.finish_job(job, Ok(step), false).unwrap_err();
                assert!(error.to_string().contains("predecessor lease"));
                assert_eq!(service.cut().unwrap(), BgmServiceCut::default());
                assert!(service.peek_batch().unwrap().is_none());
                assert!(service.lock().unwrap().callbacks.is_empty());
            }
        }

        #[test]
        fn fresh_fingerprint_rejects_changed_sound_before_a_new_job_is_leased() {
            let sound = DigestSoundWork::new(false);
            let word = sound.shared_digest_word.clone();
            let service = BgmService::new_with_sound(
                QualifiedBgmInit::usa_small_ring(false),
                Arc::new(sound),
            )
            .unwrap();
            service.resume(BgmServiceCut::default()).unwrap();
            word.store(19, Ordering::SeqCst);
            assert!(service.begin_job(first_credit(), false).is_err());
            assert_eq!(service.cut().unwrap(), BgmServiceCut::default());
            assert!(!service.status().unwrap().in_flight);
        }

        #[test]
        fn equal_numeric_cut_does_not_authorize_a_replaced_owner_or_stale_lease() {
            for replace_owner in [false, true] {
                let (service, _) = counted_service(false);
                let job = service.begin_job(first_credit(), false).unwrap();
                let step = service.execute_job(&job).unwrap();
                {
                    let mut ledger = service.lock().unwrap();
                    if replace_owner {
                        // Exactly equal state/cut is still another ownership
                        // incarnation; a previous job cannot commit over it.
                        ledger.head = BgmOwnedHead::seal(ledger.head.as_work().clone());
                    } else {
                        ledger.in_flight.as_mut().unwrap().id += 1;
                    }
                }
                assert!(service.finish_job(job, Ok(step), false).is_err());
                assert_eq!(service.cut().unwrap(), BgmServiceCut::default());
                assert!(service.peek_batch().unwrap().is_none());
            }
        }

        #[test]
        fn owned_head_outputs_and_frozen_futures_match_public_fresh_execution() {
            let (service, _) = counted_service(false);
            let mut reference = service.lock().unwrap().head.as_work().clone();
            let mut clock = BgmClockState::default();
            for _ in 0..6 {
                let credit = clock.next(BgmCreditKind::Held, 0).unwrap();
                let expected = reference
                    .execute_with_sound(&[], &[], &credit, &[], BgmWorkBudget::default())
                    .unwrap();
                reference
                    .validate_step(&expected, &credit, &[], BgmWorkBudget::default())
                    .unwrap();
                service.admit_credit(credit).unwrap();
                let batch = service.peek_batch().unwrap().unwrap();
                assert_eq!(batch.sound_output, expected.sound_output);
                assert_eq!(batch.output.as_ref(), expected.output.as_slice());
                let frozen = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
                assert_eq!(frozen.work.digest(), expected.next.digest());
                assert_eq!(
                    frozen.work.runtime_fingerprint(),
                    expected.next.runtime_fingerprint()
                );
                frozen.validate().unwrap();
                service
                    .ack_batch(BgmBatchAck {
                        session_generation: batch.session_generation,
                        service_serial: batch.service_serial,
                        disposition: BgmBatchDisposition::Discarded,
                    })
                    .unwrap();
                service.resume(frozen.cut).unwrap();
                reference = expected.next;
                clock = clock.accepted(credit).unwrap();
            }
        }

        #[test]
        fn public_frozen_work_edits_cannot_reuse_an_owned_fingerprint() {
            let (service, _) = counted_service(false);
            let frozen = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
            let original = cut_digest(&frozen);
            let mut changed = frozen.clone();
            changed.work.controls.register = 19;
            assert_ne!(cut_digest(&changed), original);
            assert_eq!(frozen.retained_bytes(), changed.retained_bytes());
        }

        #[test]
        fn frozen_cut_v2_encodes_two_fingerprint_words_and_observes_shared_mutation() {
            let sound = DigestSoundWork::new(false);
            let shared = sound.shared_digest_word.clone();
            let service = BgmService::new_with_sound(
                QualifiedBgmInit::usa_small_ring(false),
                Arc::new(sound),
            )
            .unwrap();
            let frozen = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
            let mut folded = Vec::new();
            frozen.fold_digest(&mut |word| folded.push(word));
            assert_eq!(folded[0], 0x4247_5332);
            let mut clock_words = Vec::new();
            frozen.clock.fold_digest(&mut |word| clock_words.push(word));
            let index = 1 + clock_words.len();
            let fingerprint = frozen.work.runtime_fingerprint().0;
            assert_eq!(
                folded[index..index + 2],
                [fingerprint as u32, (fingerprint >> 32) as u32]
            );
            let mut control_words = Vec::new();
            frozen
                .control
                .fold_digest(&mut |word| control_words.push(word));
            assert_eq!(
                &folded[index + 2..index + 2 + control_words.len()],
                control_words.as_slice()
            );
            let original = cut_digest(&frozen);
            shared.store(0x8000_ffff, Ordering::SeqCst);
            assert_ne!(cut_digest(&frozen), original);
        }

        #[test]
        fn aborted_candidate_drops_its_owner_and_restore_seals_a_fresh_lineage() {
            let (service, _) = counted_service(false);
            let staged = stage_next(&service);
            let candidate_owner = {
                let ledger = service.lock().unwrap();
                Arc::downgrade(&ledger.staged.as_ref().unwrap().work)
            };
            service.abort_run(staged.from).unwrap();
            assert!(
                candidate_owner.upgrade().is_none(),
                "public frozen cut retains work, not the staged owner"
            );
            assert_eq!(service.cut().unwrap(), BgmServiceCut::default());
            assert!(service.peek_batch().unwrap().is_none());
            drop(staged);
            let saved = service.freeze(BgmBarrierKind::Save).unwrap();
            let digest = cut_digest(&saved);
            let old_owner = Arc::downgrade(&service.lock().unwrap().head);
            service.restore(saved.clone(), 1).unwrap();
            assert!(old_owner.upgrade().is_none());
            let restored = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
            assert_eq!(cut_digest(&restored), digest);
            assert_eq!(service.status().unwrap().session_generation, 1);
            assert!(
                service.restore(saved, 1).is_err(),
                "stale attachment remains refused"
            );
            service.resume(restored.cut).unwrap();
            service.admit_credit(first_credit()).unwrap();
            assert_eq!(service.cut().unwrap().accepted_credit, 1);
        }

        #[test]
        fn staged_source_mutation_is_refused_before_run_clock_or_output_commit() {
            let sound = DigestSoundWork::new(false);
            let word = sound.shared_digest_word.clone();
            let service = BgmService::new_with_sound(
                QualifiedBgmInit::usa_small_ring(false),
                Arc::new(sound),
            )
            .unwrap();
            let staged = stage_next(&service);
            word.store(0x8000_0001, Ordering::SeqCst);
            let error = service
                .commit_run(BgmRunCommit {
                    from: staged.from,
                    ee_tick: staged.candidate.cut.ee_tick,
                    controller: staged.candidate.control.clone(),
                    consumed_receipt: 0,
                    commands: Arc::from([]),
                    effects: Arc::from([]),
                })
                .unwrap_err();
            assert!(error.to_string().contains("source changed before commit"));
            assert_eq!(service.cut().unwrap(), BgmServiceCut::default());
            assert!(service.peek_batch().unwrap().is_none());
            assert!(service.lock().unwrap().callbacks.is_empty());
        }
    }
}
