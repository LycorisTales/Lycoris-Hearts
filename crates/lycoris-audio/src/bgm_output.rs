//! Bounded delivery of PCM already produced by the sound service.
//!
//! This module cannot decode SAC, apply a music gain, advance an IOP credit or
//! change the music controller. Its only PCM operation is rate conversion.
use crate::resample::RateConverter;
use crate::transport::StereoFrame;
use lycoris_core::digest::Digest;
use lycoris_engine::bgm_control::{BgmControlSnapshot, BgmEffect, MAX_BGM_EFFECTS};
use lycoris_engine::bgm_service::BgmCommittedBatch;
use lycoris_engine::bgm_source::{BgmOutputSpan, BgmToken};
use lycoris_engine::native_sound::RECORDING_LANES;
use std::{
    collections::{BTreeMap, VecDeque},
    io,
};

pub const MAX_BGM_DELIVERY_SPANS: usize = 8;
pub const MAX_BGM_DELIVERY_PCM_BYTES: usize = 64 * 1024;
pub const NATIVE_BGM_OUTPUT_RATE: u32 = 48_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmDeliveryDisposition {
    Accepted,
    Duplicate,
    Discarded,
    DeliveryOverrun,
}

/// The bounded consumer's reply to one delivery. It says only whether the
/// consumer took the batch, not what the sound service did with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmDeliveryReceipt {
    pub session_generation: u64,
    pub service_serial: u64,
    pub disposition: BgmDeliveryDisposition,
    pub span_serial: u64,
    pub retained_spans: usize,
    pub retained_pcm_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BgmConsumerCut {
    pub ee_tick: u64,
    pub service_serial: u64,
    pub span_serial: u64,
}

