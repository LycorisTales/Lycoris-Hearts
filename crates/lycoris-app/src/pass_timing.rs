//! GPU time per render and compute pass, for finding what a higher
//! resolution costs on a phone (`LYCORIS_GPU_PASS_TIMING=1`).
//!
//! Every pass writes timestamps at its start and end (`timestamp_writes`,
//! which Apple GPUs support where in-encoder timestamps are not) and reads
//! them back after submission, so no frame waits.
//!
//! Every two seconds the log gets one `GPU passes` line: picture size and
//! samples, frames shown and, per pass label, GPU milliseconds per shown frame
//! and passes per frame, largest first. A tile GPU overlaps passes, so the
//! parts can add up to more than a frame. Copies are not timed. On Apple
//! platforms the line also gives the memory the Metal device has allocated
//! and the process's footprint, before the pass labels.
use egui_wgpu::wgpu;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    ops::{Deref, DerefMut},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

/// Passes in flight at most; a pass past this is begun untimed. They share
/// one query set: Metal makes a counter buffer per set.
const SLOTS: u32 = 1024;
const QUERY_BYTES: u64 = 16;
/// Where each slot's pair resolves to (resolve offsets are 256-aligned).
const RESOLVE_STRIDE: u64 = wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT;
const WINDOW: Duration = Duration::from_secs(2);
/// Labels named per line; the rest are summed as "other".
const NAMED: usize = 14;

fn requested() -> bool {
    static REQUESTED: OnceLock<bool> = OnceLock::new();
    *REQUESTED.get_or_init(|| std::env::var_os("LYCORIS_GPU_PASS_TIMING").is_some_and(|v| v == "1"))
}

/// Ask for timestamp queries when the timing is requested and offered.
pub(crate) fn configure(setup: &mut egui_wgpu::WgpuSetupCreateNew) {
    if !requested() {
        return;
    }
    let ordinary = Arc::clone(&setup.device_descriptor);
    setup.device_descriptor = Arc::new(move |adapter| {
        let mut descriptor = ordinary(adapter);
        if adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            descriptor.required_features |= wgpu::Features::TIMESTAMP_QUERY;
        } else {
            eprintln!("GPU pass timing unavailable: the adapter has no timestamp queries");
        }
        descriptor
    });
}

static LEDGER: OnceLock<Mutex<Ledger>> = OnceLock::new();

/// Start timing on the game's device; nothing unless requested and the
/// device has timestamp queries.
pub(crate) fn install(device: &wgpu::Device, queue: &wgpu::Queue) {
    if !requested() || !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
        return;
    }
    let period_ns = f64::from(queue.get_timestamp_period());
    if LEDGER
        .set(Mutex::new(Ledger {
            device: device.clone(),
            period_ns,
            query: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("pass timing timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: SLOTS * 2,
            }),
            resolved: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pass timing resolve"),
                size: u64::from(SLOTS) * RESOLVE_STRIDE,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            slots: Vec::new(),
            free: Vec::new(),
            pending: Vec::new(),
            window: Window::new(),
        }))
        .is_ok()
    {
        eprintln!("GPU pass timing: on ({period_ns} ns per tick)");
    }
}

/// One shown frame; writes the summary line when the window is full.
pub(crate) fn frame_presented() {
    let Some(ledger) = LEDGER.get() else {
        return;
    };
    let Ok(mut ledger) = ledger.lock() else {
        return;
    };
    ledger.collect();
    ledger.window.frames += 1;
    if ledger.window.started.elapsed() >= WINDOW {
        let memory = memory_figures(&ledger.device);
        eprintln!("{}", ledger.window.line(&memory));
        ledger.window = Window::new();
    }
}

/// The Metal device's allocation and the process footprint for the summary
/// line, each led by `; `; a figure the system does not report is left out.
#[cfg(target_vendor = "apple")]
fn memory_figures(device: &wgpu::Device) -> String {
    let megabytes = |bytes: u64| bytes as f64 / 1e6;
    let mut text = String::new();
    if let Some(bytes) = lycoris_platform::memory::metal_allocated(device) {
        let _ = write!(text, "; Metal allocated {:.1} MB", megabytes(bytes));
    }
    if let Some(process) = lycoris_platform::memory::footprint() {
        let _ = write!(
            text,
            "; footprint {:.1} MB, {:.1} MB compressed",
            megabytes(process.footprint),
            megabytes(process.compressed)
        );
    }
    text
}

#[cfg(not(target_vendor = "apple"))]
fn memory_figures(_device: &wgpu::Device) -> String {
    String::new()
}

#[derive(Default)]
struct Total {
    passes: u64,
    milliseconds: f64,
    untimed: u64,
}

