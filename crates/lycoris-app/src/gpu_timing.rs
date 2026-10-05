//! Optional asynchronous GPU timestamps for bounded live attribution.
//!
//! No GPU wait, extra submission, scene change, or quality ablation. Results
//! arrive during the application's ordinary nonblocking device polls. Encoder
//! timestamps follow the backend's command-order guarantees; they do not time
//! CPU encoding, surface acquisition, present API wall time, or scanout.
use egui_wgpu::wgpu;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU8, AtomicU64, Ordering},
};

const SLOT_COUNT: usize = 8;
const QUERY_BYTES: u64 = 16;

fn requested() -> bool {
    static REQUESTED: OnceLock<bool> = OnceLock::new();
    *REQUESTED.get_or_init(|| std::env::var_os("LYCORIS_GPU_TIMING").is_some_and(|v| v == "1"))
}

fn features() -> wgpu::Features {
    wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
}

pub(crate) fn configure(setup: &mut egui_wgpu::WgpuSetupCreateNew) {
    if !requested() {
        return;
    }
    let ordinary = Arc::clone(&setup.device_descriptor);
    setup.device_descriptor = Arc::new(move |adapter| {
        let mut descriptor = ordinary(adapter);
        if adapter.features().contains(features()) {
            descriptor.required_features |= features();
            eprintln!(
                "GPU timing: asynchronous encoder timestamps requested; ordinary scene and present settings retained"
            );
        } else {
            eprintln!("GPU timing unavailable: selected adapter lacks encoder timestamp queries");
        }
        descriptor
    });
}

struct Slot {
    query: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    readback: wgpu::Buffer,
    ready: Arc<AtomicU8>,
    pending: Option<Pending>,
}

#[derive(Clone, Copy)]
struct Pending {
    serial: u64,
    scope: &'static str,
    tick: Option<u64>,
    dimensions: [u32; 3],
    period_ns: f64,
}

#[derive(Default)]
pub(crate) struct GpuTiming {
    checked: bool,
    slots: Vec<Slot>,
    completed: u64,
    skipped_busy: u64,
    failures: u64,
}

impl GpuTiming {
    /// Begin in the existing command encoder. A busy ring drops only this
    /// diagnostic sample; it never waits or drops a renderer command.
    pub(crate) fn begin(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scope: &'static str,
        tick: Option<u64>,
        dimensions: [u32; 3],
    ) -> Option<usize> {
        if !requested() {
            return None;
        }
        if !self.checked {
            self.checked = true;
            if device.features().contains(features()) {
                for _ in 0..SLOT_COUNT {
                    self.slots.push(Slot {
                        query: device.create_query_set(&wgpu::QuerySetDescriptor {
                            label: Some("live timing timestamps"),
                            ty: wgpu::QueryType::Timestamp,
                            count: 2,
                        }),
                        resolved: device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("live timing query resolve"),
                            size: QUERY_BYTES,
                            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                            mapped_at_creation: false,
                        }),
                        readback: device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("live timing asynchronous readback"),
                            size: QUERY_BYTES,
                            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                            mapped_at_creation: false,
                        }),
                        ready: Arc::new(AtomicU8::new(0)),
                        pending: None,
                    });
                }
            }
        }
        self.collect();
        if self.slots.is_empty() {
            return None;
        }
        let Some(index) = self.slots.iter().position(|slot| slot.pending.is_none()) else {
            self.skipped_busy = self.skipped_busy.saturating_add(1);
            return None;
        };
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let slot = &mut self.slots[index];
        slot.ready.store(0, Ordering::Relaxed);
        slot.pending = Some(Pending {
            serial,
            scope,
            tick,
            dimensions,
            period_ns: f64::from(queue.get_timestamp_period()),
        });
        encoder.write_timestamp(&slot.query, 0);
        crate::metrics::cadence_probe::record(
            "gpu_scope_begin",
            &format!(
                "{scope},{serial},{},{},{},{}",
                tick.map_or(-1i128, i128::from),
                dimensions[0],
                dimensions[1],
                dimensions[2]
            ),
        );
        Some(index)
    }

    /// End and copy sixteen diagnostic bytes within the existing submission.
    /// Mapping is deferred until submission; callback work is one atomic store.
    pub(crate) fn end(&mut self, encoder: &mut wgpu::CommandEncoder, index: Option<usize>) {
        let Some(slot) = index.and_then(|index| self.slots.get(index)) else {
            return;
        };
        encoder.write_timestamp(&slot.query, 1);
        encoder.resolve_query_set(&slot.query, 0..2, &slot.resolved, 0);
        encoder.copy_buffer_to_buffer(&slot.resolved, 0, &slot.readback, 0, QUERY_BYTES);
        let ready = Arc::clone(&slot.ready);
        encoder.map_buffer_on_submit(&slot.readback, wgpu::MapMode::Read, .., move |result| {
            ready.store(if result.is_ok() { 1 } else { 2 }, Ordering::Release);
        });
    }

    /// Read only callbacks which have already completed; no device poll/wait.
    fn collect(&mut self) {
        for slot in &mut self.slots {
            let Some(pending) = slot.pending else {
                continue;
            };
            let ready = slot.ready.load(Ordering::Acquire);
            if ready == 0 {
                continue;
            }
            let elapsed = if ready == 1 {
                slot.readback
                    .slice(..)
                    .get_mapped_range()
                    .ok()
                    .and_then(|bytes| {
                        let begin = u64::from_le_bytes(bytes[0..8].try_into().ok()?);
                        let end = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
                        end.checked_sub(begin)
                    })
            } else {
                None
            };
            // The mapped view was dropped before unmapping/reusing this slot.
            slot.readback.unmap();
            slot.pending = None;
            match elapsed {
                Some(ticks) => {
                    self.completed = self.completed.saturating_add(1);
                    let milliseconds = ticks as f64 * pending.period_ns / 1_000_000.0;
                    crate::metrics::cadence_probe::record(
                        "gpu_scope",
                        &format!(
                            "{},{},{},{milliseconds:.6},{},{},{},{:.6}",
                            pending.scope,
                            pending.serial,
                            pending.tick.map_or(-1i128, i128::from),
                            pending.dimensions[0],
                            pending.dimensions[1],
                            pending.dimensions[2],
                            pending.period_ns
                        ),
                    );
                }
                None => {
                    self.failures = self.failures.saturating_add(1);
                    crate::metrics::cadence_probe::record(
                        "gpu_scope_failed",
                        &format!("{},{}", pending.scope, pending.serial),
                    );
                }
            }
        }
    }
}

impl Drop for GpuTiming {
    fn drop(&mut self) {
        self.collect();
        if !self.slots.is_empty() {
            eprintln!(
                "GPU timing ring retired: completed={} busy_skips={} failed={} pending={}",
                self.completed,
                self.skipped_busy,
                self.failures,
                self.slots
                    .iter()
                    .filter(|slot| slot.pending.is_some())
                    .count()
            );
        }
    }
}