/// Cheap scalar delivery counts for an explicitly enabled worker probe.
/// Reading it does not hash PCM, allocate a snapshot or advance the sound service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmConsumerProbe {
    pub attachment: u64,
    pub cut: BgmConsumerCut,
    pub consumed_source_frames: u64,
    pub queued_frames: u64,
    pub staged_batches: usize,
    pub overrun: Option<BgmDeliveryOverrun>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmDeliveryOverrunReason {
    Capacity,
    SkippedServiceCredit,
    ProducerDetached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmDeliveryOverrun {
    pub reason: BgmDeliveryOverrunReason,
    pub service_serial: u64,
    pub span_serial: u64,
    pub attempted_spans: usize,
    pub attempted_pcm_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgmPendingSpanInspection {
    pub span_serial: u64,
    pub ee_tick: u64,
    pub token: BgmToken,
    pub frame_offset: usize,
    pub frames: usize,
    pub ring_before: u32,
    pub ring_after: u32,
    pub source_frame_start: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgmConsumerInspection {
    /// Delivery connection number; excluded from the device-free future hash.
    pub attachment: u64,
    pub cut: BgmConsumerCut,
    pub last_effect_serial: u64,
    pub consumed_source_frames: u64,
    pub converted_output_frames: u64,
    pub pending: Vec<BgmPendingSpanInspection>,
    pub staged: Vec<BgmStagedBatchInspection>,
    pub applied_receipts: Vec<(u64, [u8; 32])>,
    pub overrun: Option<BgmDeliveryOverrun>,
    /// The last ordered source credit performed an actual DMA ring read.
    pub output_active: bool,
    pub digest: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgmStagedBatchInspection {
    pub ee_tick: u64,
    pub service_serial: u64,
    pub digest: [u8; 32],
    pub spans: Vec<BgmPendingSpanInspection>,
}

#[derive(Clone)]
struct PendingSpan {
    span: BgmOutputSpan,
    offset: usize,
    /// Earlier sound frames for which the service produced no music.
    /// These occupy output time without advancing the source converter.
    silent_prefix: usize,
}

/// Checkpointable physical BGM future. Immutable span bodies are shared.
#[derive(Clone)]
pub(crate) struct NativeBgmConsumer {
    attachment: u64,
    control: Option<BgmControlSnapshot>,
    queue: VecDeque<PendingSpan>,
    retained_pcm_bytes: usize,
    staged: BTreeMap<u64, BgmCommittedBatch>,
    staged_pcm_bytes: usize,
    staged_spans: usize,
    converter: RateConverter,
    cut: BgmConsumerCut,
    last_effect_serial: u64,
    last_batch_digest: Option<[u8; 32]>,
    applied_receipts: VecDeque<(u64, [u8; 32])>,
    overrun: Option<BgmDeliveryOverrun>,
    output_active: bool,
    sound: crate::native_sound_output::NativeSoundConsumer,
}

impl NativeBgmConsumer {
    pub(crate) fn new(attachment: u64, timeline_rate: u32) -> io::Result<Self> {
        // The sound profile covers actual ring reads, not made-up idle
        // samples. Keep the sound mixer at its own 48 kHz rate; final
        // device-rate conversion still follows the complete mixed block.
        if timeline_rate != NATIVE_BGM_OUTPUT_RATE {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "music output needs 48000 Hz timeline",
            ));
        }
        let converter = RateConverter::try_new(NATIVE_BGM_OUTPUT_RATE, timeline_rate)
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self {
            attachment,
            control: None,
            queue: VecDeque::new(),
            retained_pcm_bytes: 0,
            converter,
            cut: BgmConsumerCut::default(),
            staged: BTreeMap::new(),
            staged_pcm_bytes: 0,
            staged_spans: 0,
            last_effect_serial: 0,
            last_batch_digest: None,
            overrun: None,
            applied_receipts: VecDeque::new(),
            output_active: false,
            sound: Default::default(),
        })
    }

    /// A consumer continuing a sound service that was restored at `cut` with
    /// no history before it (an emulator-style snapshot load). Nothing is
    /// held or replayed: the next ordered batch of `attachment` is
    /// `cut.service_serial + 1`, its spans follow `cut.span_serial`, and the
    /// source sound lane adopts the IOP ordinal of its first body.
    pub(crate) fn restored(
        attachment: u64,
        timeline_rate: u32,
        cut: BgmConsumerCut,
    ) -> io::Result<Self> {
        let mut consumer = Self::new(attachment, timeline_rate)?;
        consumer.cut = cut;
        consumer.sound =
            crate::native_sound_output::NativeSoundConsumer::restored(cut.service_serial);
        Ok(consumer)
    }

    /// Batches of `attachment` kept while an earlier batch is still missing. A
    /// cold consumer that received a restored service's first credits before
    /// the restore itself holds them here, already acknowledged as accepted.
    pub(crate) fn staged_batches(&self, attachment: u64) -> Vec<BgmCommittedBatch> {
        if self.attachment != attachment {
            return Vec::new();
        }
        self.staged.values().cloned().collect()
    }

    pub(crate) fn control(&self) -> Option<&BgmControlSnapshot> {
        self.control.as_ref()
    }
    pub(crate) fn consumed_source_frames(&self) -> u64 {
        self.converter.input_frames()
    }

    /// These frames have already been committed in order by the sound service.
    /// Their EE stamps say where they came from; they do not wait on the separate
    /// SE/dialogue request clock, which can remain held after that commit.
    fn ready_frames(&self) -> usize {
        self.queue
            .iter()
            .map(|pending| pending.silent_prefix + pending.span.pcm.len() - pending.offset)
            .sum()
    }

    pub(crate) fn render_ready(&self, frames: usize) -> bool {
        if self.overrun.is_some() {
            // A combined sound bus cannot render a detached music block
            // as silence while consuming its kept sound credit.
            // The worker reports the existing delivery fault before resuming.
            return !self.sound.enabled();
        }
        (!self.output_active || self.ready_frames() >= frames)
            && (!self.sound.enabled() || self.sound.ready_frames() >= frames)
    }
    pub(crate) fn has_native_sound(&self) -> bool {
        self.sound.enabled()
    }
    pub(crate) fn sound_delivery_pending(&self) -> bool {
        self.sound.enabled()
            && (self.sound.ready_frames() > 0 || !self.queue.is_empty() || !self.staged.is_empty())
    }
    pub(crate) fn read_sound(
        &mut self,
        primary: &mut [i16],
        alternates: [Option<&mut [i16]>; RECORDING_LANES],
        speech: Option<&mut [i16]>,
        felt: Option<&mut [i16]>,
    ) -> io::Result<([u8; 2], usize)> {
        if self.sound.ready_frames() < primary.len() / 2 {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "sound not ready for whole audio block",
            ));
        }
        self.sound.read(primary, alternates, speech, felt)
    }
    /// Whether the last sound read carried recording lane `lane`'s bus
    /// throughout.
    pub(crate) fn sound_alternate_read(&self, lane: usize) -> bool {
        self.sound.alternate_read(lane)
    }

    /// Leave a delivery in its existing bounded transport reservation while
    /// one render can free the consumer's PCM capacity. A missing earlier batch,
    /// oversized body or detached consumer still takes the normal refusal path.
    pub(crate) fn admission_waits_for_render(
        &self,
        batch: &BgmCommittedBatch,
        frames: usize,
    ) -> bool {
        if self.overrun.is_some()
            || batch.session_generation != self.attachment
            || batch.service_serial <= self.cut.service_serial
            || self.staged.contains_key(&batch.service_serial)
            || !self.render_ready(frames)
            || batch.output.len() > MAX_BGM_DELIVERY_SPANS
        {
            return false;
        }
        let bytes = batch.pcm_bytes();
        if bytes > MAX_BGM_DELIVERY_PCM_BYTES {
            return false;
        }
        self.staged.len() >= MAX_BGM_DELIVERY_SPANS
            || self.queue.len()
                + self.sound.spans()
                + self.staged_spans
                + batch.output.len()
                + usize::from(batch.sound_output.is_some())
                > MAX_BGM_DELIVERY_SPANS
            || self.retained_pcm_bytes + self.sound.bytes() + self.staged_pcm_bytes + bytes
                > MAX_BGM_DELIVERY_PCM_BYTES
    }
    pub(crate) fn probe(&self) -> BgmConsumerProbe {
        BgmConsumerProbe {
            attachment: self.attachment,
            cut: self.cut,
            consumed_source_frames: self.converter.input_frames(),
            queued_frames: self
                .queue
                .iter()
                .map(|pending| (pending.span.pcm.len() - pending.offset) as u64)
                .sum::<u64>()
                + self
                    .staged
                    .values()
                    .flat_map(|batch| batch.output.iter())
                    .map(|span| span.pcm.len() as u64)
                    .sum::<u64>(),
            staged_batches: self.staged.len(),
            overrun: self.overrun,
        }
    }
    pub(crate) fn detach(&mut self, attachment: u64, cut: BgmConsumerCut) -> io::Result<()> {
        if attachment != self.attachment {
            return Err(invalid("music detach: stale connection"));
        }
        if self.overrun.is_none() {
            self.overrun = Some(BgmDeliveryOverrun {
                reason: BgmDeliveryOverrunReason::ProducerDetached,
                service_serial: cut.service_serial,
                span_serial: cut.span_serial,
                attempted_spans: self.queue.len(),
                attempted_pcm_bytes: self.retained_pcm_bytes,
            });
        }
        Ok(())
    }

    /// Rebind after a delivery overrun: a newer connection resumes at the
    /// producer's cut. Everything kept for the old connection, and the
    /// overrun itself, is dropped; the sound lane stays enabled and
    /// continues from the same service/IOP credit.
    pub(crate) fn rebind(
        &mut self,
        attachment: u64,
        cut: BgmConsumerCut,
        iop_frame: u64,
    ) -> io::Result<()> {
        if attachment <= self.attachment {
            return Err(invalid("music reattach: stale connection"));
        }
        self.attachment = attachment;
        self.control = None;
        self.queue.clear();
        self.retained_pcm_bytes = 0;
        self.staged.clear();
        self.staged_pcm_bytes = 0;
        self.staged_spans = 0;
        self.converter.reset();
        self.cut = cut;
        self.last_effect_serial = 0;
        self.last_batch_digest = None;
        self.applied_receipts.clear();
        self.overrun = None;
        self.output_active = false;
        self.sound = crate::native_sound_output::NativeSoundConsumer::resumed(
            self.sound.enabled(),
            cut.service_serial,
            iop_frame,
        );
        Ok(())
    }

    pub(crate) fn apply(&mut self, batch: &BgmCommittedBatch) -> io::Result<BgmDeliveryReceipt> {
        let mut candidate = self.clone();
        let receipt = candidate.retain_ordered(batch)?;
        *self = candidate;
        Ok(receipt)
    }

    fn retain_ordered(&mut self, batch: &BgmCommittedBatch) -> io::Result<BgmDeliveryReceipt> {
        if batch.session_generation != self.attachment {
            return Err(invalid("music batch from another connection"));
        }
        // Batches after a gap are kept before the missing batch arrives. Validate
        // their own bounds before hashing or keeping them; only
        // cross-batch effect order waits for the contiguous application cut.
        batch
            .control
            .validate()
            .map_err(|error| invalid(&error.to_string()))?;
        if batch.effects.len() > MAX_BGM_EFFECTS {
            return Err(invalid("music batch has too many effects"));
        }
        let mut prior_effect = 0;
        for effect in batch.effects.iter() {
            if effect.effect_serial <= prior_effect {
                return Err(invalid("music batch effects zero, duplicated or reordered"));
            }
            prior_effect = effect.effect_serial;
        }
        if batch.output.len() > MAX_BGM_DELIVERY_SPANS {
            let bytes = batch
                .output
                .iter()
                .try_fold(0usize, |bytes, span| {
                    bytes.checked_add(span.pcm.len().checked_mul(4)?)
                })
                .ok_or_else(|| invalid("music batch byte count overflow"))?;
            if self.overrun.is_none() {
                self.overrun = Some(BgmDeliveryOverrun {
                    reason: BgmDeliveryOverrunReason::Capacity,
                    service_serial: batch.service_serial,
                    span_serial: batch
                        .output
                        .first()
                        .map_or(self.cut.span_serial, |span| span.span_serial),
                    attempted_spans: self.queue.len() + self.staged_spans + batch.output.len(),
                    attempted_pcm_bytes: self.retained_pcm_bytes + self.staged_pcm_bytes + bytes,
                });
            }
            return Ok(self.receipt(
                batch.service_serial,
                BgmDeliveryDisposition::DeliveryOverrun,
            ));
        }
        for span in batch.output.iter() {
            span.validate()?;
        }
        if batch.control.sound.is_some() != batch.sound_output.is_some() {
            return Err(invalid("music batch sound control and PCM mismatch"));
        }
        if let Some(sound) = &batch.sound_output {
            sound.validate()?;
            if sound.service_serial != batch.service_serial || sound.ee_tick != batch.ee_tick {
                return Err(invalid("sound PCM serial or tick differs from batch"));
            }
        }
        let digest = batch_digest(batch);
        if let Some((_, applied)) = self
            .applied_receipts
            .iter()
            .find(|(serial, _)| *serial == batch.service_serial)
        {
            return if *applied == digest {
                Ok(self.receipt(batch.service_serial, BgmDeliveryDisposition::Duplicate))
            } else {
                Err(invalid(
                    "music batch serial already applied with other contents",
                ))
            };
        }
        if self.last_batch_digest == Some(digest) && batch.service_serial == self.cut.service_serial
        {
            return Ok(self.receipt(batch.service_serial, BgmDeliveryDisposition::Duplicate));
        }
        if let Some(earlier) = self.staged.get(&batch.service_serial) {
            return if batch_digest(earlier) == digest {
                Ok(self.receipt(batch.service_serial, BgmDeliveryDisposition::Duplicate))
            } else {
                Err(invalid(
                    "music batch serial already staged with other contents",
                ))
            };
        }
        if batch.service_serial == 0
            || (self.last_batch_digest.is_some() && batch.service_serial <= self.cut.service_serial)
        {
            return Err(invalid("music batch stale or conflicts with applied batch"));
        }
        if self.overrun.is_some() {
            return Ok(self.receipt(
                batch.service_serial,
                BgmDeliveryDisposition::DeliveryOverrun,
            ));
        }
        let mut bytes = 0usize;
        let mut prior_span = 0;
        for span in batch.output.iter() {
            if span.service_serial != batch.service_serial
                || span.ee_tick != batch.ee_tick
                || span.span_serial <= prior_span
            {
                return Err(invalid("music span serial, tick or order mismatch"));
            }
            bytes = bytes
                .checked_add(span.pcm.len() * 4)
                .ok_or_else(|| invalid("staged music byte count overflow"))?;
            prior_span = span.span_serial;
        }
        bytes = batch.pcm_bytes();
        let attempted_spans = self
            .queue
            .len()
            .checked_add(self.sound.spans())
            .ok_or_else(|| invalid("queued music and sound span count overflow"))?
            .checked_add(self.staged_spans)
            .and_then(|count| {
                count.checked_add(batch.output.len() + usize::from(batch.sound_output.is_some()))
            })
            .ok_or_else(|| invalid("music and sound span count overflow"))?;
        let attempted_pcm_bytes = self
            .retained_pcm_bytes
            .checked_add(self.sound.bytes())
            .and_then(|count| count.checked_add(self.staged_pcm_bytes))
            .and_then(|count| count.checked_add(bytes))
            .ok_or_else(|| invalid("music and sound PCM byte count overflow"))?;
        if self.staged.len() >= MAX_BGM_DELIVERY_SPANS
            || attempted_spans > MAX_BGM_DELIVERY_SPANS
            || attempted_pcm_bytes > MAX_BGM_DELIVERY_PCM_BYTES
        {
            self.overrun = Some(BgmDeliveryOverrun {
                reason: BgmDeliveryOverrunReason::Capacity,
                service_serial: batch.service_serial,
                span_serial: batch
                    .output
                    .first()
                    .map_or(self.cut.span_serial, |span| span.span_serial),
                attempted_spans,
                attempted_pcm_bytes,
            });
            return Ok(self.receipt(
                batch.service_serial,
                BgmDeliveryDisposition::DeliveryOverrun,
            ));
        }
        self.staged_pcm_bytes += bytes;
        self.staged_spans += batch.output.len() + usize::from(batch.sound_output.is_some());
        self.staged.insert(batch.service_serial, batch.clone());
        while let Some(next) = self.cut.service_serial.checked_add(1) {
            let Some(ready) = self.staged.remove(&next) else {
                break;
            };
            self.staged_pcm_bytes -= ready.pcm_bytes();
            self.staged_spans -= ready.output.len() + usize::from(ready.sound_output.is_some());
            self.apply_ordered(&ready)?;
        }
        Ok(self.receipt(batch.service_serial, BgmDeliveryDisposition::Accepted))
    }

    fn apply_ordered(&mut self, batch: &BgmCommittedBatch) -> io::Result<BgmDeliveryReceipt> {
        if batch.session_generation != self.attachment {
            return Err(invalid("music batch from another connection"));
        }
        let digest = batch_digest(batch);
        if self.last_batch_digest == Some(digest) && batch.service_serial == self.cut.service_serial
        {
            return Ok(self.receipt(batch.service_serial, BgmDeliveryDisposition::Duplicate));
        }
        if self.last_batch_digest.is_some() && batch.service_serial <= self.cut.service_serial {
            return Err(invalid("music batch stale or conflicts with applied batch"));
        }
        if self.overrun.is_some() {
            return Ok(self.receipt(
                batch.service_serial,
                BgmDeliveryDisposition::DeliveryOverrun,
            ));
        }
        if self.last_batch_digest.is_some()
            && self.cut.service_serial.checked_add(1) != Some(batch.service_serial)
        {
            self.overrun = Some(BgmDeliveryOverrun {
                reason: BgmDeliveryOverrunReason::SkippedServiceCredit,
                service_serial: batch.service_serial,
                span_serial: batch
                    .output
                    .first()
                    .map_or(self.cut.span_serial, |span| span.span_serial),
                attempted_spans: self.queue.len() + batch.output.len(),
                attempted_pcm_bytes: self.retained_pcm_bytes
                    + batch
                        .output
                        .iter()
                        .map(|span| span.pcm.len() * 4)
                        .sum::<usize>(),
            });
            return Ok(self.receipt(
                batch.service_serial,
                BgmDeliveryDisposition::DeliveryOverrun,
            ));
        }

        let mut span_serial = self.cut.span_serial;
        let mut effect_serial = self.last_effect_serial;
        let mut bytes = 0usize;
        for effect in batch.effects.iter() {
            if effect.effect_serial <= effect_serial {
                return Err(invalid("music effects stale or reordered"));
            }
            effect_serial = effect.effect_serial;
        }
        for span in batch.output.iter() {
            if span.span_serial <= span_serial
                || span.service_serial != batch.service_serial
                || span.ee_tick != batch.ee_tick
                || span.source_rate != NATIVE_BGM_OUTPUT_RATE
                || span.pcm.is_empty()
                || span.pcm.len() > 1024
            {
                return Err(invalid("music PCM span invalid: order, tick, rate or size"));
            }
            bytes = bytes
                .checked_add(span.pcm.len() * 4)
                .ok_or_else(|| invalid("music delivery byte count overflow"))?;
            span_serial = span.span_serial;
        }
        let attempted_spans = self
            .queue
            .len()
            .checked_add(self.sound.spans())
            .and_then(|count| {
                count.checked_add(batch.output.len() + usize::from(batch.sound_output.is_some()))
            })
            .ok_or_else(|| invalid("music delivery span count overflow"))?;
        let attempted_pcm_bytes = self
            .retained_pcm_bytes
            .checked_add(self.sound.bytes())
            .and_then(|count| count.checked_add(batch.pcm_bytes()))
            .ok_or_else(|| invalid("music delivery byte count overflow"))?;
        if attempted_spans > MAX_BGM_DELIVERY_SPANS
            || attempted_pcm_bytes > MAX_BGM_DELIVERY_PCM_BYTES
        {
            // The producer keeps the refused body until its explicit overrun
            // acknowledgement/cancellation. Do not silently drop queued PCM.
            self.overrun = Some(BgmDeliveryOverrun {
                reason: BgmDeliveryOverrunReason::Capacity,
                service_serial: batch.service_serial,
                span_serial: batch
                    .output
                    .first()
                    .map_or(span_serial, |span| span.span_serial),
                attempted_spans,
                attempted_pcm_bytes,
            });
            return Ok(self.receipt(
                batch.service_serial,
                BgmDeliveryDisposition::DeliveryOverrun,
            ));
        }
        // The sound queue includes inactive music intervals. Preserve the
        // uncovered tail before the first span of this credit, even when
        // several credits arrive ahead of playback or share a held tick.
        let mut silent_prefix = if batch.sound_output.is_some() && !batch.output.is_empty() {
            self.sound
                .ready_frames()
                .saturating_sub(self.ready_frames())
        } else {
            0
        };
        if let Some(sound) = &batch.sound_output {
            self.sound.accept(sound)?;
        }
        for span in batch.output.iter() {
            self.queue.push_back(PendingSpan {
                span: span.clone(),
                offset: 0,
                silent_prefix: std::mem::take(&mut silent_prefix),
            });
        }
        self.retained_pcm_bytes += bytes;
        self.control = Some(batch.control.clone());
        // An empty, ordered credit is the sound service's actual inactive
        // interval (startup, stop or pause); do not infer it from EE bank flags.
        self.output_active = !batch.output.is_empty();
        self.cut = BgmConsumerCut {
            ee_tick: batch.ee_tick,
            service_serial: batch.service_serial,
            span_serial,
        };
        self.last_effect_serial = effect_serial;
        self.last_batch_digest = Some(digest);
        self.applied_receipts
            .push_back((batch.service_serial, digest));
        if self.applied_receipts.len() > MAX_BGM_DELIVERY_SPANS {
            self.applied_receipts.pop_front();
        }
        Ok(self.receipt(batch.service_serial, BgmDeliveryDisposition::Accepted))
    }

    fn receipt(
        &self,
        service_serial: u64,
        disposition: BgmDeliveryDisposition,
    ) -> BgmDeliveryReceipt {
        BgmDeliveryReceipt {
            session_generation: self.attachment,
            service_serial,
            disposition,
            span_serial: self.cut.span_serial,
            retained_spans: self.queue.len() + self.sound.spans() + self.staged_spans,
            retained_pcm_bytes: self.retained_pcm_bytes
                + self.sound.bytes()
                + self.staged_pcm_bytes,
        }
    }

    /// Fill only from already committed spans. Empty periods are output
    /// silence; they never count as SAC data being ready.
    pub(crate) fn read_into(&mut self, _tick: u64, out: &mut [StereoFrame]) -> usize {
        out.fill([0; 2]);
        if self.overrun.is_some() {
            return 0;
        }
        let mut written = 0;
        let mut music_frames = 0;
        while written < out.len() {
            let Some(pending) = self.queue.front_mut() else {
                break;
            };
            let skip = pending.silent_prefix.min(out.len() - written);
            pending.silent_prefix -= skip;
            written += skip;
            if written == out.len() {
                break;
            }
            let report = self
                .converter
                .convert(&pending.span.pcm[pending.offset..], &mut out[written..]);
            pending.offset += report.input_frames;
            written += report.output_frames;
            music_frames += report.output_frames;
            if pending.offset == pending.span.pcm.len() {
                self.retained_pcm_bytes -= pending.span.pcm.len() * 4;
                self.queue.pop_front();
            } else if report.input_frames == 0 && report.output_frames == 0 {
                break;
            }
        }
        music_frames
    }

    pub(crate) fn inspection(&self) -> BgmConsumerInspection {
        let mut hash = Digest::new();
        self.fold_future(&mut |word| hash.update(&word.to_le_bytes()));
        BgmConsumerInspection {
            attachment: self.attachment,
            cut: self.cut,
            last_effect_serial: self.last_effect_serial,
            consumed_source_frames: self.converter.input_frames(),
            converted_output_frames: self.converter.output_frames(),
            pending: self
                .queue
                .iter()
                .map(|pending| BgmPendingSpanInspection {
                    span_serial: pending.span.span_serial,
                    ee_tick: pending.span.ee_tick,
                    token: pending.span.token,
                    frame_offset: pending.offset,
                    frames: pending.span.pcm.len(),
                    ring_before: pending.span.ring_before,
                    ring_after: pending.span.ring_after,
                    source_frame_start: pending.span.source_frame_start,
                })
                .collect(),
            staged: self
                .staged
                .values()
                .map(|batch| BgmStagedBatchInspection {
                    ee_tick: batch.ee_tick,
                    service_serial: batch.service_serial,
                    digest: batch_digest(batch),
                    spans: batch
                        .output
                        .iter()
                        .map(|span| BgmPendingSpanInspection {
                            span_serial: span.span_serial,
                            ee_tick: span.ee_tick,
                            token: span.token,
                            frame_offset: 0,
                            frames: span.pcm.len(),
                            ring_before: span.ring_before,
                            ring_after: span.ring_after,
                            source_frame_start: span.source_frame_start,
                        })
                        .collect(),
                })
                .collect(),
            applied_receipts: self.applied_receipts.iter().copied().collect(),
            overrun: self.overrun,
            output_active: self.output_active,
            digest: hash.finish(),
        }
    }

    fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        word(0x4247_4431);
        for value in [
            self.cut.ee_tick,
            self.cut.service_serial,
            self.cut.span_serial,
            self.last_effect_serial,
        ] {
            fold_u64(word, value);
        }
        word(self.control.is_some() as u32);
        if let Some(control) = &self.control {
            control.fold_digest(word);
        }
        word(self.last_batch_digest.is_some() as u32);
        if let Some(digest) = self.last_batch_digest {
            fold_hash(word, digest);
        }
        word(self.applied_receipts.len() as u32);
        for (serial, digest) in &self.applied_receipts {
            fold_u64(word, *serial);
            fold_hash(word, *digest);
        }
        word(self.queue.len() as u32);
        word(self.retained_pcm_bytes as u32);
        for pending in &self.queue {
            pending.span.fold_digest(word);
            word(pending.offset as u32);
            word(pending.silent_prefix as u32);
        }
        word(self.staged.len() as u32);
        word(self.staged_spans as u32);
        word(self.staged_pcm_bytes as u32);
        for batch in self.staged.values() {
            fold_hash(word, batch_digest(batch));
        }
        self.converter.fold_future(word);
        self.sound.fold_future(word);
        // Formerly the seek reconstruction flag; kept so digests stay
        // comparable with earlier builds.
        word(0);
        word(self.output_active as u32);
        word(self.overrun.is_some() as u32);
        if let Some(overrun) = self.overrun {
            word(match overrun.reason {
                BgmDeliveryOverrunReason::Capacity => 0,
                BgmDeliveryOverrunReason::SkippedServiceCredit => 1,
                BgmDeliveryOverrunReason::ProducerDetached => 2,
            });
            fold_u64(word, overrun.service_serial);
            fold_u64(word, overrun.span_serial);
            word(overrun.attempted_spans as u32);
            word(overrun.attempted_pcm_bytes as u32);
        }
    }
}

