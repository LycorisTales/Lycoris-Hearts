use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
};

pub type StereoFrame = [i16; 2];
/// Bound transition cleanup independently of the queue's configured capacity.
pub const MAX_STALE_FRAMES_PER_RENDER: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Generation(u64);

impl Generation {
    /// Nonzero identifier. Identity remains scoped to this transport channel.
    pub fn value(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidCapacity,
    StaleGeneration,
    Full { requested: usize, available: usize },
    GenerationExhausted,
    Finished,
}

struct Slot {
    samples: AtomicU32,
    generation: AtomicU64,
    end: AtomicBool,
}

struct Shared {
    slots: Box<[Slot]>,
    head: AtomicUsize,
    tail: AtomicUsize,
    // A paused device may still have one render in flight. Only the reader
    // or a paused re-prime may advance tail, never both.
    reading: AtomicBool,
    passed_ends: AtomicUsize,
    generation: AtomicU64,
    /// Ring index of the first slot the producer wrote for `first_generation`.
    /// Every earlier slot belongs to an older generation, so the consumer can
    /// pass them all at once after an in-place invalidation.
    first_head: AtomicUsize,
    first_generation: AtomicU64,
    /// End markers written in total, and before `first_head`: a skip passes
    /// the difference without counting it as discarded PCM.
    ends: AtomicUsize,
    first_ends: AtomicUsize,
}

/// The producer, its finished generation, and the generation it last opened.
pub struct Producer(Arc<Shared>, Option<Generation>, Option<Generation>);
/// The consumer and its completed generation.
pub struct Consumer(Arc<Shared>, Option<Generation>);
pub struct Control(Arc<Shared>);

pub(crate) struct GenerationObserver(Arc<Shared>);
impl GenerationObserver {
    pub(crate) fn current(&self) -> Generation {
        Generation(self.0.generation.load(Ordering::Acquire))
    }
}

/// Allocate once, before entering a device callback. Power-of-two capacity
/// preserves ring indexing when the monotonically wrapping cursors overflow.
pub fn channel(capacity: usize) -> Result<(Producer, Consumer, Control), Error> {
    if !capacity.is_power_of_two() || capacity > 1 << 20 {
        return Err(Error::InvalidCapacity);
    }
    let slots = (0..capacity)
        .map(|_| Slot {
            samples: AtomicU32::new(0),
            generation: AtomicU64::new(0),
            end: AtomicBool::new(false),
        })
        .collect();
    let shared = Arc::new(Shared {
        slots,
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
        reading: AtomicBool::new(false),
        passed_ends: AtomicUsize::new(0),
        generation: AtomicU64::new(1),
        first_head: AtomicUsize::new(0),
        first_generation: AtomicU64::new(0),
        ends: AtomicUsize::new(0),
        first_ends: AtomicUsize::new(0),
    });
    Ok((
        Producer(Arc::clone(&shared), None, None),
        Consumer(Arc::clone(&shared), None),
        Control(shared),
    ))
}

impl Control {
    pub fn generation(&self) -> Generation {
        Generation(self.0.generation.load(Ordering::Acquire))
    }