struct Window {
    started: Instant,
    frames: u64,
    skipped: u64,
    labels: BTreeMap<String, Total>,
}

impl Window {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            frames: 0,
            skipped: 0,
            labels: BTreeMap::new(),
        }
    }
    /// The summary line; `memory` goes after the GPU time, before the labels.
    fn line(&self, memory: &str) -> String {
        let seconds = self.started.elapsed().as_secs_f64();
        let frames = self.frames.max(1) as f64;
        let mut labels: Vec<_> = self.labels.iter().collect();
        labels.sort_by(|a, b| b.1.milliseconds.total_cmp(&a.1.milliseconds));
        let total: f64 = labels.iter().map(|(_, total)| total.milliseconds).sum();
        let picture = crate::geometry_view::CaptureTarget::picture();
        let mut line = format!(
            "GPU passes: picture {}x{} x{}; {} frames in {seconds:.1} s ({:.1} fps); GPU ms per frame {:.2}{memory}",
            picture.width,
            picture.height,
            picture.sample_count,
            self.frames,
            self.frames as f64 / seconds,
            total / frames
        );
        for (label, total) in labels.iter().take(NAMED) {
            let _ = write!(
                line,
                " | {label} {:.2} x{:.1}",
                total.milliseconds / frames,
                total.passes as f64 / frames
            );
            if total.untimed > 0 {
                let _ = write!(line, " ({} untimed)", total.untimed);
            }
        }
        if labels.len() > NAMED {
            let rest = &labels[NAMED..];
            let _ = write!(
                line,
                " | other ({} labels) {:.2} x{:.1}",
                rest.len(),
                rest.iter().map(|(_, t)| t.milliseconds).sum::<f64>() / frames,
                rest.iter().map(|(_, t)| t.passes).sum::<u64>() as f64 / frames
            );
        }
        if self.skipped > 0 {
            let _ = write!(
                line,
                " | {} passes untimed (all slots in flight)",
                self.skipped
            );
        }
        line
    }
}

struct Slot {
    readback: wgpu::Buffer,
    ready: Arc<AtomicU8>,
    label: String,
}

struct Ledger {
    device: wgpu::Device,
    period_ns: f64,
    query: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    slots: Vec<Slot>,
    free: Vec<usize>,
    pending: Vec<usize>,
    window: Window,
}

/// What a timed pass needs at its end, cloned so the end takes no lock.
struct Handles {
    query: wgpu::QuerySet,
    /// The slot's first query; the second is the next.
    first: u32,
    resolved: wgpu::Buffer,
    readback: wgpu::Buffer,
    ready: Arc<AtomicU8>,
}

impl Ledger {
    fn take(&mut self, label: &str) -> Option<Handles> {
        self.collect();
        let index = match self.free.pop() {
            Some(index) => index,
            None if self.slots.len() < SLOTS as usize => {
                let slot = Slot {
                    readback: self.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("pass timing readback"),
                        size: QUERY_BYTES,
                        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                        mapped_at_creation: false,
                    }),
                    ready: Arc::new(AtomicU8::new(0)),
                    label: String::new(),
                };
                self.slots.push(slot);
                self.slots.len() - 1
            }
            None => {
                self.window.skipped += 1;
                return None;
            }
        };
        let slot = &mut self.slots[index];
        slot.ready.store(0, Ordering::Relaxed);
        label.clone_into(&mut slot.label);
        self.pending.push(index);
        Some(Handles {
            query: self.query.clone(),
            first: index as u32 * 2,
            resolved: self.resolved.clone(),
            readback: slot.readback.clone(),
            ready: Arc::clone(&slot.ready),
        })
    }

    /// Read the passes whose values have arrived; no device poll or wait.
    fn collect(&mut self) {
        let mut index = 0;
        while index < self.pending.len() {
            let slot = &self.slots[self.pending[index]];
            let ready = slot.ready.load(Ordering::Acquire);
            if ready == 0 {
                index += 1;
                continue;
            }
            let elapsed = (ready == 1)
                .then(|| {
                    let bytes = slot.readback.slice(..).get_mapped_range().ok()?;
                    let begin = u64::from_le_bytes(bytes[0..8].try_into().ok()?);
                    let end = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
                    // A stage that did not run (a clear-only pass) can leave
                    // a value the counter marks as unavailable.
                    end.checked_sub(begin).filter(|&ticks| ticks < 1 << 40)
                })
                .flatten();
            if ready == 1 {
                slot.readback.unmap();
            }
            let total = self.window.labels.entry(slot.label.clone()).or_default();
            total.passes += 1;
            match elapsed {
                Some(ticks) => total.milliseconds += ticks as f64 * self.period_ns / 1e6,
                None => total.untimed += 1,
            }
            self.free.push(self.pending.swap_remove(index));
        }
    }
}