pub(crate) fn batch_digest(batch: &BgmCommittedBatch) -> [u8; 32] {
    let mut hash = Digest::new();
    let word = &mut |value: u32| hash.update(&value.to_le_bytes());
    word(0x4247_4231);
    fold_u64(word, batch.ee_tick);
    fold_u64(word, batch.service_serial);
    batch.control.fold_digest(word);
    word(batch.effects.len() as u32);
    for stamped in batch.effects.iter() {
        fold_u64(word, stamped.effect_serial);
        fold_u64(word, stamped.origin.session);
        fold_u64(word, stamped.origin.tick);
        word(stamped.origin.order);
        fold_u64(word, stamped.origin.serial);
        stamped.boundary.fold_digest(word);
        word(stamped.token.is_some() as u32);
        if let Some(token) = stamped.token {
            token.fold_digest(word);
        }
        match stamped.effect {
            BgmEffect::Register { register } => {
                word(0);
                word(register as u32);
            }
            BgmEffect::Push { handle } => {
                word(1);
                word(handle as u32);
            }
            BgmEffect::PlayAccepted {
                bank,
                music,
                resume,
            } => {
                word(2);
                word(bank as u32);
                word(music);
                word(resume as u32);
            }
            BgmEffect::StopAccepted { selector, fade } => {
                word(3);
                word(selector as u32);
                word(u32::from(fade));
            }
            BgmEffect::ReleaseBank { bank } => {
                word(4);
                word(bank as u32);
            }
            BgmEffect::Reset { previous_reset } => {
                word(5);
                fold_u64(word, previous_reset);
            }
        }
    }
    word(batch.output.len() as u32);
    for span in batch.output.iter() {
        span.fold_digest(word);
    }
    if let Some(sound) = &batch.sound_output {
        word(0x534e_4442);
        sound.fold_digest(word);
    }
    hash.finish()
}
fn fold_u64(word: &mut dyn FnMut(u32), value: u64) {
    word(value as u32);
    word((value >> 32) as u32);
}
fn fold_hash(word: &mut dyn FnMut(u32), value: [u8; 32]) {
    for bytes in value.chunks_exact(4) {
        word(u32::from_le_bytes(
            bytes.try_into().expect("four hash bytes"),
        ));
    }
}
fn invalid(detail: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}

#[cfg(test)]
#[path = "../tests/unit/bgm_output/tests.rs"]
pub(crate) mod tests;