    /// Invalidate queued old-session PCM without blocking either endpoint.
    /// Only this non-cloneable owner can issue the next generation.
    pub fn invalidate(&mut self) -> Result<Generation, Error> {
        let next = self
            .generation()
            .0
            .checked_add(1)
            .ok_or(Error::GenerationExhausted)?;
        self.0.generation.store(next, Ordering::Release);
        Ok(Generation(next))
    }
}

impl Producer {
    /// Only for a paused stream. The exclusive producer borrow prevents a
    /// concurrent enqueue. If a callback is finishing, leave both cursors
    /// and the generation untouched and let the worker retry off callback.
    pub(crate) fn try_reprime(
        &mut self,
        control: &mut Control,
    ) -> Result<Option<Generation>, Error> {
        let shared = &self.0;
        if !Arc::ptr_eq(shared, &control.0) {
            return Err(Error::StaleGeneration);
        }
        if shared
            .reading
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Ok(None);
        }
        let result = control.invalidate();
        if result.is_ok() {
            shared
                .tail
                .store(shared.head.load(Ordering::Relaxed), Ordering::Release);
            shared
                .passed_ends
                .store(shared.ends.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        shared.reading.store(false, Ordering::Release);
        result.map(Some)
    }

    /// Frames this producer could enqueue right now.
    ///
    /// A lower bound: the consumer only ever frees more. It lets a converting
    /// worker decide *before* converting whether the result will fit, so the
    /// converter's own position never advances for PCM the queue would refuse.
    pub fn available(&self) -> usize {
        let shared = &self.0;
        let head = shared.head.load(Ordering::Relaxed);
        let tail = shared.tail.load(Ordering::Acquire);
        shared.slots.len() - head.wrapping_sub(tail)
    }

    /// All-or-nothing enqueue. On Full the worker retains and retries its PCM;
    /// it must never discard media to catch up with the device.
    pub fn try_push(
        &mut self,
        generation: Generation,
        frames: &[StereoFrame],
    ) -> Result<(), Error> {
        let shared = &self.0;
        if generation.0 != shared.generation.load(Ordering::Acquire) {
            return Err(Error::StaleGeneration);
        }
        if self.1 == Some(generation) {
            return Err(Error::Finished);
        }
        let head = shared.head.load(Ordering::Relaxed);
        let tail = shared.tail.load(Ordering::Acquire);
        let available = shared.slots.len() - head.wrapping_sub(tail);
        if frames.len() > available {
            return Err(Error::Full {
                requested: frames.len(),
                available,
            });
        }
        open_generation(shared, &mut self.2, generation, head);
        for (offset, frame) in frames.iter().enumerate() {
            let slot = &shared.slots[head.wrapping_add(offset) & (shared.slots.len() - 1)];
            let packed = u32::from(frame[0] as u16) | (u32::from(frame[1] as u16) << 16);
            slot.samples.store(packed, Ordering::Relaxed);
            slot.generation.store(generation.0, Ordering::Relaxed);
            slot.end.store(false, Ordering::Relaxed);
        }
        // An invalidation during the write is safe: old-generation slots will
        // be discarded by the consumer. No producer overwrites unread slots.
        shared
            .head
            .store(head.wrapping_add(frames.len()), Ordering::Release);
        Ok(())
    }

    /// Publish an ordered end marker. Full leaves the generation open so the
    /// caller can retry. Successful completion forbids further PCM or finish
    /// calls for this generation; invalidation permits a new stream.
    pub fn finish(&mut self, generation: Generation) -> Result<(), Error> {
        let shared = &self.0;
        if generation.0 != shared.generation.load(Ordering::Acquire) {
            return Err(Error::StaleGeneration);
        }
        if self.1 == Some(generation) {
            return Err(Error::Finished);
        }
        let head = shared.head.load(Ordering::Relaxed);
        let tail = shared.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) == shared.slots.len() {
            return Err(Error::Full {
                requested: 1,
                available: 0,
            });
        }
        open_generation(shared, &mut self.2, generation, head);
        let slot = &shared.slots[head & (shared.slots.len() - 1)];
        slot.generation.store(generation.0, Ordering::Relaxed);
        slot.end.store(true, Ordering::Relaxed);
        shared.ends.fetch_add(1, Ordering::Relaxed);
        shared.head.store(head.wrapping_add(1), Ordering::Release);
        self.1 = Some(generation);
        Ok(())
    }
}

/// Record where `generation`'s first slot goes, before that slot is
/// published. The release store orders the index before the tag.
fn open_generation(
    shared: &Shared,
    opened: &mut Option<Generation>,
    generation: Generation,
    head: usize,
) {
    if *opened != Some(generation) {
        shared.first_head.store(head, Ordering::Relaxed);
        shared
            .first_ends
            .store(shared.ends.load(Ordering::Relaxed), Ordering::Relaxed);
        shared
            .first_generation
            .store(generation.0, Ordering::Release);
        *opened = Some(generation);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderReport {
    pub generation: Generation,
    pub rendered_frames: usize,
    pub discarded_frames: usize,
    pub missing_frames: usize,
    pub completed: bool,
    pub completion_silence_frames: usize,
}

/// One non-blocking claim covers every scratch chunk of a device callback.
pub(crate) struct RenderGuard<'a> {
    consumer: &'a mut Consumer,
}

impl Drop for RenderGuard<'_> {
    fn drop(&mut self) {
        self.consumer.0.reading.store(false, Ordering::Release);
    }
}

impl RenderGuard<'_> {
    pub(crate) fn render(&mut self, output: &mut [StereoFrame]) -> RenderReport {
        let generation = Generation(self.consumer.0.generation.load(Ordering::Acquire));
        self.consumer.render_generation(output, generation)
    }
}