/// A render or compute pass that is timed when `LYCORIS_GPU_PASS_TIMING=1`;
/// it reads as the `wgpu` pass it wraps. The pass is held without its
/// lifetime (as egui's renderer needs); the encoder stays borrowed for it.
pub(crate) struct Timed<'e, P> {
    pass: Option<P>,
    encoder: &'e mut wgpu::CommandEncoder,
    end: Option<Handles>,
}

pub(crate) type TimedPass<'e> = Timed<'e, wgpu::RenderPass<'static>>;
pub(crate) type TimedComputePass<'e> = Timed<'e, wgpu::ComputePass<'static>>;

impl<P> Deref for Timed<'_, P> {
    type Target = P;
    fn deref(&self) -> &P {
        self.pass
            .as_ref()
            .expect("a timed pass ends only when dropped")
    }
}

impl<P> DerefMut for Timed<'_, P> {
    fn deref_mut(&mut self) -> &mut P {
        self.pass
            .as_mut()
            .expect("a timed pass ends only when dropped")
    }
}

impl<P> Drop for Timed<'_, P> {
    fn drop(&mut self) {
        // The pass ends first; its encoder takes the resolve after it.
        drop(self.pass.take());
        let Some(handles) = self.end.take() else {
            return;
        };
        let encoder = &mut *self.encoder;
        let first = handles.first;
        let offset = u64::from(first / 2) * RESOLVE_STRIDE;
        encoder.resolve_query_set(&handles.query, first..first + 2, &handles.resolved, offset);
        encoder.copy_buffer_to_buffer(&handles.resolved, offset, &handles.readback, 0, QUERY_BYTES);
        let ready = handles.ready;
        encoder.map_buffer_on_submit(&handles.readback, wgpu::MapMode::Read, .., move |result| {
            ready.store(if result.is_ok() { 1 } else { 2 }, Ordering::Release);
        });
    }
}

/// A free timing slot for a pass with this label, when the timing is on and
/// the caller set no timestamps of its own.
fn slot(label: Option<&str>, own_timestamps: bool) -> Option<Handles> {
    if own_timestamps {
        return None;
    }
    LEDGER
        .get()?
        .lock()
        .ok()?
        .take(label.unwrap_or("unlabelled pass"))
}

pub(crate) trait TimedPasses {
    /// `begin_render_pass`, timed when the timing is on.
    fn timed_render_pass<'e>(
        &'e mut self,
        descriptor: &wgpu::RenderPassDescriptor<'_>,
    ) -> TimedPass<'e>;
    /// `begin_compute_pass`, timed when the timing is on.
    fn timed_compute_pass<'e>(
        &'e mut self,
        descriptor: &wgpu::ComputePassDescriptor<'_>,
    ) -> TimedComputePass<'e>;
}

impl TimedPasses for wgpu::CommandEncoder {
    fn timed_render_pass<'e>(
        &'e mut self,
        descriptor: &wgpu::RenderPassDescriptor<'_>,
    ) -> TimedPass<'e> {
        let handles = slot(descriptor.label, descriptor.timestamp_writes.is_some());
        let pass = match &handles {
            None => self.begin_render_pass(descriptor).forget_lifetime(),
            Some(handles) => {
                let mut timed = descriptor.clone();
                timed.timestamp_writes = Some(wgpu::RenderPassTimestampWrites {
                    query_set: &handles.query,
                    beginning_of_pass_write_index: Some(handles.first),
                    end_of_pass_write_index: Some(handles.first + 1),
                });
                self.begin_render_pass(&timed).forget_lifetime()
            }
        };
        Timed {
            pass: Some(pass),
            encoder: self,
            end: handles,
        }
    }
    fn timed_compute_pass<'e>(
        &'e mut self,
        descriptor: &wgpu::ComputePassDescriptor<'_>,
    ) -> TimedComputePass<'e> {
        let handles = slot(descriptor.label, descriptor.timestamp_writes.is_some());
        let pass = match &handles {
            None => self.begin_compute_pass(descriptor).forget_lifetime(),
            Some(handles) => {
                let mut timed = descriptor.clone();
                timed.timestamp_writes = Some(wgpu::ComputePassTimestampWrites {
                    query_set: &handles.query,
                    beginning_of_pass_write_index: Some(handles.first),
                    end_of_pass_write_index: Some(handles.first + 1),
                });
                self.begin_compute_pass(&timed).forget_lifetime()
            }
        };
        Timed {
            pass: Some(pass),
            encoder: self,
            end: handles,
        }
    }
}
