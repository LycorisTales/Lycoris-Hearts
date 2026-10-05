//! Opt-in CPU finish workers. GPU commands retain source order at submission.
use egui_wgpu::wgpu;
use std::{
    io,
    ops::{Deref, DerefMut},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

const MAX_WORKERS: usize = 4;
const RESERVED_THREADS: usize = 3;
const MAX_CHUNKS: usize = 8;
const GROUPS_PER_CHUNK: usize = 128;

/// Ordinary callers retain a single encoder. Only a complete colour group
/// boundary may rotate the opt-in scene encoder, before its snapshot capture.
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
    // worker and propagate it before any command buffer in the segment is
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

fn environment_pool() -> Option<&'static FinishPool> {
    static SELECTED: OnceLock<Option<&'static FinishPool>> = OnceLock::new();
    *SELECTED.get_or_init(|| {
        let enabled = |name| std::env::var_os(name).is_some_and(|value| value == "1");
        if !enabled("LYCORIS_PARALLEL_SCENE_FINISH") {
            return None;
        }
        // These are deliberate scope limits of the first experiment, not
        // assertions that ordered cross-buffer timestamps cannot be supported.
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
            eprintln!("SCENEFINISH requested=1 active=0 reason={reason}");
            return None;
        }
        match pool() {
            Ok(pool) => {
                eprintln!(
                    "SCENEFINISH requested=1 active=1 workers={} max_chunks={MAX_CHUNKS} groups_per_chunk={GROUPS_PER_CHUNK}",
                    pool.workers
                );
                Some(pool)
            }
            Err(error) => {
                eprintln!("SCENEFINISH requested=1 active=0 pool_initialization_error={error}");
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
    groups_per_chunk: usize,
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
    pub(crate) fn new(device: &wgpu::Device, scope: &'static str) -> Self {
        Self::with_pool(device, scope, environment_pool(), GROUPS_PER_CHUNK)
    }

    fn with_pool(
        device: &wgpu::Device,
        scope: &'static str,
        pool: Option<&'static FinishPool>,
        groups_per_chunk: usize,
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
            groups_per_chunk,
            scope,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(device: &wgpu::Device, groups_per_chunk: usize) -> io::Result<Self> {
        if groups_per_chunk == 0 {
            return Err(io::Error::other("scene test chunk size must be positive"));
        }
        Ok(Self::with_pool(
            device,
            "scene test",
            Some(pool()?),
            groups_per_chunk,
        ))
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

    pub(crate) fn finish(mut self) -> io::Result<Vec<wgpu::CommandBuffer>> {
        if self.pool.is_none() || self.submitted == 0 {
            // A scene that never reached a complete chunk keeps ordinary
            // in-thread finish, including its original error-scope behavior.
            return self
                .current
                .take()
                .map(|encoder| vec![encoder.finish()])
                .ok_or_else(|| io::Error::other("scene encoder absent"));
        }
        let pool = self
            .pool
            .ok_or_else(|| io::Error::other("scene finish pool absent"))?;
        let started = Instant::now();
        self.enqueue_current()?;
        // Only accepted jobs now own senders. A dead worker/disconnection can
        // terminate recv instead of waiting on our own otherwise-live sender.
        self.reply.take();
        let mut ordered = OrderedResults::new(self.submitted);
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
        if crate::metrics::cadence_probe::enabled() {
            crate::metrics::cadence_probe::record(
                "scene_finish",
                &format!(
                    "{},{},{},{:.6},{:.6},{:.6}",
                    self.scope,
                    commands.len(),
                    pool.workers,
                    total.as_secs_f64() * 1000.0,
                    longest.as_secs_f64() * 1000.0,
                    started.elapsed().as_secs_f64() * 1000.0
                ),
            );
        }
        Ok(commands)
    }
}

impl ColourEncoder for OrderedSceneEncoder {
    fn raw(&mut self) -> &mut wgpu::CommandEncoder {
        self
    }

    fn before_colour_group(&mut self) -> io::Result<()> {
        if self.pool.is_some()
            && self.groups >= self.groups_per_chunk
            && self.submitted + 1 < MAX_CHUNKS
        {
            self.enqueue_current()?;
            self.current = Some(create_encoder(&self.device, self.scope));
            self.groups = 0;
        }
        self.groups = self.groups.saturating_add(1);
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
mod tests {
    use super::{OrderedResults, run_caught};
    use std::io;

    #[test]
    fn completion_order_never_changes_submission_order() -> io::Result<()> {
        let mut results = OrderedResults::new(8);
        for sequence in (0..8).rev() {
            results.insert(sequence, Ok(sequence * 17));
        }
        assert_eq!(
            results.complete()?,
            (0..8).map(|sequence| sequence * 17).collect::<Vec<_>>()
        );
        Ok(())
    }

    #[test]
    fn missing_duplicate_and_worker_errors_reject_the_whole_segment() {
        let mut missing = OrderedResults::new(2);
        missing.insert(1, Ok(7));
        assert!(missing.complete().is_err());
        let mut duplicate = OrderedResults::new(2);
        duplicate.insert(0, Ok(3));
        duplicate.insert(0, Ok(4));
        duplicate.insert(1, Ok(5));
        assert!(duplicate.complete().is_err());
        let mut error = OrderedResults::new(2);
        error.insert(1, Err(io::Error::other("worker validation failure")));
        error.insert(0, Ok(3));
        assert!(error.complete().is_err());
    }

    #[test]
    fn worker_panic_is_an_error_instead_of_a_missing_result() {
        let result = run_caught(|| -> io::Result<()> { panic!("injected finish failure") });
        assert!(result.is_err());
    }
}
