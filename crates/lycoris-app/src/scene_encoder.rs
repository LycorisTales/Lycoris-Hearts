//! CPU finish workers for the scene encoder. GPU commands keep source order
//! at submission.
//!
//! wgpu encodes the recorded passes into backend commands at `finish`, which
//! is slow for a heavy picture on the main thread. A scene is split between
//! passes into segments: at colour group boundaries, sized from the previous
//! scene of its scope in the same view, and at the caller's pass boundaries.
//! A segment holds between the smallest size and twice it, whatever the
//! previous scene's size; over the last quarter of the segment cap each
//! segment doubles, so a scene much heavier than the last leaves little to
//! the calling thread. Workers finish each closed segment while recording
//! goes on, and the calling thread finishes the last. Captured pictures are
//! identical.
//! `LYCORIS_PARALLEL_SCENE_FINISH=0` finishes every scene on the calling
//! thread. `LYCORIS_SCENE_FINISH_SEGMENTS=<n>` sets the segments for a scene
//! as large as the previous one (a scene takes at most four times that, and
//! never more than 32),
//! `LYCORIS_SCENE_FINISH_GROUPS=<n>` the smallest segment, and
//! `LYCORIS_SCENE_FINISH_PASS_BOUNDARIES=0` turns off the pass-boundary
//! splits.
use egui_wgpu::wgpu;
use std::{
    cell::Cell,
    io,
    ops::{Deref, DerefMut},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

const MAX_WORKERS: usize = 4;
const RESERVED_THREADS: usize = 3;
/// Segments per scene at most, and the finish queue's depth.
const MAX_CHUNKS: usize = 32;
/// Segments for a scene as large as the previous one of its scope.
const TARGET_CHUNKS: usize = 8;
const MIN_GROUPS_PER_CHUNK: usize = 8;

/// Ordinary callers retain a single encoder. The chunked scene encoder
/// rotates only between passes: here, before a colour group's snapshot
/// capture and draw, or at [`OrderedSceneEncoder::pass_boundary`].
pub(crate) trait ColourEncoder {
    fn raw(&mut self) -> &mut wgpu::CommandEncoder;
    fn before_colour_group(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ColourEncoder for wgpu::CommandEncoder {
    fn raw(&mut self) -> &mut wgpu::CommandEncoder {
        self
    }
}

struct Job {
    sequence: usize,
    device: wgpu::Device,
    encoder: wgpu::CommandEncoder,
    reply: mpsc::Sender<Finished>,
}

struct Finished {
    sequence: usize,
    result: io::Result<wgpu::CommandBuffer>,
    elapsed: Duration,
}

struct FinishPool {
    jobs: mpsc::SyncSender<Job>,
    workers: usize,
}

impl FinishPool {
    fn new(workers: usize) -> io::Result<Self> {
        let (jobs, receive) = mpsc::sync_channel::<Job>(MAX_CHUNKS);
        let receive = Arc::new(Mutex::new(receive));
        let mut threads = Vec::with_capacity(workers);
        for index in 0..workers {
            let receive = Arc::clone(&receive);
            match thread::Builder::new()
                .name(format!("scene-finish-{index}"))
                .spawn(move || worker(&receive))
            {
                Ok(handle) => threads.push(handle),
                Err(error) => {
                    // No jobs exist yet. Disconnect wakes all successfully
                    // started workers; do not leak a partial pool on failure.
                    drop(jobs);
                    for handle in threads {
                        let _ = handle.join();
                    }
                    return Err(error);
                }
            }
        }
        // One process-lifetime pool. Idle workers retain only the receiver,
        // never a device or a prior picture's prepared resources.
        Ok(Self { jobs, workers })
    }
}

fn worker(receive: &Mutex<mpsc::Receiver<Job>>) {
    loop {
        let job = match receive.lock() {
            Ok(receive) => receive.recv(),
            Err(_) => return,
        };
        let Ok(job) = job else { return };
        let started = Instant::now();
        let result = run_caught(|| finish_checked(job.device, job.encoder));
        let _ = job.reply.send(Finished {
            sequence: job.sequence,
            result,
            elapsed: started.elapsed(),
        });
    }
}

fn run_caught<T>(finish: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    catch_unwind(AssertUnwindSafe(finish)).unwrap_or_else(|payload| {
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or("non-string panic");
        Err(io::Error::other(format!(
            "scene encoder finish panicked: {message}"
        )))
    })
}

fn finish_checked(
    device: wgpu::Device,
    encoder: wgpu::CommandEncoder,
) -> io::Result<wgpu::CommandBuffer> {
    // wgpu30 scopes are thread-local. Capture every finish error on this
    // thread and propagate it before any command buffer in the segment is
    // submitted. Native pop_error_scope returns ready(scope.error), requiring
    // neither a device poll nor a GPU wait. RAII drops in reverse on panic.
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let command = encoder.finish();
    let errors = [
        pollster::block_on(validation.pop()),
        pollster::block_on(internal.pop()),
        pollster::block_on(memory.pop()),
    ];
    if let Some(error) = errors.into_iter().flatten().next() {
        return Err(io::Error::other(format!("scene encoder finish: {error}")));
    }
    Ok(command)
}

fn available_threads() -> usize {
    thread::available_parallelism().map_or(1, usize::from)
}

fn pool() -> io::Result<&'static FinishPool> {
    static POOL: OnceLock<Result<FinishPool, String>> = OnceLock::new();
    POOL.get_or_init(|| {
        FinishPool::new(
            available_threads()
                .saturating_sub(RESERVED_THREADS)
                .clamp(1, MAX_WORKERS),
        )
        .map_err(|error| error.to_string())
    })
    .as_ref()
    .map_err(|error| io::Error::other(error.clone()))
}

/// The split settings, read once.
#[derive(Clone, Copy)]
struct Tuning {
    target: usize,
    minimum: usize,
    pass_boundaries: bool,
}

fn tuning() -> Tuning {
    static TUNING: OnceLock<Tuning> = OnceLock::new();
    *TUNING.get_or_init(|| {
        let count = |name: &str, default: usize| {
            std::env::var(name)
                .ok()
                .and_then(|value| value.parse::<usize>().ok())
                .filter(|&value| value > 0)
                .unwrap_or(default)
        };
        Tuning {
            target: count("LYCORIS_SCENE_FINISH_SEGMENTS", TARGET_CHUNKS).min(MAX_CHUNKS),
            minimum: count("LYCORIS_SCENE_FINISH_GROUPS", MIN_GROUPS_PER_CHUNK),
            pass_boundaries: std::env::var_os("LYCORIS_SCENE_FINISH_PASS_BOUNDARIES")
                .is_none_or(|value| value != "0"),
        }
    })
}

/// How one scene splits into segments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Split {
    groups_per_chunk: usize,
    max_segments: usize,
    pass_boundaries: bool,
}

impl Split {
    fn sized(previous: usize, tuning: Tuning) -> Self {
        Self {
            groups_per_chunk: groups_per_chunk(previous, tuning.target, tuning.minimum),
            max_segments: max_segments(tuning.target),
            pass_boundaries: tuning.pass_boundaries,
        }
    }
}

/// Groups per segment, so a scene of `previous` groups makes `target`
/// segments, kept between `minimum` and twice it: a heavy previous scene
/// cannot leave a light one in a few long segments.
fn groups_per_chunk(previous: usize, target: usize, minimum: usize) -> usize {
    let minimum = minimum.max(1);
    previous
        .div_ceil(target.max(1))
        .clamp(minimum, minimum.saturating_mul(2))
}

/// Room for a scene of up to four times the previous one's segments.
fn max_segments(target: usize) -> usize {
    target.saturating_mul(4).clamp(2, MAX_CHUNKS)
}

/// The segment from which each segment doubles: the last quarter of the cap.
fn growth_from(max_segments: usize) -> usize {
    max_segments - max_segments / 4
}

/// Groups in segment `submitted`: `base`, doubling for each segment from
/// [`growth_from`] on.
fn segment_groups(base: usize, submitted: usize, max_segments: usize) -> usize {
    let steps = submitted
        .saturating_add(1)
        .saturating_sub(growth_from(max_segments));
    let factor = u32::try_from(steps)
        .ok()
        .and_then(|steps| 1usize.checked_shl(steps))
        .unwrap_or(usize::MAX);
    base.saturating_mul(factor)
}

/// Whether the next colour group opens a new segment.
fn rotates(groups: usize, groups_per_chunk: usize, submitted: usize, max_segments: usize) -> bool {
    groups >= segment_groups(groups_per_chunk, submitted, max_segments)
        && submitted + 1 < max_segments
}

/// Whether a pass boundary closes the open segment: only one that holds
/// colour groups.
fn closes_at_pass(groups: usize, submitted: usize, max_segments: usize) -> bool {
    groups > 0 && submitted + 1 < max_segments
}

/// Colour groups in a view's last finished scene of each scope.
#[derive(Default)]
pub(crate) struct FinishHistory {
    main: Cell<usize>,
    portrait: Cell<usize>,
    after_depth_of_field: Cell<usize>,
}

impl FinishHistory {
    fn slot(&self, scope: &str) -> Option<&Cell<usize>> {
        match scope {
            "scene_main" => Some(&self.main),
            "scene_portrait" => Some(&self.portrait),
            "scene_after_depth_of_field" => Some(&self.after_depth_of_field),
            _ => None,
        }
    }
}

fn environment_pool() -> Option<&'static FinishPool> {
    static SELECTED: OnceLock<Option<&'static FinishPool>> = OnceLock::new();
    *SELECTED.get_or_init(|| {
        let enabled = |name| std::env::var_os(name).is_some_and(|value| value == "1");
        if std::env::var_os("LYCORIS_PARALLEL_SCENE_FINISH").is_some_and(|value| value == "0") {
            return None;
        }
        // These are deliberate scope limits, not assertions that ordered
        // cross-buffer timestamps cannot be supported.
        let reason = if enabled("LYCORIS_GPU_TIMING") {
            Some("GPU timestamp diagnostic uses the original single encoder")
        } else if crate::dof_pass::coalesce_submit_by_environment() {
            Some("DoF coalescing retains its original single-buffer API")
        } else if available_threads() <= RESERVED_THREADS {
            Some("available CPU capacity is reserved for main/engine/audio")
        } else {
            None
        };
        if let Some(reason) = reason {
            eprintln!("SCENEFINISH active=0 reason={reason}");
            return None;
        }
        match pool() {
            Ok(pool) => {
                let tuning = tuning();
                let segments = max_segments(tuning.target);
                eprintln!(
                    "SCENEFINISH active=1 workers={} max_segments={} growth_from={} target_segments={} min_groups_per_segment={} max_groups_per_segment={} pass_boundaries={}",
                    pool.workers,
                    segments,
                    growth_from(segments),
                    tuning.target,
                    tuning.minimum.max(1),
                    tuning.minimum.max(1).saturating_mul(2),
                    u8::from(tuning.pass_boundaries)
                );
                Some(pool)
            }
            Err(error) => {
                eprintln!("SCENEFINISH active=0 pool_initialization_error={error}");
                None
            }
        }
    })
}

