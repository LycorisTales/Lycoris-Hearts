//! Passive resource preparation shared with the app's existing source worker.
//! This owns no thread, World, script, native slot, audio or GPU object. A
//! future resource kind can use the same priorities/epochs without inventing
//! battle activation or return behavior.
use crate::map_preparation::PreparedMapBundle;
use std::{
    collections::BTreeMap,
    io::{self, Write},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub const MAX_QUEUE: usize = 12;
pub const MAX_ENTRIES: usize = 32;
pub const MAX_BUNDLE_BYTES: usize = 128 * 1024 * 1024;
/// One decoder at a time. Existing bounded archive, attachment, FAS and tree
/// decoders determine this conservative transient reservation; it is not a
/// lasting allocation and is reported separately from the cache charge.
pub const SCRATCH_RESERVATION: usize = 768 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResourceKind {
    Map(u32),
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ResourceKey {
    pub source: String,
    pub kind: ResourceKind,
    pub structure: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Native,
    Confirmed,
    Adjacent,
}
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub budget: usize,
    pub delay: Duration,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            budget: 96 * 1024 * 1024,
            delay: Duration::ZERO,
        }
    }
}
impl Config {
    pub fn configure(on: Option<&str>, budget_mib: Option<usize>) -> io::Result<()> {
        let mut config = Self::from_environment();
        if let Some(on) = on {
            config = match on {
                "on" => Some(config.unwrap_or_default()),
                "off" => None,
                _ => return Err(io::Error::other("map preloading must be on or off")),
            };
        }
        if let Some(mib) = budget_mib {
            if !(1..=512).contains(&mib) {
                return Err(io::Error::other("map preload budget must be 1..512 MiB"));
            }
            if let Some(config) = &mut config {
                config.budget = mib * 1024 * 1024;
            }
        }
        LAUNCH_CONFIG
            .set(config)
            .map_err(|_| io::Error::other("map preparation already configured"))
    }
    pub fn from_environment() -> Option<Self> {
        if let Some(config) = LAUNCH_CONFIG.get() {
            return *config;
        }
        if std::env::var("LYCORIS_MAP_PRELOAD")
            .ok()
            .as_deref()
            .unwrap_or("on")
            != "on"
        {
            return None;
        }
        let budget = std::env::var("LYCORIS_MAP_PRELOAD_BUDGET_MIB")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(96)
            .clamp(1, 512)
            * 1024
            * 1024;
        let delay = Duration::from_millis(
            std::env::var("LYCORIS_MAP_PRELOAD_TEST_DELAY_MS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                .min(15_000),
        );
        Some(Self { budget, delay })
    }
}
static LAUNCH_CONFIG: std::sync::OnceLock<Option<Config>> = std::sync::OnceLock::new();
pub fn source_key(revision: &str) -> String {
    let mut h = lycoris_core::digest::Digest::new();
    h.update(revision.as_bytes());
    h.finish_hex()
}

#[derive(Clone)]
pub enum Answer {
    Pending,
    Ready(Arc<PreparedMapBundle>),
    Unavailable(String),
    Deferred,
}
enum State {
    Queued,
    Working,
    Ready(Arc<PreparedMapBundle>),
    Failed(String),
    Deferred,
}
struct Entry {
    state: State,
    subscribers: BTreeMap<u64, Priority>,
    sequence: u64,
    touched: u64,
    bytes: usize,
    cancelled: Arc<AtomicBool>,
    ready_after: Instant,
}
impl Entry {
    fn priority(&self) -> Priority {
        self.subscribers
            .values()
            .copied()
            .min()
            .unwrap_or(Priority::Adjacent)
    }
    fn pinned(&self) -> bool {
        self.subscribers.values().any(|p| *p == Priority::Native)
    }
}
#[derive(Default, Debug, Clone, Copy)]
pub struct Stats {
    pub enqueued: u64,
    pub started: u64,
    pub completed: u64,
    pub failed: u64,
    pub hits: u64,
    pub promotions: u64,
    pub cancellations: u64,
    pub evictions: u64,
    pub deferred: u64,
    pub stale: u64,
    pub retained: usize,
    pub pinned: usize,
    pub queued: usize,
    pub scratch_reserved: usize,
    pub peak_retained: usize,
}
struct Inner {
    entries: BTreeMap<ResourceKey, Entry>,
    working: Option<(ResourceKey, u64)>,
    speculation_after: Instant,
    source: Option<String>,
    closed: Option<String>,
    sequence: u64,
    stats: Stats,
}
struct Trace {
    file: Option<std::fs::File>,
    origin: Instant,
    rows: usize,
}
pub struct Service {
    inner: Mutex<Inner>,
    changed: Condvar,
    config: Config,
    trace: Arc<Mutex<Trace>>,
    id: u64,
}
pub struct Client {
    pub service: Arc<Service>,
    pub epoch: u64,
    source: String,
}
pub struct Job {
    pub key: ResourceKey,
    pub sequence: u64,
    pub priority: Priority,
    cancelled: Arc<AtomicBool>,
}
impl Job {
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub fn map(&self) -> u32 {
        match self.key.kind {
            ResourceKind::Map(map) => map,
        }
    }
}

impl Service {
    pub fn new(config: Config) -> Arc<Self> {
        static TRACE: std::sync::OnceLock<Arc<Mutex<Trace>>> = std::sync::OnceLock::new();
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let trace = TRACE
            .get_or_init(|| {
                let file = std::env::var_os("LYCORIS_MAP_PRELOAD_LOG").and_then(|p| {
                    std::fs::OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .open(p)
                        .ok()
                });
                Arc::new(Mutex::new(Trace {
                    file,
                    origin: Instant::now(),
                    rows: 0,
                }))
            })
            .clone();
        let service = Arc::new(Self {
            inner: Mutex::new(Inner {
                entries: BTreeMap::new(),
                working: None,
                speculation_after: Instant::now(),
                source: None,
                closed: None,
                sequence: 0,
                stats: Stats::default(),
            }),
            changed: Condvar::new(),
            config,
            trace,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
        });
        service.trace("budget-bytes", 0, config.budget as u64);
        service.trace("test-delay-ms", 0, config.delay.as_millis() as u64);
        service
    }
    pub fn trace(&self, event: &str, map: u32, value: u64) {
        if let Ok(mut trace) = self.trace.lock() {
            if trace.file.is_none() || trace.rows >= 8192 {
                return;
            }
            let micros = trace.origin.elapsed().as_micros();
            trace.rows += 1;
            let id = self.id;
            if let Some(file) = &mut trace.file {
                let _ = writeln!(
                    file,
                    "{{\"us\":{micros},\"service\":{id},\"event\":{event:?},\"map\":{map},\"value\":{value}}}"
                );
            }
        }
    }
    fn trace_state(&self, event: &str, map: u32, sequence: u64, epoch: u64, state: &Inner) {
        if let Ok(mut trace) = self.trace.lock() {
            if trace.file.is_none() || trace.rows >= 8192 {
                return;
            }
            let micros = trace.origin.elapsed().as_micros();
            trace.rows += 1;
            let id = self.id;
            let Stats {
                retained,
                pinned,
                queued,
                scratch_reserved,
                ..
            } = state.stats;
            let working = state.working.as_ref().map_or(0, |(_, sequence)| *sequence);
            if let Some(file) = &mut trace.file {
                let _ = writeln!(
                    file,
                    "{{\"us\":{micros},\"service\":{id},\"event\":{event:?},\"map\":{map},\"value\":{sequence},\"epoch\":{epoch},\"retained_bytes\":{retained},\"pinned_bytes\":{pinned},\"queued_count\":{queued},\"scratch_reserved\":{scratch_reserved},\"working_sequence\":{working}}}"
                );
            }
        }
    }
    pub fn bind_source(&self, identity: String) -> io::Result<()> {
        let mut state = self.lock()?;
        if state.source.as_ref().is_some_and(|s| *s != identity) {
            return Err(io::Error::other("preparation source identity changed"));
        }
        self.trace(&format!("source-{identity}"), 0, 0);
        state.source = Some(identity);
        self.changed.notify_all();
        Ok(())
    }
    pub fn client(self: &Arc<Self>, revision: &str) -> Client {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let epoch = NEXT.fetch_add(1, Ordering::Relaxed);
        self.trace("client-epoch", 0, epoch);
        Client {
            service: self.clone(),
            epoch,
            source: source_key(revision),
        }
    }
    fn lock(&self) -> io::Result<std::sync::MutexGuard<'_, Inner>> {
        self.inner
            .lock()
            .map_err(|_| io::Error::other("preparation queue poisoned"))
    }
    fn refresh(state: &mut Inner) {
        state.stats.retained = state.entries.values().map(|e| e.bytes).sum();
        state.stats.pinned = state
            .entries
            .values()
            .filter(|e| e.pinned())
            .map(|e| e.bytes)
            .sum();
        state.stats.queued = state
            .entries
            .values()
            .filter(|e| matches!(e.state, State::Queued))
            .count();
        state.stats.scratch_reserved = usize::from(state.working.is_some()) * SCRATCH_RESERVATION;
        state.stats.peak_retained = state.stats.peak_retained.max(state.stats.retained);
    }
    fn evict(&self, state: &mut Inner, need_slot: bool) {
        Self::refresh(state);
        while state.stats.retained.saturating_sub(state.stats.pinned) > self.config.budget
            || (need_slot && state.entries.len() >= MAX_ENTRIES)
        {
            let victim = state
                .entries
                .iter()
                .filter(|(_, e)| !e.pinned() && !matches!(e.state, State::Working))
                .min_by_key(|(_, e)| (e.priority() != Priority::Adjacent, e.touched))
                .map(|(k, _)| k.clone());
            let Some(key) = victim else {
                break;
            };
            let sequence = if let Some(entry) = state.entries.remove(&key) {
                entry.cancelled.store(true, Ordering::Release);
                entry.sequence
            } else {
                0
            };
            state.stats.evictions += 1;
            Self::refresh(state);
            self.trace_state(
                "evict",
                match key.kind {
                    ResourceKind::Map(m) => m,
                },
                sequence,
                0,
                state,
            );
        }
    }
    pub fn take(&self, allow_speculation: bool) -> Option<Job> {
        let mut state = self.lock().ok()?;
        if state.closed.is_some() || state.source.is_none() || state.working.is_some() {
            return None;
        }
        let selected = state
            .entries
            .iter()
            .filter(|(key, e)| {
                state.source.as_ref() == Some(&key.source)
                    && matches!(e.state, State::Queued)
                    && !e.subscribers.is_empty()
                    && ((allow_speculation && Instant::now() >= state.speculation_after)
                        || e.priority() == Priority::Native)
            })
            .min_by_key(|(_, e)| (e.priority(), e.sequence))
            .map(|(key, _)| key.clone())?;
        let entry = state.entries.get_mut(&selected)?;
        let epoch = entry
            .subscribers
            .iter()
            .min_by_key(|(epoch, priority)| (**priority, **epoch))
            .map_or(0, |(epoch, _)| *epoch);
        let job = Job {
            key: selected,
            sequence: entry.sequence,
            priority: entry.priority(),
            cancelled: entry.cancelled.clone(),
        };
        entry.state = State::Working;
        state.working = Some((job.key.clone(), job.sequence));
        state.stats.started += 1;
        Self::refresh(&mut state);
        self.trace_state("read-start", job.map(), job.sequence, epoch, &state);
        Some(job)
    }
    pub fn finish(&self, job: Job, outcome: io::Result<PreparedMapBundle>) {
        let outcome = outcome.and_then(|bundle| {
            if bundle.map != job.map() {
                return Err(io::Error::other(
                    "prepared map identity differs from request",
                ));
            }
            bundle.validate(&crate::PrewarmReport::default())?;
            Ok(bundle)
        });
        let Ok(mut state) = self.lock() else {
            return;
        };
        if state.working.as_ref() == Some(&(job.key.clone(), job.sequence)) {
            state.working = None;
        }
        let valid = state.closed.is_none()
            && state.entries.get(&job.key).is_some_and(|e| {
                e.sequence == job.sequence && !e.cancelled.load(Ordering::Acquire)
            });
        if !valid {
            state.stats.stale += 1;
            Self::refresh(&mut state);
            self.trace_state("stale-completion", job.map(), job.sequence, 0, &state);
            self.changed.notify_all();
            return;
        }
        match outcome {
            Ok(bundle) => {
                let bytes = bundle.retained_bytes();
                let demand = state.entries.get(&job.key).is_some_and(Entry::pinned);
                if bytes > MAX_BUNDLE_BYTES {
                    state.entries.get_mut(&job.key).unwrap().state = State::Failed(format!(
                        "map {} CPU bundle {bytes} exceeds 128MiB hard limit",
                        job.map()
                    ));
                    state.stats.failed += 1;
                } else if !demand && bytes > self.config.budget {
                    state.entries.get_mut(&job.key).unwrap().state = State::Deferred;
                    state.stats.deferred += 1;
                    self.trace("oversized-speculation", job.map(), bytes as u64);
                } else {
                    let entry = state.entries.get_mut(&job.key).unwrap();
                    entry.bytes = bytes;
                    entry.state = State::Ready(Arc::new(bundle));
                    state.stats.completed += 1;
                    self.trace("cpu-ready", job.map(), bytes as u64);
                }
            }
            Err(error) => {
                state.entries.get_mut(&job.key).unwrap().state = State::Failed(error.to_string());
                state.stats.failed += 1;
                self.trace("failed", job.map(), job.sequence);
            }
        }
        self.evict(&mut state, false);
        self.trace("retained-bytes", job.map(), state.stats.retained as u64);
        self.trace("pinned-bytes", job.map(), state.stats.pinned as u64);
        self.trace("queued-count", job.map(), state.stats.queued as u64);
        self.trace_state("completion-accounting", job.map(), job.sequence, 0, &state);
        self.changed.notify_all();
    }
    pub fn close(&self, reason: &str) {
        if let Ok(mut state) = self.lock() {
            state.closed = Some(reason.to_owned());
            for (key, e) in &state.entries {
                e.cancelled.store(true, Ordering::Release);
                self.trace_state(
                    "shutdown-cancel",
                    match key.kind {
                        ResourceKind::Map(map) => map,
                    },
                    e.sequence,
                    0,
                    &state,
                );
            }
            Self::refresh(&mut state);
            self.trace_state("worker-close", 0, 0, 0, &state);
        }
        self.changed.notify_all();
        let stats = self.stats();
        for (name, value) in [
            ("enqueued", stats.enqueued),
            ("started", stats.started),
            ("completed", stats.completed),
            ("failed", stats.failed),
            ("hits", stats.hits),
            ("promotions", stats.promotions),
            ("cancellations", stats.cancellations),
            ("evictions", stats.evictions),
            ("deferred", stats.deferred),
            ("stale", stats.stale),
            ("retained", stats.retained as u64),
            ("pinned", stats.pinned as u64),
            ("peak-retained", stats.peak_retained as u64),
            ("scratch-reserved", stats.scratch_reserved as u64),
        ] {
            self.trace(&format!("total-{name}"), 0, value);
        }
    }
    pub fn stats(&self) -> Stats {
        self.lock()
            .map(|mut s| {
                Self::refresh(&mut s);
                s.stats
            })
            .unwrap_or_default()
    }
    /// Host pacing feedback only; neither readiness nor gameplay time changes.
    pub fn hold_speculation(&self, duration: Duration) {
        if let Ok(mut state) = self.lock() {
            state.speculation_after = state
                .speculation_after
                .max(Instant::now() + duration.min(Duration::from_secs(1)));
        }
    }
}
impl Client {
    fn key(&self, map: u32) -> ResourceKey {
        ResourceKey {
            source: self.source.clone(),
            kind: ResourceKind::Map(map),
            structure: 1,
        }
    }
    /// Replace this epoch's interests. An entry other subscribers still want stays queued.
    pub fn reconcile(&self, interests: &[(u32, Priority)]) -> io::Result<()> {
        let keys: Vec<_> = interests.iter().map(|(m, p)| (self.key(*m), *p)).collect();
        let mut state = self.service.lock()?;
        let mut cancelled = Vec::new();
        let mut promotions = 0;
        for (key, entry) in &mut state.entries {
            if let Some((_, priority)) = keys.iter().find(|(k, _)| k == key) {
                if entry.subscribers.contains_key(&self.epoch) {
                    promotions += u64::from(*priority < entry.priority());
                    entry.subscribers.insert(self.epoch, *priority);
                }
            } else {
                entry.subscribers.remove(&self.epoch);
            }
            if entry.subscribers.is_empty()
                && matches!(
                    entry.state,
                    State::Queued | State::Working | State::Deferred | State::Failed(_)
                )
            {
                cancelled.push(key.clone());
            }
        }
        state.stats.promotions += promotions;
        for key in cancelled {
            if let Some(e) = state.entries.remove(&key) {
                e.cancelled.store(true, Ordering::Release);
                state.stats.cancellations += 1;
                Service::refresh(&mut state);
                self.service.trace_state(
                    "cancel-reconcile",
                    match key.kind {
                        ResourceKind::Map(map) => map,
                    },
                    e.sequence,
                    self.epoch,
                    &state,
                );
            }
        }
        self.service.evict(&mut state, false);
        self.service
            .trace_state("reconcile", 0, 0, self.epoch, &state);
        drop(state);
        for (map, priority) in interests {
            let _ = self.request(*map, *priority)?;
        }
        self.service.changed.notify_all();
        Ok(())
    }
    pub fn request(&self, map: u32, priority: Priority) -> io::Result<Answer> {
        if map >= 1000 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "map preparation id outside authored catalogue",
            ));
        }
        let key = self.key(map);
        let mut state = self.service.lock()?;
        if let Some(reason) = &state.closed {
            return Ok(Answer::Unavailable(reason.clone()));
        }
        if state.source.as_ref().is_some_and(|s| *s != self.source) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "preparation source identity mismatch",
            ));
        }
        state.sequence = state
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("preparation sequence exhausted"))?;
        let sequence = state.sequence;
        if let Some(entry) = state.entries.get_mut(&key) {
            let promoted = priority < entry.priority();
            let previous = entry.subscribers.get(&self.epoch).copied();
            let fresh = entry
                .subscribers
                .insert(
                    self.epoch,
                    previous.map_or(priority, |old| old.min(priority)),
                )
                .is_none();
            entry.touched = sequence;
            let requeued = matches!(entry.state, State::Deferred) && priority == Priority::Native;
            if matches!(entry.state, State::Deferred) && priority == Priority::Native {
                entry.state = State::Queued;
                entry.sequence = sequence;
                entry.ready_after = Instant::now();
            }
            let answer = match &entry.state {
                State::Ready(b) if Instant::now() >= entry.ready_after => Answer::Ready(b.clone()),
                State::Failed(e) => Answer::Unavailable(e.clone()),
                State::Deferred => Answer::Deferred,
                _ => Answer::Pending,
            };
            let job_sequence = entry.sequence;
            if promoted {
                state.stats.promotions += 1;
                self.service.trace("promote", map, sequence);
            }
            if fresh && matches!(answer, Answer::Ready(_)) {
                state.stats.hits += 1;
                self.service.trace("cache-hit", map, sequence);
            }
            if fresh || promoted || requeued {
                Service::refresh(&mut state);
                self.service.trace_state(
                    if requeued {
                        "native-requeue"
                    } else {
                        "subscribe"
                    },
                    map,
                    job_sequence,
                    self.epoch,
                    &state,
                );
            }
            return Ok(answer);
        }
        self.service.evict(&mut state, true);
        if state.entries.len() >= MAX_ENTRIES
            || state
                .entries
                .values()
                .filter(|e| matches!(e.state, State::Queued))
                .count()
                >= MAX_QUEUE
        {
            if priority == Priority::Native {
                let victim = state
                    .entries
                    .iter()
                    .filter(|(_, e)| matches!(e.state, State::Queued) && !e.pinned())
                    .max_by_key(|(_, e)| e.priority())
                    .map(|(k, _)| k.clone());
                if let Some(key) = victim {
                    if let Some(e) = state.entries.remove(&key) {
                        e.cancelled.store(true, Ordering::Release);
                        state.stats.cancellations += 1;
                        Service::refresh(&mut state);
                        self.service.trace_state(
                            "cancel-native-room",
                            match key.kind {
                                ResourceKind::Map(map) => map,
                            },
                            e.sequence,
                            self.epoch,
                            &state,
                        );
                    }
                } else {
                    return Err(io::Error::other(
                        "bounded preparation queue has no room for native demand",
                    ));
                }
            } else {
                return Ok(Answer::Deferred);
            }
        }
        let mut subscribers = BTreeMap::new();
        subscribers.insert(self.epoch, priority);
        // Diagnostic transport delay is scoped to newly confirmed travel.
        // Delaying unrelated approach-map loads would change the scripted
        // verification route before it ever reaches the Warp confirmation.
        // Real preparation starts immediately; only delivery is withheld.
        let delay = if priority == Priority::Confirmed {
            self.service.config.delay
        } else {
            Duration::ZERO
        };
        state.entries.insert(
            key,
            Entry {
                state: State::Queued,
                subscribers,
                sequence,
                touched: sequence,
                bytes: 0,
                cancelled: Arc::new(AtomicBool::new(false)),
                ready_after: Instant::now() + delay,
            },
        );
        state.stats.enqueued += 1;
        Service::refresh(&mut state);
        self.service.trace_state(
            match priority {
                Priority::Native => "enqueue-native",
                Priority::Confirmed => "enqueue-confirmed",
                Priority::Adjacent => "enqueue-adjacent",
            },
            map,
            sequence,
            self.epoch,
            &state,
        );
        self.service.changed.notify_all();
        Ok(Answer::Pending)
    }
    pub fn wait(&self, map: u32) -> io::Result<Arc<PreparedMapBundle>> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match self.request(map, Priority::Native)? {
                Answer::Ready(bundle) => return Ok(bundle),
                Answer::Unavailable(reason) => return Err(io::Error::other(reason)),
                _ => {}
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "map preparation exceeded bounded replay/restore wait",
                ));
            }
            let state = self.service.lock()?;
            let _ = self
                .service
                .changed
                .wait_timeout(state, Duration::from_millis(10))
                .map_err(|_| io::Error::other("preparation queue poisoned"))?;
        }
    }
    pub fn seed(&self, bundle: PreparedMapBundle) -> io::Result<()> {
        bundle.validate(&crate::PrewarmReport::default())?;
        let map = bundle.map;
        let key = self.key(map);
        let mut state = self.service.lock()?;
        if state.closed.is_some() {
            return Err(io::Error::other("map preparation worker is closed"));
        }
        if state
            .source
            .as_ref()
            .is_some_and(|source| *source != self.source)
        {
            return Err(io::Error::other("preparation source identity mismatch"));
        }
        let bytes = bundle.retained_bytes();
        if bytes > MAX_BUNDLE_BYTES {
            return Err(io::Error::other("prepared entry bundle exceeds hard limit"));
        }
        if let Some(entry) = state.entries.get_mut(&key) {
            entry.subscribers.insert(self.epoch, Priority::Native);
            if matches!(entry.state, State::Ready(_)) {
                return Ok(());
            }
            entry.cancelled.store(true, Ordering::Release);
        }
        let existing = state.entries.remove(&key);
        if let Some(entry) = &existing {
            Service::refresh(&mut state);
            self.service.trace_state(
                "cancel-seed-replacement",
                map,
                entry.sequence,
                self.epoch,
                &state,
            );
        }
        self.service.evict(&mut state, true);
        if state.entries.len() >= MAX_ENTRIES {
            return Ok(());
        }
        state.sequence = state
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("preparation sequence exhausted"))?;
        let sequence = state.sequence;
        let mut subscribers = existing.map(|entry| entry.subscribers).unwrap_or_default();
        subscribers.insert(self.epoch, Priority::Native);
        state.entries.insert(
            key,
            Entry {
                state: State::Ready(Arc::new(bundle)),
                subscribers,
                sequence,
                touched: sequence,
                bytes,
                cancelled: Arc::new(AtomicBool::new(false)),
                ready_after: Instant::now(),
            },
        );
        self.service.evict(&mut state, false);
        self.service
            .trace_state("seed", map, sequence, self.epoch, &state);
        self.service.changed.notify_all();
        Ok(())
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.reconcile(&[]);
    }
}

#[cfg(test)]
#[path = "../tests/unit/preparation_service/tests.rs"]
mod tests;