impl Consumer {
    pub(crate) fn try_render(&mut self) -> Option<RenderGuard<'_>> {
        self.0
            .reading
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()?;
        Some(RenderGuard { consumer: self })
    }

    pub(crate) fn generation_observer(&self) -> GenerationObserver {
        GenerationObserver(Arc::clone(&self.0))
    }
    /// Fill caller-owned storage. No allocation, locks, file I/O or logging.
    /// The head snapshot bounds stale draining even if the producer keeps
    /// writing. Missing data becomes explicit silence and must fail uninterrupted
    /// playback acceptance; it does not advance the logical media clock.
    /// A queued end marker immediately beyond a full output buffer is consumed
    /// on the next nonempty render. Post-completion silence is not an underrun.
    pub fn render(&mut self, output: &mut [StereoFrame]) -> RenderReport {
        if let Some(mut guard) = self.try_render() {
            return guard.render(output);
        }
        output.fill([0; 2]);
        RenderReport {
            generation: Generation(self.0.generation.load(Ordering::Acquire)),
            rendered_frames: 0,
            discarded_frames: 0,
            missing_frames: output.len(),
            completed: false,
            completion_silence_frames: 0,
        }
    }

    fn render_generation(
        &mut self,
        output: &mut [StereoFrame],
        generation: Generation,
    ) -> RenderReport {
        let shared = &self.0;
        let head = shared.head.load(Ordering::Acquire);
        let mut tail = shared.tail.load(Ordering::Relaxed);
        let mut passed_ends = shared.passed_ends.load(Ordering::Relaxed);
        let mut report = RenderReport {
            generation,
            rendered_frames: 0,
            discarded_frames: 0,
            missing_frames: output.len(),
            completed: self.1 == Some(generation),
            completion_silence_frames: 0,
        };
        let mut stale_slots = 0;
        while tail != head && report.rendered_frames < output.len() && !report.completed {
            let slot = &shared.slots[tail & (shared.slots.len() - 1)];
            let slot_generation = slot.generation.load(Ordering::Relaxed);
            if slot_generation > generation.0 {
                // Invalidation/new enqueue may race the generation/head loads.
                // Preserve newer PCM for the next call, never discard it.
                break;
            }
            if slot_generation == generation.0 {
                if slot.end.load(Ordering::Relaxed) {
                    passed_ends = passed_ends.wrapping_add(1);
                    self.1 = Some(generation);
                    report.completed = true;
                    tail = tail.wrapping_add(1);
                    break;
                }
                let packed = slot.samples.load(Ordering::Relaxed);
                output[report.rendered_frames] =
                    [packed as u16 as i16, (packed >> 16) as u16 as i16];
                report.rendered_frames += 1;
            } else {
                // Every slot before this generation's first one is older:
                // pass them at once, so an in-place invalidation costs no
                // silence. A first index read for a newer generation only
                // passes slots that generation has already made stale.
                if shared.first_generation.load(Ordering::Acquire) == generation.0 {
                    let first = shared.first_head.load(Ordering::Relaxed);
                    let skip = first.wrapping_sub(tail);
                    if skip != 0 && skip <= head.wrapping_sub(tail) {
                        let ends = shared.first_ends.load(Ordering::Relaxed);
                        report.discarded_frames +=
                            skip.saturating_sub(ends.wrapping_sub(passed_ends));
                        passed_ends = ends;
                        tail = first;
                        continue;
                    }
                }
                if stale_slots == MAX_STALE_FRAMES_PER_RENDER {
                    break;
                }
                stale_slots += 1;
                if slot.end.load(Ordering::Relaxed) {
                    passed_ends = passed_ends.wrapping_add(1);
                } else {
                    report.discarded_frames += 1;
                }
            }
            tail = tail.wrapping_add(1);
        }
        shared.passed_ends.store(passed_ends, Ordering::Relaxed);
        shared.tail.store(tail, Ordering::Release);
        output[report.rendered_frames..].fill([0; 2]);
        report.missing_frames -= report.rendered_frames;
        if report.completed {
            report.completion_silence_frames = report.missing_frames;
            report.missing_frames = 0;
        }
        report
    }
}

#[cfg(test)]
#[path = "../tests/unit/transport/tests.rs"]
mod tests;