/// One original submission segment. Preparation remains on the calling
/// thread; only closed encoders move to workers. Drop drains CPU work, so no
/// next-picture resource writes race a discarded or failed segment's finish.
pub(crate) struct OrderedSceneEncoder {
    device: wgpu::Device,
    current: Option<wgpu::CommandEncoder>,
    pool: Option<&'static FinishPool>,
    reply: Option<mpsc::Sender<Finished>>,
    receive: mpsc::Receiver<Finished>,
    pending: usize,
    submitted: usize,
    groups: usize,
    total_groups: usize,
    split: Split,
    scope: &'static str,
}

fn create_encoder(device: &wgpu::Device, scope: &'static str) -> wgpu::CommandEncoder {
    let label = match scope {
        "scene_main" => None,
        "scene_portrait" => Some("portrait after world depth of field"),
        other => Some(other),
    };
    device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label })
}

impl OrderedSceneEncoder {
    pub(crate) fn new(device: &wgpu::Device, scope: &'static str, history: &FinishHistory) -> Self {
        let previous = history.slot(scope).map_or(0, Cell::get);
        Self::with_pool(
            device,
            scope,
            environment_pool(),
            Split::sized(previous, tuning()),
        )
    }

    fn with_pool(
        device: &wgpu::Device,
        scope: &'static str,
        pool: Option<&'static FinishPool>,
        split: Split,
    ) -> Self {
        let (reply, receive) = mpsc::channel();
        Self {
            device: device.clone(),
            current: Some(create_encoder(device, scope)),
            pool,
            reply: Some(reply),
            receive,
            pending: 0,
            submitted: 0,
            groups: 0,
            total_groups: 0,
            split,
            scope,
        }
    }

    fn enqueue_current(&mut self) -> io::Result<()> {
        let pool = self
            .pool
            .ok_or_else(|| io::Error::other("scene finish pool absent"))?;
        let reply = self
            .reply
            .as_ref()
            .ok_or_else(|| io::Error::other("scene reply sender absent"))?
            .clone();
        let encoder = self
            .current
            .take()
            .ok_or_else(|| io::Error::other("scene encoder absent"))?;
        pool.jobs
            .send(Job {
                sequence: self.submitted,
                device: self.device.clone(),
                encoder,
                reply,
            })
            .map_err(|_| io::Error::other("scene finish workers disconnected"))?;
        self.submitted += 1;
        self.pending += 1;
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.enqueue_current()?;
        self.current = Some(create_encoder(&self.device, self.scope));
        self.groups = 0;
        Ok(())
    }

    /// Closes the open segment between two passes, so the workers finish it
    /// while recording goes on.
    pub(crate) fn pass_boundary(&mut self) -> io::Result<()> {
        if self.pool.is_some()
            && self.split.pass_boundaries
            && closes_at_pass(self.groups, self.submitted, self.split.max_segments)
        {
            self.rotate()?;
        }
        Ok(())
    }

    pub(crate) fn finish(
        mut self,
        history: &FinishHistory,
    ) -> io::Result<Vec<wgpu::CommandBuffer>> {
        if let Some(groups) = history.slot(self.scope) {
            groups.set(self.total_groups);
        }
        let started = Instant::now();
        let encoder = self
            .current
            .take()
            .ok_or_else(|| io::Error::other("scene encoder absent"))?;
        if self.pool.is_none() || self.submitted == 0 {
            // A scene that never split keeps ordinary in-thread finish,
            // including its original error-scope behavior.
            let command = encoder.finish();
            let elapsed = started.elapsed();
            self.report(1, Duration::ZERO, Duration::ZERO, elapsed, elapsed);
            return Ok(vec![command]);
        }
        // Only accepted jobs now own senders. A dead worker/disconnection can
        // terminate recv instead of waiting on our own otherwise-live sender.
        self.reply.take();
        // The last segment finishes here while the workers finish the rest.
        let last = finish_checked(self.device.clone(), encoder);
        let mut ordered = OrderedResults::new(self.submitted + 1);
        ordered.insert(self.submitted, last);
        let inline = started.elapsed();
        let mut total = Duration::ZERO;
        let mut longest = Duration::ZERO;
        while self.pending != 0 {
            match self.receive.recv() {
                Ok(done) => {
                    self.pending -= 1;
                    total += done.elapsed;
                    longest = longest.max(done.elapsed);
                    ordered.insert(done.sequence, done.result);
                }
                Err(_) => {
                    self.pending = 0;
                    return Err(io::Error::other("scene finish result channel disconnected"));
                }
            }
        }
        let commands = ordered.complete()?;
        self.report(commands.len(), total, longest, inline, started.elapsed());
        Ok(commands)
    }

    /// One `scene_finish` cadence row per finished scene.
    fn report(
        &self,
        segments: usize,
        workers_total: Duration,
        workers_longest: Duration,
        inline: Duration,
        elapsed: Duration,
    ) {
        if !crate::metrics::cadence_probe::enabled() {
            return;
        }
        let ms = |duration: Duration| duration.as_secs_f64() * 1000.0;
        crate::metrics::cadence_probe::record(
            "scene_finish",
            &format!(
                "{},{},{},{},{},{:.6},{:.6},{:.6},{:.6}",
                self.scope,
                segments,
                self.pool.map_or(0, |pool| pool.workers),
                self.total_groups,
                self.split.groups_per_chunk,
                ms(workers_total),
                ms(workers_longest),
                ms(inline),
                ms(elapsed)
            ),
        );
    }
}

impl ColourEncoder for OrderedSceneEncoder {
    fn raw(&mut self) -> &mut wgpu::CommandEncoder {
        self
    }

    fn before_colour_group(&mut self) -> io::Result<()> {
        if self.pool.is_some()
            && rotates(
                self.groups,
                self.split.groups_per_chunk,
                self.submitted,
                self.split.max_segments,
            )
        {
            self.rotate()?;
        }
        self.groups = self.groups.saturating_add(1);
        self.total_groups = self.total_groups.saturating_add(1);
        Ok(())
    }
}

impl Deref for OrderedSceneEncoder {
    type Target = wgpu::CommandEncoder;
    fn deref(&self) -> &Self::Target {
        match &self.current {
            Some(encoder) => encoder,
            None => {
                unreachable!("an encoder is only absent while consumed or propagating an error")
            }
        }
    }
}

impl DerefMut for OrderedSceneEncoder {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match &mut self.current {
            Some(encoder) => encoder,
            None => {
                unreachable!("an encoder is only absent while consumed or propagating an error")
            }
        }
    }
}

impl Drop for OrderedSceneEncoder {
    fn drop(&mut self) {
        self.reply.take();
        while self.pending != 0 {
            match self.receive.recv() {
                Ok(done) => {
                    self.pending -= 1;
                    if let Err(error) = done.result {
                        eprintln!("SCENEFINISH discarded_segment_error={error}");
                    }
                }
                Err(_) => break,
            }
        }
    }
}

/// The coalesced DoF API remains unchanged and disables chunking above.
pub(crate) fn single(mut commands: Vec<wgpu::CommandBuffer>) -> io::Result<wgpu::CommandBuffer> {
    if commands.len() != 1 {
        return Err(io::Error::other(
            "coalesced DoF requires the serial scene encoder",
        ));
    }
    commands
        .pop()
        .ok_or_else(|| io::Error::other("scene command buffer absent"))
}

struct OrderedResults<T> {
    slots: Vec<Option<T>>,
    error: Option<io::Error>,
}

impl<T> OrderedResults<T> {
    fn new(count: usize) -> Self {
        Self {
            slots: std::iter::repeat_with(|| None).take(count).collect(),
            error: None,
        }
    }

    fn insert(&mut self, sequence: usize, value: io::Result<T>) {
        let result = match self.slots.get_mut(sequence) {
            Some(slot) if slot.is_none() => value.map(|value| *slot = Some(value)),
            _ => Err(io::Error::other(
                "invalid or repeated scene finish sequence",
            )),
        };
        if let Err(error) = result {
            self.error.get_or_insert(error);
        }
    }

    fn complete(self) -> io::Result<Vec<T>> {
        if let Some(error) = self.error {
            return Err(error);
        }
        self.slots
            .into_iter()
            .map(|slot| slot.ok_or_else(|| io::Error::other("missing scene finish result")))
            .collect()
    }
}

#[cfg(test)]
#[path = "../tests/unit/scene_encoder/tests.rs"]
mod tests;
