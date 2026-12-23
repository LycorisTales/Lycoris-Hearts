use crate::{
    map_view::{EnvironmentControls, PreparedMap},
    metrics::StageSamples,
    playback::{
        CameraPlan, MapPlacement, PacketSlot, PictureSelector, ScenePlacement, SelectionBasis,
        SnapshotMailbox,
    },
};
use lycoris_core::{DiskIndex, GameBuild, Tick};
use lycoris_engine::{animation_driver::TRACK_NAME_BYTES, session::TickSnapshot};
use lycoris_formats::source::{AssetSource, DEFAULT_READ_LIMIT, open_source};
use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// The transition log for the wait before the first picture.
///
/// `LYCORIS_ADMISSION_TRACE=1` makes the three parts that wait for the first
/// picture — [`crate::cutscene_view::PlaybackRuntime::poll`]'s preload arm,
/// this module's [`LoadingService`] and the picture worker's own held-tick
/// settle — each announce their transitions on stderr with a millisecond
/// stamp. A stall there is a timing question ("which arm ran, when the package
/// was requested, when the cache filled") that no counter in the report can
/// answer after the fact.
///
/// Off by default and read once: a disabled trace costs one relaxed atomic
/// load per call site.
pub mod admission_trace {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static ORIGIN: OnceLock<Option<Instant>> = OnceLock::new();

    fn origin() -> Option<&'static Instant> {
        ORIGIN
            .get_or_init(|| {
                let value = std::env::var_os("LYCORIS_ADMISSION_TRACE")?;
                if value.is_empty() || value == "0" || value == "off" {
                    return None;
                }
                ENABLED.store(true, Ordering::Release);
                Some(Instant::now())
            })
            .as_ref()
    }

    /// True once the environment has been read and the trace is on.
    #[must_use]
    pub fn enabled() -> bool {
        origin().is_some()
    }

    /// One transition row: `admission.trace <ms> <who>: <what>`.
    pub fn record(who: &str, what: &str) {
        if let Some(origin) = origin() {
            eprintln!(
                "admission.trace {:9.3} {who}: {what}",
                origin.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    /// Repeated observations are not transitions. Preserve their
    /// occurrence count without making every ready actor wait for stderr.
    pub(super) fn sample_repetition(count: &mut u64) -> bool {
        *count = count.saturating_add(1);
        count.is_power_of_two()
    }
}

/// The unreferenced-evictable asset cache's size; active allocations are
/// reported separately.
pub const PACKAGE_CACHE_BYTES: usize = 512 * 1024 * 1024;
/// Read limit for one package. A package needing more is a finding.
const PACKAGE_LIMIT: usize = 16 * 1024 * 1024;
/// Read limit for one map archive. The largest shipped archive is far inside
/// this; an archive needing more is a finding, not a silently truncated scene.
const MAP_LIMIT: usize = 32 * 1024 * 1024;
/// Per-tick preparation rows kept.
const MAX_PICTURE_ROWS: usize = 32_768;
/// Diagnostic lines kept.
const MAX_DIAGNOSTICS: usize = 256;
/// The longest this worker sleeps when nothing is due.
///
/// A ceiling, not a period: the wait is normally the time to the next tick
/// boundary, and this only bounds a clock that has stopped (a paused session,
/// an endpoint that stopped calling back) so the loop still observes `stop`.
const MAILBOX_WAIT: Duration = Duration::from_millis(4);

const HELD_PICTURE_SETTLE_TIMEOUT: Duration = Duration::from_secs(8);
/// Poll interval while a held tick's packages are read.
const HELD_PICTURE_SETTLE_POLL: Duration = Duration::from_millis(1);

const ACTOR_MODEL_INDEX_BASE: u32 = crate::map_view::MAP_MODEL_INDEX + 1;

struct ParticleSource<'a> {
    pack: &'a std::sync::Arc<lycoris_engine::world::MapParticlePack>,
    bindings: &'a [lycoris_engine::session::ParticleEngineBinding],
    model_index: u32,
    owner: String,
    drawn: bool,
    colour_rate: [f32; 4],
    object_colour_rates: &'a [[f32; 4]],
    object_rates_complete: bool,
    node_visibility: &'a [lycoris_engine::session::NodeVisibilityPresentation],
    /// A specified camera belongs to a character handler: the map's engines
    /// never take one, whatever their nodes author.
    specified_camera: bool,
}

fn particle_node_visible(
    values: &[lycoris_engine::session::NodeVisibilityPresentation],
    node: usize,
) -> bool {
    !values.iter().any(|visibility| {
        usize::try_from(visibility.node).ok() == Some(node)
            && visibility
                .hidden_6c_40
                .unwrap_or(visibility.value < lycoris_render::pose::VISIBILITY_THRESHOLD)
    })
}

// ---------------------------------------------------------------------------
// The bounded loading service
// ---------------------------------------------------------------------------

/// What the loading service knows about one entity package.
#[derive(Debug, Clone)]
pub enum PackageState {
    /// Queued or being read. The pipeline is in explicit buffering while any
    /// placement is here, which is a gate failure rather than an invisible
    /// wait.
    Pending,
    Ready {
        address: String,
        bytes: Arc<Vec<u8>>,
        prepared_materials: Option<Arc<crate::materials::PreparedMaterials>>,
    },
    /// Named, not silently skipped: the reason travels into the packet's
    /// diagnostics and into the reduced-effects report.
    Unavailable { reason: String },
}

/// What the loading service knows about one prepared map scene.
///
/// The second job kind, on the **same** bounded service: there is one
/// coordinator, and a map that opened its own would be a second reader over
/// the same read-only source with its own unbounded queue.
#[derive(Debug, Clone)]
pub enum MapState {
    Pending,
    Ready(Arc<PreparedMapScene>),
    /// Named, not silently skipped. A map id the datacenter addresses no
    /// archive for lands here too: absent is a fact, not an error to swallow.
    Unavailable {
        reason: String,
    },
}

/// One prepared map scene, ready to be drawn under the actors.
///
/// It carries the structural preparation and authored manager light list once
/// per `(map, revision)`. The picture worker clones that list and applies the
/// current snapshot's day-frame ambient, rates and pose. `notes` are the
/// preparation's own disclosures, which travel into packet diagnostics.
#[derive(Debug)]
pub struct PreparedMapScene {
    pub map: u32,
    /// The preparation revision this entry is keyed by
    /// ([`EnvironmentControls::revision`]).
    pub revision: u64,
    pub prepared: Arc<PreparedMap>,
    pub prepared_materials: Option<Arc<crate::materials::PreparedMaterials>>,
    pub lights: Option<crate::materials::LightBindings>,
    /// The `(tree ordinal, node)` hide list resolved once, so a rebuild does
    /// not walk the placements again.
    pub hidden_nodes: Vec<(usize, u32)>,
    pub notes: Vec<String>,
    /// What this entry costs the 512 MiB cache.
    pub bytes: usize,
}

impl PreparedMapScene {
    /// One line for the report: what the map contributes to a picture.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "map {} (disk {}, revision {:#018x}) · {} · receiver {} · {} node(s) hidden by the \
             entry script · {}",
            self.map,
            self.prepared.disk,
            self.revision,
            self.prepared.summary(),
            self.prepared.is_receiver(),
            self.hidden_nodes.len(),
            match &self.lights {
                Some(lights) => format!(
                    "{} authored light(s), ambient {:?} from {:?}",
                    lights.lights.len(),
                    lights.ambient,
                    lights.ambient_source
                ),
                None => "no authored light bound, so every record keeps its stored vertex colour"
                    .to_owned(),
            },
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PackageKey {
    pub disk: u32,
    pub selector: Option<u8>,
}

impl PackageKey {
    /// The selector as a report writes it: the number, or `default` for the
    /// package's own first non-empty entry.
    fn model(self) -> String {
        self.selector
            .map_or_else(|| "default".to_owned(), |selector| selector.to_string())
    }
}

/// The kind-0 entry slot a resolved package address names.
///
/// The address form is [`PackageResolver::load`]'s own: `<disk>#0.<entry>/1~0`.
fn entry_of_address(address: &str) -> Option<u8> {
    address
        .split_once("#0.")?
        .1
        .split_once('/')?
        .0
        .parse::<u8>()
        .ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MapKey {
    pub map: u32,
    pub revision: u64,
}

/// One queued job. The queue is bounded by what preparation discovered plus the
/// map the session displays, both of which are finite.
enum Job {
    Package {
        entity: u32,
        key: PackageKey,
    },
    Map {
        key: MapKey,
        controls: EnvironmentControls,
    },

    MapBatch {
        keys: Vec<MapKey>,
        controls: EnvironmentControls,
    },
    /// Stage a ready map's upscaled pictures for the GPU
    /// ([`LoadingService::stage_map`]).
    StageMap {
        key: MapKey,
    },
    /// Give a map a picture is about to show its upscaled pictures. It was
    /// prepared ahead without them and is held back until it has them.
    UpscaleMap {
        key: MapKey,
        scene: Arc<PreparedMapScene>,
    },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LoadingStats {
    pub requested: u64,
    pub loaded: u64,
    pub failed: u64,
    pub evicted: u64,

    pub material_bytes: usize,
    pub material_pixels: usize,
    pub materials_decoded: usize,
    pub materials_deferred: usize,
    /// Map jobs, counted apart from entity packages so a report can say which
    /// half of the service did what.
    pub maps_requested: u64,
    pub maps_loaded: u64,
    pub maps_failed: u64,
    pub maps_evicted: u64,
    /// Maps requested that the `PreparedEvent` dependency list did not name.
    /// Plan section 3: an unexpected dependency enters explicit buffering, and
    /// any such buffering fails uninterrupted-playback acceptance.
    pub maps_undiscovered: u64,
    /// Bytes currently referenced by a cache entry, entity packages and
    /// prepared maps together: one 512 MiB budget.
    pub active_bytes: usize,
    pub peak_bytes: usize,
    /// Jobs still queued, both kinds. The queue is bounded by what preparation
    /// discovered plus the maps the session displays, so this is a number a
    /// report states rather than a length that could grow.
    pub queued: usize,
}

struct LoadingState {
    packages: BTreeMap<PackageKey, PackageState>,
    /// A default request (`selector: None`) that resolved to kind-0 entry `e`,
    /// pointing at `(disk, Some(e))`. It keeps one cache entry, one charge and
    /// one eviction per model while letting both spellings of the same model
    /// find it.
    aliases: BTreeMap<PackageKey, PackageKey>,
    maps: BTreeMap<MapKey, MapState>,
    /// Map ids `PreparedEvent`'s dependency list named. A request for anything
    /// else is counted and reported.
    discovered_maps: std::collections::BTreeSet<u32>,
    queue: std::collections::VecDeque<Job>,
    stats: LoadingStats,
    /// Bounded diagnostic counters for pending/ready/unavailable/closed/absent
    /// repeated requests. Cache, readiness and request statistics are separate.
    traced_known_requests: [u64; 5],
    /// When each Ready entry was last handed to a consumer or filed: the
    /// least-recently-used order [`LoadingState::reclaim_predecode`] evicts in.
    last_used: BTreeMap<CacheKey, u64>,
    use_clock: u64,
    /// [`Self::use_clock`] as it stood when the last picture's pass ended,
    /// and when the one before it did ([`Self::end_pass`]).
    evict_clock: u64,
    idle_clock: u64,
    /// The maps a picture has asked to show or to fade to, whose upscaled
    /// pictures are therefore staged for the GPU; a map prepared ahead on a
    /// prediction is not among them until one does.
    shown_maps: std::collections::BTreeSet<MapKey>,
    closed: bool,
    /// Why the coordinator could not open the game source, when that is what
    /// closed it. It names the source and the check that refused it, and is
    /// reported ahead of the generic closed message.
    source_failure: Option<String>,
}

/// One cache entry, for [`LoadingState::last_used`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CacheKey {
    Package(PackageKey),
    Map(MapKey),
}

impl LoadingState {
    fn touch(&mut self, key: CacheKey) {
        self.use_clock = self.use_clock.wrapping_add(1);
        self.last_used.insert(key, self.use_clock);
    }

    /// Drop one Ready package and the bytes it held against the cache budget.
    fn remove_package(&mut self, key: PackageKey) {
        if let Some(PackageState::Ready {
            bytes,
            prepared_materials,
            ..
        }) = self.packages.remove(&key)
        {
            let length = bytes.len().saturating_add(
                prepared_materials
                    .as_ref()
                    .map_or(0, |prepared| prepared.cache_bytes()),
            );
            self.stats.active_bytes = self.stats.active_bytes.saturating_sub(length);
            self.stats.evicted = self.stats.evicted.saturating_add(1);
            self.aliases.retain(|_, target| *target != key);
            self.last_used.remove(&CacheKey::Package(key));
        }
    }

    fn remove_map(&mut self, key: MapKey) {
        if let Some(MapState::Ready(scene)) = self.maps.remove(&key) {
            self.stats.active_bytes = self.stats.active_bytes.saturating_sub(scene.bytes);
            self.stats.maps_evicted = self.stats.maps_evicted.saturating_add(1);
            self.last_used.remove(&CacheKey::Map(key));
            self.shown_maps.remove(&key);
        }
    }

    /// Make room in the shared pre-decode budget for a preparation that
    /// needs `need` (pixels, bytes): evict unreferenced Ready entries that
    /// hold pre-decoded materials, least recently used first, until it fits
    /// or none is left, so maps left long ago do not hold the budget and force
    /// later areas to decode on the presentation thread. Evicted entries are
    /// read again if a later picture asks for them.
    fn reclaim_predecode(
        &mut self,
        limits: crate::materials::PredecodeLimits,
        need: (usize, usize),
    ) -> (usize, usize) {
        let held = |state: &Self| {
            state
                .prepared_materials()
                .fold((0usize, 0usize), |(pixels, bytes), prepared| {
                    (
                        pixels.saturating_add(prepared.pixels()),
                        bytes.saturating_add(prepared.native_bytes()),
                    )
                })
        };
        let fits = |(pixels, bytes): (usize, usize)| {
            limits.max_pixels.saturating_sub(pixels) >= need.0
                && limits.max_bytes.saturating_sub(bytes) >= need.1
        };
        if fits(held(self)) {
            return (0, 0);
        }
        let mut candidates: Vec<(u64, CacheKey)> = self
            .packages
            .iter()
            .filter_map(|(key, entry)| match entry {
                PackageState::Ready {
                    bytes,
                    prepared_materials: Some(prepared),
                    ..
                } if package_unreferenced(bytes, Some(prepared)) => Some(CacheKey::Package(*key)),
                _ => None,
            })
            .chain(self.maps.iter().filter_map(|(key, entry)| match entry {
                MapState::Ready(scene)
                    if scene.prepared_materials.is_some() && map_unreferenced(scene) =>
                {
                    Some(CacheKey::Map(*key))
                }
                _ => None,
            }))
            .map(|key| (self.last_used.get(&key).copied().unwrap_or(0), key))
            .collect();
        candidates.sort_unstable();
        let (mut packages, mut maps) = (0, 0);
        for (_, key) in candidates {
            if fits(held(self)) {
                break;
            }
            match key {
                CacheKey::Package(key) => {
                    self.remove_package(key);
                    packages += 1;
                }
                CacheKey::Map(key) => {
                    self.remove_map(key);
                    maps += 1;
                }
            }
        }
        (packages, maps)
    }

    /// Evict unreferenced Ready entries down to `budget`, least recently
    /// used first, sparing any handed out or filed since the last pass: with
    /// upscaled textures a scene's own entries can pass the budget, and one
    /// just made ready is not yet referenced by the picture that asked for
    /// it. A pass ends only when `picture`, so jobs finishing between two
    /// pictures do not age each other's entries out.
    fn evict_idle(&mut self, budget: usize, picture: bool) {
        let asked_since = self.evict_clock;
        if picture {
            self.end_pass();
        }
        for key in self.idle_unreferenced(asked_since) {
            if self.stats.active_bytes <= budget {
                break;
            }
            match key {
                CacheKey::Package(key) => self.remove_package(key),
                CacheKey::Map(key) => self.remove_map(key),
            }
        }
    }

    /// One picture's pass is over: what no picture has asked for since the
    /// pass before it ended is idle.
    fn end_pass(&mut self) {
        self.idle_clock = self.evict_clock;
        self.evict_clock = self.use_clock;
    }

    /// Evict idle unreferenced entries, least recently used first, until
    /// `need` more bytes of upscaled pictures fit `budget`: a map left
    /// behind must not hold the room of a model about to be drawn. Returns
    /// what the entries left still hold.
    fn reclaim_upscaled(&mut self, budget: usize, need: usize) -> usize {
        let held = |state: &Self| {
            state
                .prepared_materials()
                .map(crate::materials::PreparedMaterials::upscaled_bytes)
                .sum::<usize>()
        };
        let mut now = held(self);
        for key in self.idle_unreferenced(self.idle_clock) {
            if now.saturating_add(need) <= budget {
                break;
            }
            match key {
                CacheKey::Package(key) => self.remove_package(key),
                CacheKey::Map(key) => self.remove_map(key),
            }
            now = held(self);
        }
        now
    }

    /// The unreferenced Ready entries not handed out or filed after
    /// `asked_since`, least recently used first.
    fn idle_unreferenced(&self, asked_since: u64) -> Vec<CacheKey> {
        let mut candidates: Vec<(u64, CacheKey)> = self
            .packages
            .iter()
            .filter_map(|(key, entry)| match entry {
                PackageState::Ready {
                    bytes,
                    prepared_materials,
                    ..
                } if package_unreferenced(bytes, prepared_materials.as_ref()) => {
                    Some(CacheKey::Package(*key))
                }
                _ => None,
            })
            .chain(self.maps.iter().filter_map(|(key, entry)| match entry {
                MapState::Ready(scene) if map_unreferenced(scene) => Some(CacheKey::Map(*key)),
                _ => None,
            }))
            .map(|key| (self.last_used.get(&key).copied().unwrap_or(0), key))
            .filter(|(used, _)| *used <= asked_since)
            .collect();
        candidates.sort_unstable();
        candidates.into_iter().map(|(_, key)| key).collect()
    }

    fn prepared_materials(&self) -> impl Iterator<Item = &crate::materials::PreparedMaterials> {
        self.packages
            .values()
            .filter_map(|entry| match entry {
                PackageState::Ready {
                    prepared_materials, ..
                } => prepared_materials.as_deref(),
                _ => None,
            })
            .chain(self.maps.values().filter_map(|entry| match entry {
                MapState::Ready(scene) => scene.prepared_materials.as_deref(),
                _ => None,
            }))
    }
}

/// One source-read coordinator over a read-only source.
///
/// Requests are keyed by disk file. The queue is bounded by the number of
/// distinct entity packages an event can name, which preparation already
/// discovered, so it cannot grow without limit.
pub struct LoadingService {
    pub preparation: Option<Arc<lycoris_session_assets::preparation_service::Service>>,
    state: Mutex<LoadingState>,
    signal: Condvar,
    stop: AtomicBool,
    /// Whether preparations also build mip chains, as the texture filtering
    /// in use would at upload.
    mip_chains: AtomicBool,
    /// The device the presenter uploads to, once it has shown one, so
    /// upscaled pictures are staged for it as they are prepared.
    upload_device: Mutex<Option<wgpu::Device>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl LoadingService {
    /// The service with no thread and no source: the queue, the two caches and
    /// the byte budget, which is everything but the reading.
    ///
    /// [`Self::spawn`] is this plus the coordinator thread. Keeping the two
    /// apart is what lets the queueing, keying and eviction rules be exercised
    /// without a game path.
    fn idle() -> Arc<Self> {
        Arc::new(Self {
            preparation: lycoris_session_assets::preparation_service::Config::from_environment()
                .map(lycoris_session_assets::preparation_service::Service::new),
            state: Mutex::new(LoadingState {
                packages: BTreeMap::new(),
                aliases: BTreeMap::new(),
                maps: BTreeMap::new(),
                discovered_maps: std::collections::BTreeSet::new(),
                queue: std::collections::VecDeque::new(),
                stats: LoadingStats::default(),
                traced_known_requests: [0; 5],
                last_used: BTreeMap::new(),
                use_clock: 0,
                evict_clock: 0,
                idle_clock: 0,
                shown_maps: std::collections::BTreeSet::new(),
                closed: false,
                source_failure: None,
            }),
            signal: Condvar::new(),
            stop: AtomicBool::new(false),
            mip_chains: AtomicBool::new(false),
            upload_device: Mutex::new(None),
            thread: Mutex::new(None),
        })
    }

    /// `build` is accepted for the caller's symmetry with the session; the
    /// resolver keys the datacenter by disk file, which needs no build.
    pub fn spawn(game_path: PathBuf, _build: GameBuild) -> Arc<Self> {
        let service = Self::idle();
        let worker = Arc::clone(&service);
        let handle = std::thread::Builder::new()
            .name("lycoris-loading".to_owned())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    Arc::clone(&worker).run(game_path)
                }));
                if let Some(preparation) = &worker.preparation {
                    preparation.close(if result.is_err() {
                        "map preparation worker panicked"
                    } else {
                        "map preparation worker stopped"
                    });
                }
                if let Ok(mut state) = worker.state.lock() {
                    state.closed = true;
                    if result.is_err() {
                        state.source_failure = Some("loading worker panicked".to_owned());
                    }
                }
                worker.signal.notify_all();
            })
            .ok();
        if handle.is_none()
            && let Ok(mut state) = service.state.lock()
        {
            state.closed = true;
            state.source_failure = Some("loading worker could not start".to_owned());
            if let Some(preparation) = &service.preparation {
                preparation.close("map preparation worker could not start");
            }
        }
        if let Ok(mut slot) = service.thread.lock() {
            *slot = handle;
        }
        service
    }

    pub fn request(&self, entity: u32, disk: DiskIndex, selector: Option<u8>) {
        let key = PackageKey {
            disk: disk.0,
            selector,
        };
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.closed || state.packages.contains_key(&key) || state.aliases.contains_key(&key) {
            if admission_trace::enabled() {
                let known = state.aliases.get(&key).copied().unwrap_or(key);
                let (state_index, state_name) = match state.packages.get(&known) {
                    Some(PackageState::Pending) => (0, "pending"),
                    Some(PackageState::Ready { .. }) => (1, "ready"),
                    Some(PackageState::Unavailable { .. }) => (2, "unavailable"),
                    None if state.closed => (3, "closed"),
                    None => (4, "absent"),
                };
                let report = admission_trace::sample_repetition(
                    &mut state.traced_known_requests[state_index],
                );
                let count = state.traced_known_requests[state_index];
                drop(state);
                if report {
                    admission_trace::record(
                        "loading",
                        &format!(
                            "repeated {state_name} requests count={count}; latest entity {entity} disk {} selector {:?}; no new admission",
                            disk.0, key.selector
                        ),
                    );
                }
            }
            return;
        }
        state.packages.insert(key, PackageState::Pending);
        state.queue.push_back(Job::Package { entity, key });
        state.stats.requested = state.stats.requested.saturating_add(1);
        let requested = state.stats.requested;
        let queued = state.queue.len();
        drop(state);
        admission_trace::record(
            "loading",
            &format!(
                "request entity {entity} disk {} selector {:?} queued (requested {requested}, \
                 queue {queued})",
                disk.0, key.selector
            ),
        );
        self.signal.notify_all();
    }

    pub fn get(&self, disk: DiskIndex, selector: Option<u8>) -> Option<PackageState> {
        let key = PackageKey {
            disk: disk.0,
            selector,
        };
        let mut state = self.state.lock().ok()?;
        let key = state.aliases.get(&key).copied().unwrap_or(key);
        let entry = state.packages.get(&key).cloned();
        if matches!(entry, Some(PackageState::Ready { .. })) {
            state.touch(CacheKey::Package(key));
        }
        entry
    }

    /// Record the map ids `PreparedEvent`'s dependency list named, before the
    /// first Run. A later request for a map outside this set is an unexpected
    /// dependency, an explicit buffering state and a gate failure, so it is
    /// counted and named rather than served silently.
    pub fn discover_maps(&self, maps: &[u32]) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        for map in maps {
            state.discovered_maps.insert(*map);
        }
    }

    fn preload_maps(&self, maps: &[u32], controls: EnvironmentControls) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.closed {
            return;
        }
        let mut pending = Vec::new();
        for &map in maps {
            state.discovered_maps.insert(map);
            let key = MapKey {
                map,
                revision: controls.revision(),
            };
            if state.maps.contains_key(&key) {
                continue;
            }
            state.maps.insert(key, MapState::Pending);
            state.stats.maps_requested = state.stats.maps_requested.saturating_add(1);
            pending.push(key);
        }
        // Retain at most four decoded results until validation, rather than
        // accumulating a whole dependency graph outside cache accounting.
        for keys in pending.chunks(4) {
            state.queue.push_back(Job::MapBatch {
                keys: keys.to_vec(),
                controls,
            });
        }
        drop(state);
        self.signal.notify_all();
    }

    /// Ask for one map archive, structurally prepared under `controls`.
    ///
    /// Returns the cache key **and** whether preparation had named this map, so
    /// the caller states the undiscovered case in the picture it is building
    /// rather than only in a counter. Idempotent per key: a second request for
    /// a `(map, revision)` already known is not a second read. Day-frame
    /// changes keep this revision and are evaluated from the ready entry.
    pub fn request_map(&self, map: u32, controls: EnvironmentControls) -> (MapKey, bool) {
        let key = MapKey {
            map,
            revision: controls.revision(),
        };
        let Ok(mut state) = self.state.lock() else {
            return (key, true);
        };
        let discovered = state.discovered_maps.contains(&map);
        if state.closed || state.maps.contains_key(&key) {
            return (key, discovered);
        }
        state.maps.insert(key, MapState::Pending);
        state.queue.push_back(Job::Map { key, controls });
        state.stats.maps_requested = state.stats.maps_requested.saturating_add(1);
        if !discovered {
            state.stats.maps_undiscovered = state.stats.maps_undiscovered.saturating_add(1);
        }
        drop(state);
        self.signal.notify_all();
        (key, discovered)
    }

    /// Say that a picture shows this map, or is fading to it: its upscaled
    /// pictures are staged for the GPU, now if it is ready and as it is
    /// prepared if not. A map only prepared ahead is not staged, so it holds
    /// no second copy of its pictures.
    pub fn stage_map(&self, key: MapKey) {
        if crate::upscaled::active().is_none() {
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.closed || !state.shown_maps.insert(key) {
            return;
        }
        let Some(MapState::Ready(scene)) = state.maps.get(&key) else {
            return;
        };
        if needs_upscaled(scene) {
            // Prepared ahead with the disc's own pictures: it waits again,
            // briefly, for its upscaled ones.
            let scene = Arc::clone(scene);
            state.stats.active_bytes = state.stats.active_bytes.saturating_sub(scene.bytes);
            state.maps.insert(key, MapState::Pending);
            state.queue.push_front(Job::UpscaleMap { key, scene });
        } else {
            state.queue.push_front(Job::StageMap { key });
        }
        drop(state);
        self.signal.notify_all();
    }

    /// Copy `materials`' upscaled pictures for the GPU, when the presenter
    /// has shown the device it uploads to.
    fn stage(&self, materials: &crate::materials::PreparedMaterials) {
        let device = self
            .upload_device
            .lock()
            .ok()
            .and_then(|device| device.clone());
        if let Some(device) = device {
            materials.stage_uploads(&device);
        }
    }

    pub fn map(&self, key: MapKey) -> Option<MapState> {
        let mut state = self.state.lock().ok()?;
        let entry = state.maps.get(&key).cloned();
        if matches!(entry, Some(MapState::Ready(_))) {
            state.touch(CacheKey::Map(key));
        }
        entry
    }

    /// File one finished map job: the cache entry, the counters and the bytes
    /// it now holds against the one budget.
    fn complete_map(&self, key: MapKey, outcome: io::Result<PreparedMapScene>) {
        self.file_map(key, outcome, true);
    }

    /// [`Self::complete_map`]; `hold` keeps back a map a picture is waiting
    /// to show until it has its upscaled pictures.
    fn file_map(&self, key: MapKey, outcome: io::Result<PreparedMapScene>, hold: bool) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.closed || self.stop.load(Ordering::Acquire) {
            return;
        }
        match outcome {
            Ok(scene) => {
                let scene = Arc::new(scene);
                // A picture asked to show it while it was being prepared
                // without its upscaled pictures: it is held back for them.
                if hold && state.shown_maps.contains(&key) && needs_upscaled(&scene) {
                    state.queue.push_front(Job::UpscaleMap { key, scene });
                    drop(state);
                    self.signal.notify_all();
                    return;
                }
                let bytes = scene.bytes;
                state.maps.insert(key, MapState::Ready(scene));
                state.touch(CacheKey::Map(key));
                // A picture asked to show it while it was being prepared.
                if state.shown_maps.contains(&key) {
                    state.queue.push_front(Job::StageMap { key });
                }
                state.stats.maps_loaded = state.stats.maps_loaded.saturating_add(1);
                state.stats.active_bytes = state.stats.active_bytes.saturating_add(bytes);
                state.stats.peak_bytes = state.stats.peak_bytes.max(state.stats.active_bytes);
                admission_trace::record("loading", &format!("map {} ready", key.map));
                crate::metrics::cadence_probe::preparation("map_visual_ready", || {
                    format!("{},{bytes}", key.map)
                });
            }
            Err(error) => {
                let reason = format!("map {}: {error}", key.map);
                state.maps.insert(
                    key,
                    MapState::Unavailable {
                        reason: reason.clone(),
                    },
                );
                state.stats.maps_failed = state.stats.maps_failed.saturating_add(1);
                admission_trace::record("loading", &format!("map {} error: {reason}", key.map));
            }
        }
    }

    /// Why the coordinator could not open the game source, if that is why it
    /// stopped. `None` while the source is open.
    pub fn source_failure(&self) -> Option<String> {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.source_failure.clone())
    }

    pub fn stats(&self) -> LoadingStats {
        self.state
            .lock()
            .map(|state| {
                let mut stats = LoadingStats {
                    queued: state.queue.len(),
                    ..state.stats
                };
                for prepared in state.prepared_materials() {
                    stats.material_bytes = stats
                        .material_bytes
                        .saturating_add(prepared.retained_bytes());
                    stats.material_pixels = stats.material_pixels.saturating_add(prepared.pixels());
                    stats.materials_decoded = stats
                        .materials_decoded
                        .saturating_add(prepared.stats().decoded);
                    stats.materials_deferred = stats
                        .materials_deferred
                        .saturating_add(prepared.stats().deferred);
                }
                stats
            })
            .unwrap_or_default()
    }

    /// Evict down to `budget` as one picture is prepared.
    pub fn evict_unreferenced(&self, budget: usize) {
        self.evict(budget, true);
    }

    /// Evict down to `budget`; `picture` when the caller is preparing one,
    /// which is what ends a pass of [`LoadingState::evict_idle`].
    fn evict(&self, budget: usize, picture: bool) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let upscaled = crate::upscaled::active().is_some();
        // Upscaled pictures have room of their own, sized to the machine.
        let budget = if upscaled {
            budget.saturating_add(crate::upscaled::budgets().loader_bytes)
        } else {
            budget
        };
        if state.stats.active_bytes <= budget {
            // A picture ends a pass whether or not anything is evicted, so
            // what it did not ask for is idle to the next reclaim.
            if picture {
                state.end_pass();
            }
            return;
        }
        if upscaled {
            // Jobs that finish with no picture between them (a load, a run
            // of predicted maps) are let past the budget by half of it and
            // no further: beyond that the loader's call ends a pass too.
            let picture = picture || state.stats.active_bytes > budget.saturating_add(budget / 2);
            state.evict_idle(budget, picture);
            return;
        }
        let evictable: Vec<PackageKey> = state
            .packages
            .iter()
            .filter_map(|(key, entry)| match entry {
                PackageState::Ready {
                    bytes,
                    prepared_materials,
                    ..
                } if package_unreferenced(bytes, prepared_materials.as_ref()) => Some(*key),
                _ => None,
            })
            .collect();
        for key in evictable {
            if state.stats.active_bytes <= budget {
                break;
            }
            state.remove_package(key);
        }
        // Prepared maps share the one budget and the one rule: an entry a
        // packet still references is never evicted, because the packet holds
        // the only other `Arc`.
        let evictable: Vec<MapKey> = state
            .maps
            .iter()
            .filter_map(|(key, entry)| match entry {
                MapState::Ready(scene) if map_unreferenced(scene) => Some(*key),
                _ => None,
            })
            .collect();
        for key in evictable {
            if state.stats.active_bytes <= budget {
                break;
            }
            state.remove_map(key);
        }
    }

    pub fn close(&self) {
        if let Some(service) = &self.preparation {
            service.close("loading coordinator closed");
        }
        if let Ok(mut state) = self.state.lock() {
            // Serialize cancellation with Ready commits. A commit either
            // completed before close acquired this lock or observes closed.
            self.stop.store(true, Ordering::Release);
            state.closed = true;
            state.queue.clear();
        } else {
            self.stop.store(true, Ordering::Release);
        }
        self.signal.notify_all();
        if let Ok(mut slot) = self.thread.lock()
            && let Some(handle) = slot.take()
        {
            let _ = handle.join();
        }
    }

    fn run(self: Arc<Self>, game_path: PathBuf) {
        // A folder and a disc image are opened by the same call; which one this
        // is, and which check refused it, is what the reason has to say, so the
        // path is named beside the reader's own error.
        let source = match open_source(&game_path, DEFAULT_READ_LIMIT) {
            Ok(source) => source,
            Err(error) => {
                if let Some(service) = &self.preparation {
                    service.close(&error.to_string());
                }
                let reason = format!(
                    "loading service could not open game source {}: {error}",
                    game_path.display()
                );
                eprintln!("loading.source-unavailable: {reason}");
                if let Ok(mut state) = self.state.lock() {
                    state.closed = true;
                    state.source_failure = Some(reason.clone());
                    state.packages.insert(
                        PackageKey {
                            disk: u32::MAX,
                            selector: None,
                        },
                        PackageState::Unavailable { reason },
                    );
                }
                return;
            }
        };
        let source_revision = match source.revision() {
            Ok(revision) => revision,
            Err(error) => {
                if let Some(service) = &self.preparation {
                    service.close(&error.to_string());
                }
                return;
            }
        };
        if let Some(service) = &self.preparation {
            if let Err(error) =
                service.bind_source(lycoris_session_assets::preparation_service::source_key(
                    &format!("{source_revision:?}"),
                ))
            {
                service.close(&error.to_string());
                return;
            }
        }
        let mut resolver = PackageResolver::new();
        loop {
            if self.stop.load(Ordering::Acquire) {
                return;
            }

            if let Some(service) = &self.preparation {
                let idle = self.state.lock().is_ok_and(|s| s.queue.is_empty());
                if let Some(job) = service.take(idle) {
                    self.prepare_cpu_map(source.as_ref(), &source_revision, job);
                    continue;
                }
            }
            let next = {
                let Ok(mut state) = self.state.lock() else {
                    return;
                };
                match state.queue.pop_front() {
                    Some(next) => Some(next),
                    None => {
                        let _ = self.signal.wait_timeout(state, Duration::from_millis(20));
                        None
                    }
                }
            };
            let Some(job) = next else {
                continue;
            };
            match job {
                Job::Package { entity, key } => {
                    let outcome = resolver
                        .load(source.as_ref(), entity, DiskIndex(key.disk), key.selector)
                        .and_then(|(address, bytes)| {
                            let bytes = Arc::new(bytes);
                            let prepared = self.prepare_materials(
                                crate::materials::PreparedMaterialSource::Entity(Arc::clone(
                                    &bytes,
                                )),
                                true,
                            )?;
                            Ok((address, bytes, prepared))
                        });
                    if self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    let Ok(mut state) = self.state.lock() else {
                        return;
                    };
                    if state.closed || self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    match outcome {
                        Ok((address, bytes, prepared_materials)) => {
                            let length = bytes.len().saturating_add(
                                prepared_materials
                                    .as_ref()
                                    .map_or(0, |prepared| prepared.cache_bytes()),
                            );

                            let resolved = match (key.selector, entry_of_address(&address)) {
                                (None, Some(entry)) => PackageKey {
                                    disk: key.disk,
                                    selector: Some(entry),
                                },
                                _ => key,
                            };
                            if resolved != key {
                                state.packages.remove(&key);
                                state.aliases.insert(key, resolved);
                            }
                            let fresh = !matches!(
                                state.packages.get(&resolved),
                                Some(PackageState::Ready { .. })
                            );
                            if fresh {
                                state.packages.insert(
                                    resolved,
                                    PackageState::Ready {
                                        address,
                                        bytes,
                                        prepared_materials,
                                    },
                                );
                                state.stats.active_bytes =
                                    state.stats.active_bytes.saturating_add(length);
                                state.stats.peak_bytes =
                                    state.stats.peak_bytes.max(state.stats.active_bytes);
                                state.touch(CacheKey::Package(resolved));
                            }
                            state.stats.loaded = state.stats.loaded.saturating_add(1);
                            let loaded = state.stats.loaded;
                            if admission_trace::enabled() {
                                let alias = if resolved == key {
                                    String::new()
                                } else {
                                    format!(" (alias of selector {:?})", key.selector)
                                };
                                admission_trace::record(
                                    "loading",
                                    &format!(
                                        "ready entity {entity} disk {} selector {:?}{alias} \
                                         (loaded {loaded})",
                                        resolved.disk, resolved.selector
                                    ),
                                );
                            }
                        }
                        Err(error) => {
                            let disk = key.disk;
                            admission_trace::record(
                                "loading",
                                &format!(
                                    "unavailable entity {entity} disk {disk} selector {:?}: \
                                     {error}",
                                    key.selector
                                ),
                            );
                            state.packages.insert(
                                key,
                                PackageState::Unavailable {
                                    reason: format!(
                                        "entity {entity} (disk {disk}, model {}): {error}",
                                        key.model()
                                    ),
                                },
                            );
                            state.stats.failed = state.stats.failed.saturating_add(1);
                        }
                    }
                }
                Job::Map { key, controls } => {
                    if self
                        .state
                        .lock()
                        .is_ok_and(|s| matches!(s.maps.get(&key), Some(MapState::Ready(_))))
                    {
                        continue;
                    }
                    // A map only prepared ahead keeps the disc's own
                    // pictures until a picture asks to show it.
                    let shown = self
                        .state
                        .lock()
                        .is_ok_and(|state| state.shown_maps.contains(&key));
                    let outcome =
                        prepare_map_scene(source.as_ref(), key, &controls).and_then(|mut scene| {
                            scene.prepared_materials = self.prepare_materials(
                                crate::materials::PreparedMaterialSource::Map(Arc::clone(
                                    &scene.prepared,
                                )),
                                shown,
                            )?;
                            scene.bytes = scene.bytes.saturating_add(
                                scene
                                    .prepared_materials
                                    .as_ref()
                                    .map_or(0, |prepared| prepared.cache_bytes()),
                            );
                            Ok(scene)
                        });
                    if self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    // A map a picture is already waiting to show is staged
                    // before it is filed, so its first upload finds it so.
                    if shown
                        && let Ok(scene) = &outcome
                        && let Some(materials) = &scene.prepared_materials
                    {
                        self.stage(materials);
                    }
                    self.complete_map(key, outcome);
                }
                Job::UpscaleMap { key, scene } => {
                    // What the prediction decoded is kept: only the cache is
                    // read ([`needs_upscaled`]: it has its materials).
                    let upscaled = scene
                        .prepared_materials
                        .as_deref()
                        .and_then(|materials| self.upscale_prepared(materials));
                    if self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    // With no cache to read, it is shown with the pictures it
                    // had.
                    let materials = upscaled.or_else(|| scene.prepared_materials.clone());
                    let held = |materials: &Option<Arc<crate::materials::PreparedMaterials>>| {
                        materials
                            .as_ref()
                            .map_or(0, |materials| materials.cache_bytes())
                    };
                    let upscaled = PreparedMapScene {
                        map: scene.map,
                        revision: scene.revision,
                        prepared: Arc::clone(&scene.prepared),
                        bytes: scene
                            .bytes
                            .saturating_sub(held(&scene.prepared_materials))
                            .saturating_add(held(&materials)),
                        prepared_materials: materials,
                        lights: scene.lights.clone(),
                        hidden_nodes: scene.hidden_nodes.clone(),
                        notes: scene.notes.clone(),
                    };
                    drop(scene);
                    self.file_map(key, Ok(upscaled), false);
                }
                Job::StageMap { key } => {
                    let materials =
                        self.state
                            .lock()
                            .ok()
                            .and_then(|state| match state.maps.get(&key) {
                                Some(MapState::Ready(scene)) => scene.prepared_materials.clone(),
                                _ => None,
                            });
                    if let Some(materials) = materials {
                        self.stage(&materials);
                    }
                }
                Job::MapBatch { keys, controls } => {
                    // These maps remain private until validation. Charge their
                    // material pixels against the same budget as ready maps.
                    let mut unpublished_bytes = 0usize;
                    let mut unpublished_pixels = 0usize;
                    let results =
                        prepare_validated_map_batch(source.as_ref(), &keys, |source, key| {
                            if self.stop.load(Ordering::Acquire) {
                                return Err(io::Error::new(
                                    io::ErrorKind::Interrupted,
                                    "visual preparation cancelled",
                                ));
                            }
                            let mut scene = prepare_map_scene_with(
                                source,
                                key,
                                &controls,
                                lycoris_assets::map_archive::PreparedMapArchive::load_in_session,
                            )?;
                            scene.prepared_materials = self.prepare_materials_with_pending(
                                crate::materials::PreparedMaterialSource::Map(Arc::clone(
                                    &scene.prepared,
                                )),
                                unpublished_bytes,
                                unpublished_pixels,
                                false,
                            )?;
                            if let Some(materials) = &scene.prepared_materials {
                                unpublished_bytes =
                                    unpublished_bytes.saturating_add(materials.native_bytes());
                                unpublished_pixels =
                                    unpublished_pixels.saturating_add(materials.pixels());
                            }
                            scene.bytes = scene.bytes.saturating_add(
                                scene
                                    .prepared_materials
                                    .as_ref()
                                    .map_or(0, |materials| materials.cache_bytes()),
                            );
                            Ok(scene)
                        });
                    if self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    match results {
                        Ok(results) => {
                            for (key, outcome) in keys.into_iter().zip(results) {
                                self.complete_map(key, outcome);
                            }
                        }
                        Err(error) => {
                            for key in keys {
                                self.complete_map(
                                    key,
                                    Err(io::Error::new(error.kind(), error.to_string())),
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// Prepare `source`'s pictures: with the upscaled ones in their place
    /// when `upscale` and a cache is in use.
    fn prepare_materials(
        &self,
        source: crate::materials::PreparedMaterialSource,
        upscale: bool,
    ) -> io::Result<Option<Arc<crate::materials::PreparedMaterials>>> {
        self.prepare_materials_with_pending(source, 0, 0, upscale)
    }

    fn prepare_cpu_map(
        &self,
        source: &dyn AssetSource,
        revision: &lycoris_formats::revision::SourceRevision,
        job: lycoris_session_assets::preparation_service::Job,
    ) {
        let Some(service) = &self.preparation else {
            return;
        };
        let map = job.map();
        let outcome = (|| -> io::Result<_> {
            let validate = || -> io::Result<()> {
                // A modded source's files on disk are its base's.
                match revision.base() {
                    lycoris_formats::revision::SourceRevision::Iso(file) => file.validate(),
                    lycoris_formats::revision::SourceRevision::Folder { files, .. } => {
                        for (_, file) in files
                            .iter()
                            .filter(|(disk, _)| disk.0 == 5 || disk.0 == map + 206)
                        {
                            file.validate()?;
                        }
                        Ok(())
                    }
                    // `base()` never answers a modded revision.
                    lycoris_formats::revision::SourceRevision::Modded { .. } => Ok(()),
                }
            };
            validate()?;
            let archive = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
                source, map, MAP_LIMIT,
            )?;
            service.trace(
                "read-done",
                map,
                archive.as_ref().map_or(0, |a| a.bytes().len()) as u64,
            );
            let (bundle, report) =
                lycoris_session_assets::map_preparation::PreparedMapBundle::prepare(
                    map,
                    archive.as_ref(),
                    &mut || job.cancelled() || self.stop.load(Ordering::Acquire),
                )?;
            bundle.validate(&report)?;
            service.trace("decode-done", map, bundle.retained_bytes() as u64);
            validate()?;
            // Reuse this very archive for visual preparation. Day/time samples
            // remain picture-owned; only structural controls enter this key.
            if !job.cancelled()
                && let Some(archive) = &archive
            {
                let controls = playback_map_controls(0);
                let key = MapKey {
                    map,
                    revision: controls.revision(),
                };
                let needs = self
                    .state
                    .lock()
                    .is_ok_and(|s| !matches!(s.maps.get(&key), Some(MapState::Ready(_))));
                if needs {
                    let scene = prepare_map_scene_from_archive(archive, key, &controls).and_then(
                        |mut scene| {
                            scene.prepared_materials = self.prepare_materials(
                                crate::materials::PreparedMaterialSource::Map(
                                    scene.prepared.clone(),
                                ),
                                false,
                            )?;
                            scene.bytes += scene
                                .prepared_materials
                                .as_ref()
                                .map_or(0, |m| m.retained_bytes());
                            Ok(scene)
                        },
                    );
                    if !job.cancelled() {
                        match scene {
                            Ok(scene) => {
                                self.complete_map(key, Ok(scene));
                                service.trace("visual-cpu-ready", map, 0);
                            }
                            Err(error) => {
                                service.trace("visual-preparation-failed", map, 0);
                                // An unused prediction cannot poison startup
                                // or another map. An existing visual consumer
                                // still receives its ordinary named failure.
                                if self.state.lock().is_ok_and(|s| {
                                    matches!(s.maps.get(&key), Some(MapState::Pending))
                                }) {
                                    self.complete_map(key, Err(error));
                                }
                            }
                        }
                        self.evict(PACKAGE_CACHE_BYTES, false);
                    }
                }
            }
            validate()?;
            Ok(bundle)
        })();
        service.finish(job, outcome);
    }

    fn prepare_materials_with_pending(
        &self,
        source: crate::materials::PreparedMaterialSource,
        unpublished_bytes: usize,
        unpublished_pixels: usize,
        upscale: bool,
    ) -> io::Result<Option<Arc<crate::materials::PreparedMaterials>>> {
        use crate::materials::{PredecodeLimits, PreparedMaterials};
        // The disc's own images keep their own limits, counted as the disc
        // has them; upscaled pictures have an allowance beside it.
        let mut limits = PredecodeLimits::default();
        let replacements = crate::upscaled::active().filter(|_| upscale);
        let mut upscaled_held = 0usize;
        limits.max_bytes = limits.max_bytes.saturating_sub(unpublished_bytes);
        limits.max_pixels = limits.max_pixels.saturating_sub(unpublished_pixels);
        // Chains built here are what the upload would build; a library whose
        // mode differs ignores them or builds its own.
        limits.mip_chains = self.mip_chains.load(Ordering::Relaxed);
        // Texture headers only: what this source would pre-decode in full.
        let need = PreparedMaterials::estimate(&source);
        {
            let mut state = self
                .state
                .lock()
                .map_err(|_| io::Error::other("material preparation: loader lock poisoned"))?;
            let (packages, maps) = state.reclaim_predecode(limits, need);
            if (packages, maps) != (0, 0) && std::env::var_os("LYCORIS_LAYOUT_PROBE").is_some() {
                eprintln!(
                    "MATERIALRECLAIM need_pixels={} need_bytes={} evicted_packages={packages} \
                     evicted_maps={maps}",
                    need.0, need.1
                );
            }
            if replacements.is_some() {
                // What this source's pictures would add at most: sixteen
                // times its texels and their chain, held twice.
                let wanted = need.0.saturating_mul(16 * 4 * 8) / 3;
                state.reclaim_upscaled(crate::upscaled::budgets().loader_bytes, wanted);
            }
            for prepared in state.prepared_materials() {
                limits.max_bytes = limits.max_bytes.saturating_sub(prepared.native_bytes());
                limits.max_pixels = limits.max_pixels.saturating_sub(prepared.pixels());
                upscaled_held = upscaled_held.saturating_add(prepared.upscaled_bytes());
            }
        }
        if self.stop.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "material preparation cancelled",
            ));
        }
        if limits.max_bytes < PreparedMaterials::empty_retained_bytes() {
            return Ok(None);
        }
        let kind = match source {
            crate::materials::PreparedMaterialSource::Map(_) => "map",
            crate::materials::PreparedMaterialSource::Entity(_) => "package",
        };
        let mut prepared =
            PreparedMaterials::prepare(source, limits, || self.stop.load(Ordering::Acquire))?;
        if std::env::var_os("LYCORIS_LAYOUT_PROBE").is_some() {
            // What the shared budget left this preparation, and what it
            // deferred to the presentation thread for want of it.
            eprintln!(
                "MATERIALPREP {kind} {:?} pixels_left={} bytes_left={}",
                prepared.stats(),
                limits.max_pixels,
                limits.max_bytes
            );
        }
        // Draw the upscaled picture the cache holds for each image, while
        // the machine's allowance has room for it.
        if let Some(cache) = replacements {
            let allowance = crate::upscaled::budgets()
                .loader_bytes
                .saturating_sub(upscaled_held);
            let (replaced, left) = prepared.replace_from(&cache, allowance);
            report_kept(kind, replaced, left, allowance);
            // A model is prepared because something draws it, so it is
            // staged for the GPU here. A map may be prepared on a prediction
            // and never shown: it is staged when a picture asks to show it
            // ([`Self::stage_map`]).
            if kind == "package" {
                self.stage(&prepared);
            }
        }
        Ok(Some(Arc::new(prepared)))
    }

    /// A map prepared ahead with the disc's own pictures, given its
    /// upscaled ones and staged for the GPU: its decoded images are shared,
    /// so only the cache is read. `None` when there is no cache in use or the
    /// cache was asked already.
    fn upscale_prepared(
        &self,
        materials: &crate::materials::PreparedMaterials,
    ) -> Option<Arc<crate::materials::PreparedMaterials>> {
        let cache = crate::upscaled::active()?;
        let mut copy = materials.copy_for_upscaling()?;
        let loader_bytes = crate::upscaled::budgets().loader_bytes;
        let held = {
            let mut state = self.state.lock().ok()?;
            // As for a preparation: sixteen times its texels and their
            // chain, held twice.
            let wanted = materials.pixels().saturating_mul(16 * 4 * 8) / 3;
            state.reclaim_upscaled(loader_bytes, wanted);
            state
                .prepared_materials()
                .map(|prepared| prepared.upscaled_bytes())
                .sum::<usize>()
        };
        let allowance = loader_bytes.saturating_sub(held);
        let (replaced, left) = copy.replace_from(&cache, allowance);
        report_kept("map", replaced, left, allowance);
        self.stage(&copy);
        Some(Arc::new(copy))
    }
}

/// Say, in a playtest, that a source keeps `left` pictures at original size.
fn report_kept(kind: &str, replaced: usize, left: usize, allowance: usize) {
    if left != 0 && crate::playtest_log::status().is_some() {
        eprintln!(
            "upscaled textures: a {kind} keeps {left} of {} picture(s) at original size, {} MiB \
             of the allowance being free",
            replaced + left,
            allowance / (1024 * 1024)
        );
    }
}

/// The cache itself holds the bytes and, optionally, a second source pin in
/// PreparedMaterials. Any other byte or preparation owner makes it active.
fn package_unreferenced(
    bytes: &Arc<Vec<u8>>,
    prepared: Option<&Arc<crate::materials::PreparedMaterials>>,
) -> bool {
    match prepared {
        Some(prepared) => Arc::strong_count(bytes) == 2 && Arc::strong_count(prepared) == 1,
        None => Arc::strong_count(bytes) == 1,
    }
}

/// Whether a cache is in use and this map's pictures were prepared without
/// asking it: a map prepared ahead of any picture showing it.
fn needs_upscaled(scene: &PreparedMapScene) -> bool {
    crate::upscaled::active().is_some()
        && scene
            .prepared_materials
            .as_ref()
            .is_some_and(|materials| !materials.sought_upscaled())
}

fn map_unreferenced(scene: &Arc<PreparedMapScene>) -> bool {
    Arc::strong_count(scene) == 1
        && match &scene.prepared_materials {
            Some(prepared) => {
                Arc::strong_count(prepared) == 1 && Arc::strong_count(&scene.prepared) == 2
            }
            None => Arc::strong_count(&scene.prepared) == 1,
        }
}

/// Read and prepare one map archive on the loading service's own thread.
///
/// `map_view::prepare_map` is the Maps workspace's preparation, unchanged:
/// terrain groups and their attachments, authored `TGIL` lights, the
/// engine-state ambient at this day frame, the `RLF2` chain the shadow plane is
/// queried against, and the slot-2 entry script's resolved hide list. The light
/// manager and the hide list are built here as well, so an upload on the main
/// thread does no map work at all.
///
/// A map whose scene chain `transform::evaluate_tree` refuses is an
/// `Unavailable` with the offending node pair named (`map_view`'s
/// `submission_blocker`), not a panic and not a scene drawn without it.
fn prepare_map_scene(
    source: &dyn AssetSource,
    key: MapKey,
    controls: &EnvironmentControls,
) -> io::Result<PreparedMapScene> {
    prepare_map_scene_with(
        source,
        key,
        controls,
        lycoris_assets::map_archive::PreparedMapArchive::load,
    )
}

fn prepare_validated_map_batch<T>(
    source: &dyn AssetSource,
    keys: &[MapKey],
    mut prepare: impl FnMut(&dyn AssetSource, MapKey) -> io::Result<T>,
) -> io::Result<Vec<io::Result<T>>> {
    if keys.len() > 4 {
        return Err(io::Error::other("visual map batch exceeds four-map bound"));
    }
    let revision = source.revision()?;
    let results = keys.iter().map(|&key| prepare(source, key)).collect();
    source.validate_revision(&revision)?;
    Ok(results)
}

fn prepare_map_scene_with(
    source: &dyn AssetSource,
    key: MapKey,
    controls: &EnvironmentControls,
    read: fn(
        &dyn AssetSource,
        u32,
        usize,
    ) -> io::Result<Option<lycoris_assets::map_archive::PreparedMapArchive>>,
) -> io::Result<PreparedMapScene> {
    let archive = read(source, key.map, MAP_LIMIT)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "get map file number addresses no archive for map {} (ids below 1000 only, debug)",
                key.map
            ),
        )
    })?;
    prepare_map_scene_from_archive(&archive, key, controls)
}

fn prepare_map_scene_from_archive(
    archive: &lycoris_assets::map_archive::PreparedMapArchive,
    key: MapKey,
    controls: &EnvironmentControls,
) -> io::Result<PreparedMapScene> {
    // Entry-script inspection collects every named hide, including conditional
    // branches. A live session evaluates those branches in the interpreter and
    // supplies only the visibility commands it actually executed.
    let live_controls = EnvironmentControls {
        script_visibility: lycoris_render::map_scene::ScriptVisibility::Ignore,
        ..*controls
    };
    let prepared = crate::map_view::prepare(archive, &live_controls, MAP_LIMIT)?;
    if let Some(reason) = &prepared.blocked {
        return Err(io::Error::other(reason.clone()));
    }
    let (lights, mut notes) = crate::map_view::map_lights(&prepared, None);
    let hidden_nodes = prepared.script_hidden_nodes();
    if !hidden_nodes.is_empty() {
        notes.push(crate::map_view::hidden_nodes_note(&hidden_nodes));
    }
    for row in &prepared.unsupported {
        notes.push(format!("map {}: {row}", key.map));
    }
    let bytes = prepared.retained_bytes();
    Ok(PreparedMapScene {
        map: key.map,
        revision: key.revision,
        prepared: Arc::new(prepared),
        prepared_materials: None,
        lights,
        hidden_nodes,
        notes,
        bytes,
    })
}

/// Turns an entity id into the VFS address its model chain lives at.
///
/// `catalog::model_index` builds `{disk}#0.{slot}/1~0` from the datacenter's
/// kind-0 region entries, and this walks the same table for one entity so the
/// playback path and the Models browser can never address a package
/// differently.
struct PackageResolver {
    centre: Option<lycoris_formats::datacenter::DataCenter>,
}

impl PackageResolver {
    fn new() -> Self {
        Self { centre: None }
    }

    fn load(
        &mut self,
        source: &dyn AssetSource,
        entity: u32,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<(String, Vec<u8>)> {
        // The datacenter region walk is keyed by the **global** entity id
        // (`datacenter::entity_lookup` recovers group and slot from it);
        // `catalog::classify`'s `id_in_category` names a slot and no group,
        // so for groups 1..4 it addressed another character's table and the
        // walk refused with "Kods span outside external region". Starting
        // from the disk file, `regions_of_disk` derives the right key.
        let size = source.size(disk)?;
        let centre = match &mut self.centre {
            Some(centre) => centre,
            None => {
                self.centre = Some(lycoris_formats::datacenter::DataCenter::load(
                    source,
                    PACKAGE_LIMIT,
                )?);
                self.centre
                    .as_mut()
                    .ok_or_else(|| io::Error::other("datacenter index missing after load"))?
            }
        };

        let entries = centre
            .regions_of_disk(disk, size)?
            .into_iter()
            .find(|region| region.kind == 0)
            .map(|region| region.entries)
            .unwrap_or_default();
        let slot = match selector {
            Some(selector) => entries
                .into_iter()
                .find(|entry| entry.slot == usize::from(selector) && entry.bytes != 0)
                .map(|entry| entry.slot),
            None => entries
                .into_iter()
                .find(|entry| entry.bytes != 0)
                .map(|entry| entry.slot),
        }
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                match selector {
                    Some(selector) => format!(
                        "character {entity} (disk {}) has no non-empty kind-0 entry {selector}, the model opcode 0x20 selected",
                        disk.0
                    ),
                    None => format!(
                        "character {entity} (disk {}) has no non-empty kind-0 model region",
                        disk.0
                    ),
                },
            )
        })?;
        let address = format!("{}#0.{slot}/1~0", disk.0);
        let bytes = lycoris_formats::vfs::Vfs::new(source, PACKAGE_LIMIT)
            .read(&address.parse().map_err(io::Error::other)?)?;
        Ok((address, bytes))
    }
}

// ---------------------------------------------------------------------------
// Prepared geometry, cached by placement identity
// ---------------------------------------------------------------------------

/// What one `build_tree_posed` call produced, kept so an unchanged placement is
/// not re-prepared every tick.
#[derive(Debug, Clone, Default)]
struct PreparedPlacement {
    items: usize,
    triangles: usize,
    hidden_at_spawn: usize,
    diagnostics: usize,
    /// The picture fill that last used this entry, for the retirement sweep.
    used: u64,
}

/// Prepared placements kept before retired keys are swept. A key carries
/// the actor's animation serial, which only grows, so without a sweep every
/// animation switch of a long session would stay resident. The sweep keeps what
/// the current picture uses; anything else is rebuilt identically on demand.
const MAX_PREPARED_PLACEMENTS: usize = 4096;

fn remember_placement(
    prepared: &mut BTreeMap<PlacementKey, PreparedPlacement>,
    key: PlacementKey,
    mut placement: PreparedPlacement,
    fill: u64,
) {
    if prepared.len() >= MAX_PREPARED_PLACEMENTS && !prepared.contains_key(&key) {
        prepared.retain(|_, held| held.used == fill);
    }
    placement.used = fill;
    prepared.insert(key, placement);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct PlacementKey {
    disk: u32,
    model_camera_binding: Option<lycoris_engine::session::ModelCameraBinding>,

    selector: Option<u8>,
    tree_segment: usize,
    /// The animation serial the session publishes. It changes on every switch
    /// that stamped a complement point, which is exactly when a prepared pose
    /// stops being valid.
    animation_serial: u64,

    paint: u64,
}

/// The pose folded into two words in one walk.
///
/// `paint` covers the branch outcomes `lycoris_render::scene::build_tree_posed`
/// uses to form commands, so a prepared paint list is reused while continuous
/// transforms and colours move within those outcomes. `full` covers
/// every lane the drawn geometry depends on, which is that plus the node
/// transforms, and is what the presenter compares before re-uploading.
///
/// FNV-1a, floats as bit patterns: `TickSnapshot::digest`'s rule, so a lane
/// that sampled to `-0.0` is not folded into one that sampled to `0.0`.
fn pose_words(
    pose: &lycoris_render::pose::ScenePose,
    segments: &[lycoris_formats::chain::Segment<'_>],
) -> io::Result<(u64, u64)> {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    // The paint half is `ScenePose::paint_identity`, which the render crate
    // owns because it owns what `build_tree_posed` reads. There is one
    // definition of "the lanes a paint list depends on", and this is the same
    // one the scene pass's content plan is keyed by.
    let paint = pose.paint_identity_with_visibility(segments)?;
    let mut full = OFFSET;
    let fold = |hash: &mut u64, value: u32| {
        for byte in value.to_le_bytes() {
            *hash ^= u64::from(byte);
            *hash = hash.wrapping_mul(PRIME);
        }
    };
    fold(&mut full, pose.node_count() as u32);
    if let Some(shadows) = pose.shadow_publication() {
        fold(&mut full, 0x5348_4457);
        fold(&mut full, shadows.registration as u32);
        fold(&mut full, (shadows.registration >> 32) as u32);
        fold(&mut full, u32::from(shadows.sorted_at_map_attach));
        for &node in &shadows.rejected_sources {
            fold(&mut full, node);
        }
        for object in &shadows.objects {
            for value in [
                object.tree_offset as u32,
                object.node as u32,
                object.class as u32,
                object.primary as u32,
            ] {
                fold(&mut full, value);
            }
        }
    }
    fold(&mut full, pose.frame().to_bits());
    for index in 0..pose.node_count() {
        let node = pose.node(index);
        if node.visibility_gate_enabled {
            fold(&mut full, 0x20);
        }
        if node.hidden_6c_40 {
            fold(&mut full, 0x40);
        }
        match node.visibility {
            Some(value) => {
                fold(&mut full, 1);
                fold(&mut full, value.to_bits());
            }
            None => fold(&mut full, 0),
        }
        fold(&mut full, u32::from(node.colour_rate_written));
        for lane in node.colour_rate {
            fold(&mut full, lane.to_bits());
        }
        // Actor LivePlacement uses this full word as its content identity.
        // RGBA changes can arrive at an unchanged animation frame, including
        // kept IDOM values after an apply-once SAF write has disappeared.
        if node.rgba_colour.is_some()
            || node.rgba_alpha.is_some()
            || node.rgba_components.iter().any(Option::is_some)
        {
            fold(&mut full, 0x5247_4241);
            for lane in node
                .rgba_colour
                .map_or([None; 3], |rgb| rgb.map(Some))
                .into_iter()
                .chain([node.rgba_alpha])
                .chain(node.rgba_components)
            {
                match lane {
                    Some(value) => {
                        fold(&mut full, 1);
                        fold(&mut full, value.to_bits());
                    }
                    None => fold(&mut full, 0),
                }
            }
        }
        // The transform half reaches `prepare_posed`, never the paint list.
        match node.position {
            Some(value) => {
                fold(&mut full, 1);
                for lane in value {
                    fold(&mut full, lane.to_bits());
                }
            }
            None => fold(&mut full, 0),
        }
        match node.rotation {
            Some(value) => {
                fold(&mut full, 1);
                for lane in value {
                    fold(&mut full, lane.to_bits());
                }
            }
            None => fold(&mut full, 0),
        }
        match node.target_roll {
            Some(value) => {
                fold(&mut full, 1);
                fold(&mut full, value.to_bits());
            }
            None => fold(&mut full, 0),
        }
        match node.scale {
            Some(value) => {
                fold(&mut full, 1);
                for lane in value {
                    fold(&mut full, lane.to_bits());
                }
            }
            None => fold(&mut full, 0),
        }
        for lane in node.position_axis {
            match lane {
                Some(value) => {
                    fold(&mut full, 1);
                    fold(&mut full, value.to_bits());
                }
                None => fold(&mut full, 0),
            }
        }

        for lane in node.uv_modifier {
            match lane {
                Some(value) => {
                    fold(&mut full, 1);
                    fold(&mut full, value.to_bits());
                }
                None => fold(&mut full, 0),
            }
        }
        for lane in node.texture_shift {
            match lane {
                Some(value) => {
                    fold(&mut full, 1);
                    fold(&mut full, value.to_bits());
                }
                None => fold(&mut full, 0),
            }
        }
    }

    fold(&mut full, pose.morph_writes().len() as u32);
    for write in pose.morph_writes() {
        fold(&mut full, write.node as u32);
        fold(&mut full, write.target_id);
        fold(&mut full, write.weight.to_bits());
    }
    Ok((paint, full))
}

// ---------------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct PictureStatus {
    pub prepared: u64,

    pub superseded_after_preparation: u64,
    /// Times no frame-buffer set was free. Explicit backpressure, counted.
    pub buffer_stalls: u64,
    /// Ticks prepared with at least one placement still loading.
    pub buffering_pictures: u64,
    pub last_tick: u64,
    /// Actors the last picture drew — resolved package, visible — and the
    /// running totals the report averages over.
    pub actors_drawn: usize,
    pub actors_published: usize,
    pub actors_drawn_total: u64,
    pub actors_published_total: u64,
    /// Layout generations: how many pictures kept the previous generation and
    /// how many replaced it. Plan section 3's reuse rule, measured.
    pub layout_reused: u64,
    pub layout_replaced: u64,
    pub layout_generation: u64,
    /// Share of pictures that kept the previous generation. `None` before the
    /// first picture, which is not a rate of zero.
    pub layout_reuse_rate: Option<f64>,
    /// Published poses this run bound, and the tracks they resolved.
    pub poses_applied: u64,
    pub pose_tracks: u64,
    pub pose_tracks_bound: u64,
    pub pose_tracks_unbound: u64,
    /// The distinct published track names that bound to no node of the model
    /// the actor is wearing, and how many further distinct names the fixed
    /// roster could not hold. An unbound track is a node left on its authored
    /// transform, so this names the parts of a skeleton a picture draws at the
    /// rest pose.
    pub pose_unbound_names: Vec<String>,
    pub pose_unbound_names_overflow: u64,

    pub pose_rotation_axis_lanes: u64,
    pub pose_rotation_axis_applied: u64,
    pub pose_rotation_axis_unconverted: u64,

    pub pose_uv_shift_lanes: u64,
    pub pose_uv_shift_tracks: u64,
    pub pose_morph_weights: u64,
    pub pose_head_look_joints: u64,
    pub pose_head_look_without_look_node: u64,

    pub placements_not_yaw_only: u64,
    /// Prepared paint lists reused across ticks whose pose moved only the
    /// transform lanes, and the ones a visibility or colour-rate change forced.
    pub paint_reused: u64,
    pub paint_built: u64,
    /// The map scene the last picture carried, as
    /// [`PreparedMapScene::summary`], and the running counts the report
    /// averages: pictures that carried a map, its draw items, and pictures that
    /// entered buffering because a map was not ready.
    pub map_scene: Option<String>,
    pub map_pictures: u64,
    pub map_items: usize,
    pub map_items_total: u64,
    pub map_buffering: u64,
    /// The selected world-clock frame used by the last map picture. This is a
    /// live value, independent of the structural preparation revision.
    pub map_day_frame: Option<f32>,
    /// The last picture's resolved light-manager ambient, including the live
    /// schedule band and ambient channel.
    pub map_live_ambient: Option<String>,
    /// The last picture's resolved map-authored fog day channels. The camera
    /// presentation composes its event colour animation afterward.
    pub map_live_fog: Option<String>,

    pub map_animation_frame: Option<f32>,

    pub map_live_lights: Option<String>,
    /// The basis the **last** prepared picture used. On its own it is a poor
    /// summary of a run: a service that has stopped publishes no position, so
    /// the last picture or two of an audio-on run fall back to the wall clock
    /// and a report quoting only this reads `wall-clock` while `audio.master`
    /// is true. The two counts below are what a report should quote, and they
    /// cannot disagree with each other.
    pub selection: Option<SelectionBasis>,
    /// Pictures selected on the audio timeline, and on the wall clock.
    pub selected_by_audio: u64,
    pub selected_by_wall_clock: u64,
    pub audio_description: String,
    pub loading: LoadingStats,
    pub samples: StageSamples,
    /// `(tick, milliseconds)` rows the combined gate joins against.
    pub rows: Vec<(i64, Option<f64>)>,
    pub diagnostics: Vec<String>,
}

/// The picture worker's handle. Dropping it stops and joins the thread.
pub struct PictureWorker {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<PictureStatus>>,
    loading: Arc<LoadingService>,
    thread: Option<JoinHandle<()>>,
}

impl PictureWorker {
    /// Build mip chains while preparing textures, for filtering that
    /// generates them.
    pub fn set_texture_filtering(&self, filtering: crate::materials::TextureFiltering) {
        self.loading
            .mip_chains
            .store(filtering.generates_mips(), Ordering::Relaxed);
    }
    /// The device the presenter uploads textures to. Upscaled pictures
    /// prepared from here on are staged in its memory.
    pub fn set_upload_device(&self, device: &wgpu::Device) {
        if let Ok(mut held) = self.loading.upload_device.lock()
            && held.as_ref() != Some(device)
        {
            *held = Some(device.clone());
        }
    }
    pub fn preparation_service(
        &self,
    ) -> Option<&Arc<lycoris_session_assets::preparation_service::Service>> {
        self.loading.preparation.as_ref()
    }
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        loading: Arc<LoadingService>,
        world_clock_start_ticks: i32,
        mailbox: Arc<SnapshotMailbox>,
        slot: Arc<PacketSlot>,
        selector: PictureSelector,
        audio: crate::playback::SharedTimeline,
        simulation: Arc<Mutex<crate::simulation_worker::SimulationStatus>>,
        accuracy_faults: crate::simulation_worker::AccuracyFaultSender,
        lens_flare_coverage: crate::simulation_worker::LensFlareCoverageSender,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(PictureStatus {
            audio_description: audio
                .lock()
                .map(|audio| audio.describe())
                .unwrap_or_default(),
            ..PictureStatus::default()
        }));
        let thread = {
            let stop = Arc::clone(&stop);
            let status = Arc::clone(&status);
            let loading = Arc::clone(&loading);
            std::thread::Builder::new()
                .name("lycoris-picture".to_owned())
                .spawn(move || {
                    // Each picture is owed by its tick's vsync, like the
                    // simulation's Run (no-op off Apple platforms).
                    lycoris_platform::thread_qos::user_interactive();
                    let mut worker = Picture {
                        mailbox,
                        slot,
                        selector,
                        audio,
                        published_tick: None,
                        published_epoch: None,
                        catchup_retry: false,
                        simulation,
                        accuracy_faults,
                        lens_flare_coverage,
                        loading,
                        status,
                        stop,
                        prepared: BTreeMap::new(),
                        prepared_fill: 0,
                        layouts: crate::playback::LayoutTracker::default(),
                        layout_key: Vec::new(),
                        facts: PoseFacts::default(),
                        map_controls: playback_map_controls(world_clock_start_ticks),
                        map_facts: MapFacts::default(),
                        map_announced: None,
                        map_drawn: None,
                        discovered_maps: std::collections::BTreeSet::new(),
                        particles: None,
                        particle_packs: Vec::new(),
                        particle_notes: Vec::new(),
                        tree_lights_absent: std::collections::BTreeSet::new(),
                        tree_light_notes: Vec::new(),
                        projectors: None,
                        last_prepared: None,
                    };
                    worker.run();
                })
                .ok()
        };
        Self {
            stop,
            status,
            loading,
            thread,
        }
    }

    pub fn status(&self) -> PictureStatus {
        let mut status = self
            .status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default();
        status.loading = self.loading.stats();
        // A source the loading service could not open publishes no picture, so
        // without this the report has no line saying why the picture stopped.
        if let Some(reason) = self.loading.source_failure() {
            let line = format!("loading.source-unavailable: {reason}");
            if !status.diagnostics.contains(&line) {
                status.diagnostics.push(line);
            }
        }
        status
    }

    /// Ask the loading service for the packages preparation already named, so
    /// the first Play does not discover them mid-playback. Plan section 3:
    /// "Unexpected dependencies enter explicit buffering. Any such buffering
    /// fails uninterrupted-playback acceptance."
    pub fn preload(&self, characters: &[(u32, DiskIndex)]) {
        for (entity, disk) in characters {
            self.loading.request(*entity, *disk, None);
        }
    }

    /// The same, for the maps `PreparedEvent`'s dependency list named.
    ///
    /// Both halves matter: the ids are recorded as **discovered**, so a later
    /// request for anything else is reported as an unexpected dependency, and
    /// each is queued now so the first picture that displays one does not wait
    /// for a read it could have started before the first Run.
    pub fn preload_maps(&self, maps: &[u32], controls: EnvironmentControls) {
        self.loading.preload_maps(maps, controls);
    }

    /// Readiness of every requested visual dependency, including the job that
    /// the coordinator has removed from the queue and is currently decoding.
    pub fn preload_status(&self) -> Result<bool, String> {
        let state = self
            .loading
            .state
            .lock()
            .map_err(|_| "visual loader lock poisoned")?;
        // The reason first: a source that could not be opened closes the
        // service, and answering with the generic closed message hid which
        // file or check refused, leaving the workspace at "preparing".
        if let Some(reason) = &state.source_failure {
            return Err(reason.clone());
        }
        if state.closed {
            return Err("visual loader stopped before startup completed".to_owned());
        }
        let mut ready = true;
        for entry in state.packages.values() {
            match entry {
                PackageState::Pending => ready = false,
                PackageState::Unavailable { reason } => return Err(reason.clone()),
                PackageState::Ready { .. } => {}
            }
        }
        for entry in state.maps.values() {
            match entry {
                MapState::Pending => ready = false,
                MapState::Unavailable { reason } => return Err(reason.clone()),
                MapState::Ready(_) => {}
            }
        }
        Ok(ready)
    }

    /// The environment a playback picture prepares its map under.
    #[must_use]
    pub fn map_controls(world_clock_start_ticks: i32) -> EnvironmentControls {
        playback_map_controls(world_clock_start_ticks)
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.loading.close();
    }
}

impl Drop for PictureWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Picture {
    mailbox: Arc<SnapshotMailbox>,
    slot: Arc<PacketSlot>,
    selector: PictureSelector,
    audio: crate::playback::SharedTimeline,
    /// The last tick handed to the presenter. The lookahead is conditioned on
    /// it: a tick that is already due and has not been handed over is what the
    /// next picture must be, whatever the clock has moved on to.
    published_tick: Option<u64>,
    published_epoch: Option<u64>,
    /// Bounds post-preparation catch-up to one discard. A slow renderer must
    /// never chase a moving clock indefinitely and show no picture at all.
    catchup_retry: bool,
    simulation: Arc<Mutex<crate::simulation_worker::SimulationStatus>>,
    accuracy_faults: crate::simulation_worker::AccuracyFaultSender,
    /// Handed to each map picture's lights for the lens flare pass.
    lens_flare_coverage: crate::simulation_worker::LensFlareCoverageSender,
    loading: Arc<LoadingService>,
    status: Arc<Mutex<PictureStatus>>,
    stop: Arc<AtomicBool>,
    prepared: BTreeMap<PlacementKey, PreparedPlacement>,
    /// Counts picture fills; stamps [`PreparedPlacement::used`].
    prepared_fill: u64,
    layouts: crate::playback::LayoutTracker,
    /// The layout key, kept on the worker so building it allocates nothing per
    /// picture after the first few.
    layout_key: Vec<crate::playback::LayoutEntry>,
    facts: PoseFacts,
    /// The environment every map of this session is prepared under.
    map_controls: EnvironmentControls,
    map_facts: MapFacts,
    /// The map key whose request-time facts have been stated, and the one whose
    /// prepared scene has. They differ: a map is asked for on one tick and
    /// first drawn on a later one.
    map_announced: Option<MapKey>,
    map_drawn: Option<MapKey>,
    /// Map dependencies already forwarded from the simulation's cumulative
    /// preparation publication into this worker's independent loading service.
    /// Dynamic mode-1 events can extend that publication at any Run, so this is
    /// an incremental set rather than a startup-only latch.
    discovered_maps: std::collections::BTreeSet<u32>,

    particles: Option<crate::scene_pass::SceneParticles>,

    particle_packs: Vec<(String, lycoris_render::particle_draw::PackDraw)>,
    /// Content digests whose one-off pack disclosures have been stated, so a
    /// per-tick picture allocates a diagnostic only where there is a new fact.
    particle_notes: Vec<String>,

    tree_lights_absent: std::collections::BTreeSet<(u32, Option<u8>)>,
    /// One entry per light row this tick's actor trees contributed, for the
    /// report. Stated when it changes, not once per picture.
    tree_light_notes: Vec<String>,
    /// The map's published projectors for the picture being prepared
    /// (`MapPresentation::projectors`); `None` when it has none.
    projectors: Option<Arc<lycoris_engine::projector::ProjectorPresentation>>,
    /// The last prepared picture's content. A buffer set continues from it the
    /// slots its own content cannot.
    last_prepared: Option<Arc<crate::scene_pass::PreparedSceneContent>>,
}

struct TreeLightRequest {
    key: (u32, Option<u8>),
    owner: String,
    package: std::sync::Arc<Vec<u8>>,
    root: lycoris_assets::transform::NodeMatrices,
    drives: Vec<lycoris_render::lighting::TreeLightDrive>,
    pose: Option<usize>,
    /// The model's lens-flare elements as the engine built them.
    lens_flares: std::sync::Arc<[lycoris_engine::lens_flare::LensFlarePresentation]>,
    /// The character slot of that model, which keys its coverage rows.
    actor_slot: u16,
}

fn push_tree_light_drive(
    drives: &mut Vec<lycoris_render::lighting::TreeLightDrive>,
    next: lycoris_render::lighting::TreeLightDrive,
) {
    if let Some(drive) = drives.iter_mut().find(|drive| drive.name == next.name) {
        if let Some(intensity) = next.intensity {
            drive.intensity = Some(intensity);
        }
        for (target, value) in drive.colour.iter_mut().zip(next.colour) {
            if let Some(value) = value {
                *target = Some(value);
            }
        }
    } else {
        drives.push(next);
    }
}
/// What the map half of the pictures did, accumulated for the report.
#[derive(Debug, Clone, Default)]
struct MapFacts {
    scene: Option<String>,
    pictures: u64,
    items: usize,
    items_total: u64,
    buffering: u64,
    day_frame: Option<f32>,
    live_ambient: Option<lycoris_render::ambient::MapAmbient>,
    live_fog: Option<lycoris_render::fog::FogState>,

    animation_frame: Option<f32>,
    /// The last tick's sampled per-light rates, kept so the report can state
    /// the value each light actually held rather than only the first picture's.
    /// The sampler allocates this every tick anyway; keeping it moves ownership
    /// and allocates nothing more.
    live_rates: Option<lycoris_render::lighting::LiveLightRates>,

    pose_tracks: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContentSeed {
    On,
    Off,
    Verify,
}

/// `LYCORIS_CONTENT_SEED`: `off` prepares each buffer set from its own content
/// only; `verify` also prepares every continued picture from nothing and prints
/// whether the continued packages match it.
fn content_seed_mode() -> ContentSeed {
    static MODE: std::sync::OnceLock<ContentSeed> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var_os("LYCORIS_CONTENT_SEED") {
        Some(value) if value.eq_ignore_ascii_case("off") => ContentSeed::Off,
        Some(value) if value.eq_ignore_ascii_case("verify") => ContentSeed::Verify,
        _ => ContentSeed::On,
    })
}

fn map_morph_probe_tick(tick: u64) -> bool {
    static TICKS: std::sync::LazyLock<Vec<u64>> = std::sync::LazyLock::new(|| {
        let Ok(value) = std::env::var("LYCORIS_MAP_MORPH_PROBE_TICKS") else {
            return Vec::new();
        };
        match value
            .split(',')
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(ticks) => ticks,
            Err(error) => {
                eprintln!("map.morph.probe.invalid-ticks: {error}");
                Vec::new()
            }
        }
    });
    TICKS.contains(&tick)
}

fn playback_map_controls(world_clock_start_ticks: i32) -> EnvironmentControls {
    EnvironmentControls {
        day_frame: crate::map_view::day_frame_from_world_clock(world_clock_start_ticks),
        script_visibility: lycoris_render::map_scene::ScriptVisibility::Ignore,
        ..EnvironmentControls::default()
    }
}

/// What the published poses of one picture did, accumulated for the report.
///
/// `lycoris_render::published` answers in counters rather than sentences so the
/// tick path allocates no `String`; this is where the counters live until a
/// status update turns them into one line each.
#[derive(Debug, Clone, Copy, Default)]
struct PoseFacts {
    applied: u64,
    tracks: u64,
    bound: u64,
    unbound: u64,
    rotation_axis_lanes: u64,
    rotation_axis_applied: u64,
    rotation_axis_unconverted: u64,

    uv_shift_lanes: u64,
    uv_shift_tracks: u64,

    morph_weights: u64,

    head_look_joints: u64,
    head_look_without_look_node: u64,
    not_yaw_only: u64,
    paint_reused: u64,
    paint_built: u64,
    /// The distinct track names that bound to no node, verbatim. A run poses a
    /// handful of models, each with one fixed track list, so this roster stops
    /// changing after the first picture of each model and the array is never
    /// rewritten again — which is why it is a fixed array rather than a set:
    /// the tick path allocates nothing for it.
    ///
    /// It answers the question a count cannot: an unbound track leaves its node
    /// on the package's authored transform, so a skeleton whose arm chain does
    /// not bind draws those limbs at the rest pose while the rest of it
    /// animates.
    unbound_roster: [[u8; TRACK_NAME_BYTES]; UNBOUND_ROSTER],
    unbound_roster_len: usize,
    /// Distinct names past the roster's end, counted rather than dropped.
    unbound_roster_overflow: u64,
}

/// How many distinct unbound track names [`PoseFacts`] names.
const UNBOUND_ROSTER: usize = 32;

impl PoseFacts {
    /// Record one pose's unbound names, keeping the roster distinct.
    fn note_unbound(&mut self, stats: &lycoris_render::published::PublishedPoseStats) {
        for name in stats.unbound_names.iter().take(stats.unbound_named) {
            if self
                .unbound_roster
                .iter()
                .take(self.unbound_roster_len)
                .any(|held| held == name)
            {
                continue;
            }
            match self.unbound_roster.get_mut(self.unbound_roster_len) {
                Some(slot) => {
                    *slot = *name;
                    self.unbound_roster_len += 1;
                }
                None => {
                    self.unbound_roster_overflow = self.unbound_roster_overflow.saturating_add(1);
                }
            }
        }
    }

    /// The roster as printable names, for a report line.
    fn unbound_names(&self) -> Vec<String> {
        self.unbound_roster
            .iter()
            .take(self.unbound_roster_len)
            .map(|name| {
                let end = name
                    .iter()
                    .position(|byte| *byte == 0)
                    .unwrap_or(name.len());
                String::from_utf8_lossy(name.get(..end).unwrap_or(&[])).into_owned()
            })
            .collect()
    }
}

/// Where one picture's scene preparation spent its time, for the
/// `LYCORIS_PICTURE_TIMING` line.
#[derive(Debug, Clone, Copy, Default)]
struct SceneStages {
    /// Composing the scene's packages and live placements.
    compose: Duration,
    /// Writing the kept content from them.
    content: Duration,
    /// Why the kept content started empty: `map` when the picture shows
    /// another map than this buffer last prepared, `fresh` when the buffer's
    /// content was still held elsewhere. `None` when it was kept.
    cold: Option<&'static str>,
    packages: usize,
    /// Packages continued from the previous picture's content.
    seeded: usize,
}

/// Decide whether one prepared packet should be replaced by a newer snapshot
/// that became due while it was being built. `already_retried` is the
/// bound: at most one consecutive packet may be discarded.
fn should_catch_up_after_preparation(
    mailbox: &SnapshotMailbox,
    prepared: Tick,
    current: Option<(u64, Tick)>,
    epoch: u64,
    already_retried: bool,
) -> bool {
    !mailbox.ordered()
        && !already_retried
        && current.is_some_and(|(current_epoch, eligible)| {
            current_epoch == epoch && mailbox.has_newer_at_or_before(prepared, eligible, epoch)
        })
}

fn preparation_horizon(eligible: Tick, published: Option<u64>) -> Tick {
    let first = eligible.0.saturating_add(1);
    match published {
        Some(last) if last == eligible.0 => Tick(first),
        Some(last) if last == first => Tick(first.saturating_add(1)),
        _ => eligible,
    }
}

impl Picture {
    /// Forward newly published static and dynamic map dependencies into the
    /// picture loader before selecting the next snapshot. The simulation lock
    /// is released before any loading-service request is made.
    fn sync_map_dependencies(&mut self) {
        let (maps, preparing) = match self.simulation.lock() {
            Ok(status) => (
                status
                    .preparation
                    .map_ids
                    .iter()
                    .chain(&status.visual_map_ids)
                    .copied()
                    .collect::<Vec<_>>(),
                status.preparation_pending,
            ),
            Err(_) => return,
        };
        let fresh = maps
            .into_iter()
            .filter(|map| self.discovered_maps.insert(*map))
            .collect::<Vec<_>>();
        if fresh.is_empty() {
            return;
        }
        // This thread can observe a prepared session before the main thread
        // queues its preloads. Both startup callers must use the same bounded
        // validation batches; the winner must not turn them into single reads.
        if preparing {
            self.loading.preload_maps(&fresh, self.map_controls);
            admission_trace::record("picture", &format!("queued startup map batch {fresh:?}"));
            return;
        }
        self.loading.discover_maps(&fresh);
        for map in fresh {
            let _ = self.loading.request_map(map, self.map_controls);
            admission_trace::record("picture", &format!("queued admitted map {map}"));
        }
    }

    /// A new host epoch starts this worker's per-epoch state afresh.
    fn enter_epoch(&mut self, epoch: u64) {
        if self.published_epoch != Some(epoch) {
            self.published_tick = None;
            self.published_epoch = Some(epoch);
            self.catchup_retry = false;
            self.discovered_maps.clear();
            self.last_prepared = None;
        }
    }

    fn run(&mut self) {
        while !self.stop.load(Ordering::Acquire) {
            let (active_nanos, epoch, held_picture) = match self.simulation.lock() {
                Ok(status) => (
                    status.active_nanos,
                    status.epoch,
                    crate::playback::held_picture_admission_tick(&status),
                ),
                Err(_) => return,
            };
            let audio = {
                let Ok(audio) = self.audio.try_lock() else {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                };
                audio
                    .position_frames()
                    .map(|frames| (frames, audio.sample_rate()))
            };
            let (eligible, basis) = self.selector.eligible(audio, active_nanos);
            self.enter_epoch(epoch);
            self.sync_map_dependencies();
            // Prepare the ticks after the due one and hand each over with
            // the instant it falls due (`PacketSlot::publish`), so preparation
            // never sits between a tick becoming due and the vsync that
            // wants it; the presenter still shows nothing the audio clock has
            // not reached. A capture hold selects its own tick. Look ahead only
            // once the due tick has been handed over (otherwise it is the
            // picture owed now, and skipping it would double the swap
            // interval); with due+1 also published, a free slot allows
            // due+2. `preparation_horizon` also refuses a farther
            // published tick after a clock rollback.
            let horizon =
                held_picture.unwrap_or_else(|| preparation_horizon(eligible, self.published_tick));
            let now = Instant::now();
            let selector = self.selector;
            let due_at = move |tick: Tick| {
                if held_picture == Some(tick) {
                    now
                } else {
                    now + selector.until_tick(tick, audio, active_nanos)
                }
            };

            let has_capacity = match held_picture {
                Some(tick) => self.slot.refresh_for_held_picture(epoch, tick),
                None => self.slot.refresh_due(epoch, due_at),
            };
            if !has_capacity {
                self.slot.wait_until_capacity(MAILBOX_WAIT);
                continue;
            }
            // Reserve a buffer before taking a published tick. If the presenter still
            // owns the third set, leave the snapshot in its bounded mailbox.
            let Some(mut packet) = self.slot.sets().acquire() else {
                if let Ok(mut status) = self.status.lock() {
                    status.buffer_stalls = status.buffer_stalls.saturating_add(1);
                }
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            let taken = if let Some(held) = held_picture {
                let Ok(status) = self.simulation.lock() else {
                    self.slot.sets().release(packet);
                    return;
                };
                if status.epoch != epoch
                    || crate::playback::held_picture_admission_tick(&status) != Some(held)
                {
                    self.slot.sets().release(packet);
                    continue;
                }
                // Hold the status lock until the exact tick is taken.
                // Expiry and transport changes clear the capture through this
                // same lock, so they cannot replace it between validation and
                // mailbox consumption.
                self.mailbox.take_exact_in_epoch(horizon, epoch)
            } else {
                self.mailbox.take_newest_in_epoch(horizon, epoch)
            };
            if crate::metrics::cadence_probe::enabled() {
                crate::metrics::cadence_probe::record(
                    "sel",
                    &format!(
                        "{},{},{},{},{}",
                        eligible.0,
                        basis.code(),
                        audio.map_or(-1i128, |(frames, _)| i128::from(frames)),
                        self.mailbox.newest_tick().map_or(-1i64, |tick| tick as i64),
                        taken.as_ref().map_or(-1i64, |lease| lease.tick().0 as i64),
                    ),
                );
            }
            let Some(lease) = taken else {
                self.slot.sets().release(packet);
                // Nothing published yet. Sleep to the next tick boundary rather
                // than a fixed poll, keeping preparation off the critical path;
                // `until_next_tick` reads the same clock `eligible` did and is
                // bounded, so a stopped clock still wakes this loop.
                let wait = self
                    .selector
                    .until_next_tick(audio, active_nanos)
                    .min(MAILBOX_WAIT);
                self.mailbox.wait(wait);
                continue;
            };
            let snapshot = lease.snapshot();

            let settle = self.settle_held_picture(snapshot);
            let started = Instant::now();
            packet.tick = snapshot.tick;
            packet.generation = lease.generation();
            packet.epoch = epoch;
            packet.ordered_presentation = self.mailbox.ordered();
            packet.selection = basis;
            self.fill(snapshot, &mut packet);
            static PICTURE_TIMING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            let picture_timing = *PICTURE_TIMING
                .get_or_init(|| std::env::var_os("LYCORIS_PICTURE_TIMING").is_some());
            let filled = picture_timing.then(Instant::now);
            // The seed is never the set being prepared: sharing it would make
            // that set start empty.
            if self
                .last_prepared
                .as_ref()
                .is_some_and(|seed| Arc::ptr_eq(seed, &packet.prepared_scene))
            {
                self.last_prepared = None;
            }
            // A typed accuracy refusal rejects the package that raised it,
            // not the picture: that package is left out (its
            // `picture.package-left-out` line is in the diagnostics) and the
            // rest of the scene is shown. Emptying the whole scene here read
            // as a black or frozen picture.
            let (faults, stages) = self.prepare_scene(&mut packet, picture_timing);
            // The next picture's buffer set continues from this content.
            self.last_prepared = Some(Arc::clone(&packet.prepared_scene));
            for fault in faults {
                let _ = self.accuracy_faults.submit(epoch, fault);
            }
            // The lens flare pass seeds restored coverage only for this
            // picture's tick and reports its rows under this epoch.
            if let Some(lights) = packet.map.as_mut().and_then(|map| map.lights.as_mut())
                && !lights.lens_flares.is_empty()
            {
                lights.lens_flare_picture = Some(Arc::new(crate::materials::LensFlarePicture {
                    epoch,
                    tick: packet.tick.0,
                    map_owner: lights.source.clone(),
                    report: Some(self.lens_flare_coverage.clone()),
                }));
            }
            if let Some(filled) = filled {
                eprintln!(
                    "PICTURETIMING tick={} fill_ms={:.4} scene_ms={:.4} compose_ms={:.4} \
                     content_ms={:.4} packages={} content={} seeded={}",
                    packet.tick.0,
                    filled.duration_since(started).as_secs_f64() * 1000.0,
                    filled.elapsed().as_secs_f64() * 1000.0,
                    stages.compose.as_secs_f64() * 1000.0,
                    stages.content.as_secs_f64() * 1000.0,
                    stages.packages,
                    stages.cold.unwrap_or("retained"),
                    stages.seeded,
                );
            }
            if let Some(note) = settle {
                packet.diagnostics.push(note);
            }
            packet.preparation_ms = started.elapsed().as_secs_f64() * 1000.0;
            // The tick is released the moment the packet no longer needs the
            // snapshot: the history entry becomes recyclable at this point and
            // not at some later collection.
            drop(lease);
            let tick = packet.tick.0;
            let milliseconds = packet.preparation_ms;
            let buffering = packet.buffering;
            let published = packet.placements.len();
            let drawn = packet
                .placements
                .iter()
                .filter(|placement| placement.package.is_some() && placement.visible)
                .count();
            let diagnostics: Vec<String> = packet.diagnostics.clone();
            self.loading.evict_unreferenced(PACKAGE_CACHE_BYTES);
            if let Ok(mut status) = self.status.lock() {
                status.prepared = status.prepared.saturating_add(1);
                status.last_tick = tick;
                status.actors_published = published;
                status.actors_drawn = drawn;
                status.actors_published_total = status
                    .actors_published_total
                    .saturating_add(published as u64);
                status.actors_drawn_total = status.actors_drawn_total.saturating_add(drawn as u64);
                status.layout_reused = self.layouts.reused();
                status.layout_replaced = self.layouts.replaced();
                status.layout_generation = self.layouts.generation();
                status.layout_reuse_rate = self.layouts.reuse_rate();
                status.poses_applied = self.facts.applied;
                status.pose_tracks = self.facts.tracks;
                status.pose_tracks_bound = self.facts.bound;
                status.pose_tracks_unbound = self.facts.unbound;
                status.pose_unbound_names = self.facts.unbound_names();
                status.pose_unbound_names_overflow = self.facts.unbound_roster_overflow;
                status.pose_rotation_axis_lanes = self.facts.rotation_axis_lanes;
                status.pose_rotation_axis_applied = self.facts.rotation_axis_applied;
                status.pose_rotation_axis_unconverted = self.facts.rotation_axis_unconverted;
                status.pose_uv_shift_lanes = self.facts.uv_shift_lanes;
                status.pose_uv_shift_tracks = self.facts.uv_shift_tracks;
                status.pose_morph_weights = self.facts.morph_weights;
                status.pose_head_look_joints = self.facts.head_look_joints;
                status.pose_head_look_without_look_node = self.facts.head_look_without_look_node;
                status.placements_not_yaw_only = self.facts.not_yaw_only;
                status.paint_reused = self.facts.paint_reused;
                status.paint_built = self.facts.paint_built;
                status.map_scene = self.map_facts.scene.clone();
                status.map_pictures = self.map_facts.pictures;
                status.map_items = self.map_facts.items;
                status.map_items_total = self.map_facts.items_total;
                status.map_buffering = self.map_facts.buffering;
                status.map_day_frame = self.map_facts.day_frame;
                status.map_live_ambient = self
                    .map_facts
                    .live_ambient
                    .as_ref()
                    .map(lycoris_render::ambient::MapAmbient::summary);
                status.map_live_fog = self
                    .map_facts
                    .live_fog
                    .as_ref()
                    .map(lycoris_render::fog::FogState::summary);
                status.map_animation_frame = self.map_facts.animation_frame;
                status.map_live_lights = self
                    .map_facts
                    .live_rates
                    .as_ref()
                    .map(lycoris_render::lighting::LiveLightRates::summary);
                status.selection = Some(basis);
                match basis {
                    SelectionBasis::AudioTimeline => {
                        status.selected_by_audio = status.selected_by_audio.saturating_add(1);
                    }
                    SelectionBasis::WallClock => {
                        status.selected_by_wall_clock =
                            status.selected_by_wall_clock.saturating_add(1);
                    }
                }
                status.samples.record(milliseconds);
                if status.rows.len() < MAX_PICTURE_ROWS {
                    status.rows.push((tick as i64, Some(milliseconds)));
                }
                if buffering != 0 {
                    status.buffering_pictures = status.buffering_pictures.saturating_add(1);
                }
                for line in diagnostics {
                    if status.diagnostics.contains(&line) {
                        continue;
                    }
                    if status.diagnostics.len() >= MAX_DIAGNOSTICS {
                        status.diagnostics.remove(0);
                    }
                    status.diagnostics.push(line);
                }
            }
            // Selection is made before `fill` and `prepare_scene`, while the
            // fixed-step engine continues to execute Runs on its own thread.
            // Re-read the same audio/wall due tick after that work. If a
            // newer due snapshot is already waiting, publishing this packet
            // would make the GUI display old engine state even though
            // `PacketSlot` correctly chooses the newest *prepared* packet.
            // One discard is allowed, then the retry is published regardless:
            // the correction is bounded and cannot starve presentation on a
            // machine whose preparation cost exceeds one 60 Hz interval.
            let current = self.simulation.try_lock().ok().and_then(|status| {
                let active_nanos = status.active_nanos;
                let current_epoch = status.epoch;
                drop(status);
                // Contention defers the correction. Falling back to the wall
                // clock here while an audio timeline exists would mix clock
                // bases and could discard a packet the audio master has not
                // reached.
                let audio = self.audio.try_lock().ok()?;
                let current_audio = audio
                    .position_frames()
                    .map(|frames| (frames, audio.sample_rate()));
                let (current_eligible, _) = self.selector.eligible(current_audio, active_nanos);
                Some((current_epoch, current_eligible))
            });
            let superseded = should_catch_up_after_preparation(
                &self.mailbox,
                packet.tick,
                current,
                epoch,
                self.catchup_retry,
            );
            if superseded {
                self.slot.discard(packet);
                self.catchup_retry = true;
                if let Ok(mut status) = self.status.lock() {
                    status.superseded_after_preparation =
                        status.superseded_after_preparation.saturating_add(1);
                }
                continue;
            }
            self.catchup_retry = false;
            let due = due_at(packet.tick);
            loop {
                if self.stop.load(Ordering::Acquire)
                    || self
                        .simulation
                        .lock()
                        .map_or(true, |status| status.epoch != epoch)
                {
                    self.slot.discard(packet);
                    break;
                }
                match self.slot.publish(packet, due) {
                    None => {
                        self.published_tick = Some(tick);
                        break;
                    }
                    Some(returned) => {
                        packet = returned;
                        self.slot.wait_until_capacity(MAILBOX_WAIT);
                    }
                }
            }
        }
    }

    /// Why the simulation cannot publish a newer snapshot than this one.
    ///
    /// These holds stop **host time** at a tick the host must see painted, and
    /// are released by the same painted-picture acknowledgement
    /// (`cutscene_view::PlaybackRuntime::poll_inner`). The distinction is only
    /// what the report calls the wait.
    fn hold_on(&self, tick: Tick) -> Option<&'static str> {
        let status = self.simulation.lock().ok()?;
        if status.first_picture_pending == Some(tick) {
            Some("first-picture admission")
        } else if status.capture_hold_pending == Some(tick) {
            Some("the capture hold")
        } else if status
            .transition_picture_pending
            .is_some_and(|(pending, _)| pending == tick)
        {
            Some("transition picture admission")
        } else {
            None
        }
    }

    /// Every package and prepared map **this** snapshot's picture will name,
    /// requested now, with the count that is not yet answered.
    ///
    /// The two request sites it mirrors are [`Self::fill_map`]'s
    /// `request_map` and [`Self::fill`]'s per-actor `request`, and the keys are
    /// derived here exactly as they are there — the map from
    /// `MapPresentation::displayed` under the snapshot's own day
    /// frame, the actor from its published `(character, file, modelling
    /// selector)`. `Unavailable` counts as answered: it is a fact the picture
    /// states, not something more waiting can change.
    fn outstanding_dependencies(&mut self, snapshot: &TickSnapshot) -> usize {
        // The dependency list first, for the same reason `fill_map` reads it
        // before asking: a map requested before preparation's list is known
        // would be counted as an unexpected dependency by the service.
        self.sync_map_dependencies();
        let mut outstanding = 0usize;

        let map = snapshot.map.displayed;
        if let Some(map) = map {
            let mut controls = self.map_controls;
            controls.day_frame = f64::from(snapshot.map.day_frame());
            controls.environment_phases = snapshot.map.environment_phases;
            let (key, _) = self.loading.request_map(map, controls);
            self.loading.stage_map(key);
            match self.loading.map(key) {
                Some(MapState::Ready(_) | MapState::Unavailable { .. }) => {}
                Some(MapState::Pending) | None => {
                    outstanding = outstanding.saturating_add(1);
                    admission_trace::record(
                        "picture",
                        &format!("tick {} waits for map {map}", snapshot.tick.0),
                    );
                }
            }
        }
        for actor in &snapshot.actors {
            let Some(disk) = actor.file else {
                continue;
            };
            let selector = actor.modelling_selector;
            self.loading.request(actor.character, disk, selector);
            match self.loading.get(disk, selector) {
                Some(PackageState::Ready { .. } | PackageState::Unavailable { .. }) => {}
                Some(PackageState::Pending) | None => {
                    outstanding = outstanding.saturating_add(1);
                    admission_trace::record(
                        "picture",
                        &format!(
                            "tick {} waits for character {} (disk {}, selector {selector:?})",
                            snapshot.tick.0, actor.character, disk.0
                        ),
                    );
                }
            }
        }
        outstanding
    }

    /// Hold a **held** tick's picture back until its own packages are readable.
    ///
    /// A held tick's picture is prepared once, and one prepared with a package
    /// still in flight is published as buffering and never painted, which is
    /// the acknowledgement the hold waits for (see
    /// [`HELD_PICTURE_SETTLE_TIMEOUT`]). The wait is the loading service's
    /// read, not a Run; ordered field playback backpressures Run when the
    /// bounded mailbox fills.
    ///
    /// Returns the diagnostic the packet carries when the picture waited or
    /// gave up waiting, and `None` for the ordinary case of a tick that is not
    /// held or whose packages were already cached.
    fn settle_held_picture(&mut self, snapshot: &TickSnapshot) -> Option<String> {
        let tick = snapshot.tick;
        let ordered = self.mailbox.ordered();
        let hold = self
            .hold_on(tick)
            .or(ordered.then_some("ordered picture admission"))?;
        let outstanding = self.outstanding_dependencies(snapshot);
        if outstanding == 0 {
            return None;
        }
        admission_trace::record(
            "picture",
            &format!(
                "tick {} is held by {hold} with {outstanding} dependency(ies) outstanding; \
                 settling",
                tick.0
            ),
        );
        let started = Instant::now();
        loop {
            if self.stop.load(Ordering::Acquire) {
                return None;
            }
            let elapsed = started.elapsed();
            let outstanding = self.outstanding_dependencies(snapshot);
            if outstanding == 0 {
                let note = format!(
                    "picture: tick {} is held by {hold}, so its picture waited {:.0} ms for the \
                     loading service to answer every package it names; the same boundary \
                     was retained throughout preparation",
                    tick.0,
                    elapsed.as_secs_f64() * 1000.0
                );
                admission_trace::record("picture", &note);
                return Some(note);
            }
            if elapsed >= HELD_PICTURE_SETTLE_TIMEOUT {
                let note = format!(
                    "picture: tick {} is held by {hold} and {outstanding} of the package(s) it \
                     names were still being read after {:.0} ms; the picture is prepared without \
                     them and enters explicit buffering",
                    tick.0,
                    elapsed.as_secs_f64() * 1000.0
                );
                admission_trace::record("picture", &note);
                return Some(note);
            }
            // The hold itself can end while this waits — it expires, or the
            // transport is stopped or seeked — and then this tick is an
            // ordinary picture again and must not be delayed further.
            if !ordered && self.hold_on(tick).is_none() {
                admission_trace::record(
                    "picture",
                    &format!(
                        "tick {} is no longer held after {:.0} ms; the picture is prepared as it \
                         stands",
                        tick.0,
                        elapsed.as_secs_f64() * 1000.0
                    ),
                );
                return None;
            }
            std::thread::sleep(HELD_PICTURE_SETTLE_POLL);
        }
    }

    /// Prepare the packet's scene content. Returns the unported engine
    /// behaviour met on the way, for the accuracy report; whatever raised it
    /// is already left out of the prepared scene. With `timing`, the stages
    /// are also timed for the `LYCORIS_PICTURE_TIMING` line.
    fn prepare_scene(
        &self,
        packet: &mut crate::playback::FramePacket,
        timing: bool,
    ) -> (
        Vec<lycoris_engine::accuracy::UnsupportedBehavior>,
        SceneStages,
    ) {
        let mut accuracy_faults = Vec::new();
        let mut stages = SceneStages::default();
        let mut retained = std::mem::take(&mut packet.prepared_scene);
        if Arc::get_mut(&mut retained).is_none() {
            // A diagnostic clone may retain the old packet. Never mutate a
            // held picture; start a new bounded set in that exceptional case.
            retained = Arc::default();
            stages.cold = Some("fresh");
        }
        if let Some(content) = Arc::get_mut(&mut retained) {
            // Map lights shade actors too. A different prepared map must
            // invalidate every package even when an actor's pose page stayed
            // identical across the transition.
            let previous_map = content.map_pin.as_ref().map(|map| (map.map, map.revision));
            let selected_map = packet.map.as_ref().map(|map| (map.map, map.revision));
            if previous_map != selected_map {
                content.invalidate();
                stages.cold = stages.cold.or(Some("map"));
            }
            // Only content prepared under this map may seed this picture, by
            // the same test that keeps a set's own content.
            let seed = self
                .last_prepared
                .as_deref()
                .filter(|_| content_seed_mode() != ContentSeed::Off)
                .filter(|seed| {
                    seed.map_pin.as_ref().map(|map| (map.map, map.revision)) == selected_map
                });
            let started = timing.then(Instant::now);
            let resolved: Vec<_> = packet
                .placements
                .iter()
                .filter(|placement| placement.package.is_some() && placement.visible)
                .collect();
            let (packages, live) = crate::presentation::compose_scene(packet, &resolved);
            let composed = timing.then(Instant::now);
            stages.packages = packages.len();

            let lights = packet
                .map
                .as_ref()
                .and_then(crate::playback::MapPlacement::lights);
            let fog_camera = crate::presentation::published_game_camera(packet);
            let options = crate::scene_pass::SceneOptions {
                sub_camera_dimensions: packet.global_visual.native_dimensions().map(|d| d.draw),
                fog: packet.map.as_ref().and_then(|map| map.fog),
                polygon_alpha_cap_enabled: packet
                    .global_visual
                    .persistence
                    .is_some_and(|state| state.alpha_cap_enabled),
                ..Default::default()
            };
            let result = content.prepare_picture(
                &packages,
                &live,
                lights,
                self.particles.as_ref(),
                options,
                fog_camera.as_ref(),
                seed,
            );
            if let (Some(started), Some(composed)) = (started, composed) {
                stages.compose = composed.duration_since(started);
                stages.content = composed.elapsed();
            }
            stages.seeded = content.seeded_packages();
            if stages.seeded > 0 && content_seed_mode() == ContentSeed::Verify {
                // The same picture from nothing, compared package by package.
                let mut cold = crate::scene_pass::PreparedSceneContent::default();
                let cold_result = cold.prepare_picture(
                    &packages,
                    &live,
                    lights,
                    self.particles.as_ref(),
                    options,
                    fog_camera.as_ref(),
                    None,
                );
                let difference = match (&result, &cold_result) {
                    (Ok(()), Ok(())) => content.seeded_difference(&cold, &packages),
                    (Err(_), Err(_)) => None,
                    _ => Some("the preparation result".to_owned()),
                };
                eprintln!(
                    "CONTENTSEED tick={} seeded={} identical={}{}",
                    packet.tick.0,
                    stages.seeded,
                    difference.is_none(),
                    difference
                        .map(|difference| format!(" differs={difference}"))
                        .unwrap_or_default(),
                );
            }
            // Pin every address used by the kept content keys until the
            // next successful or failed preparation has stopped reading it.
            content.pins.clone_from(&packet.placements);
            content.map_pin.clone_from(&packet.map);
            content.projectors.clone_from(&self.projectors);
            accuracy_faults.append(&mut content.unsupported);
            if let Err(error) = result {
                packet
                    .diagnostics
                    .push(format!("picture geometry preparation failed: {error}"));
            }

            let facing_fade = crate::presentation::map_facing_fade(packet).map(|fade| {
                format!(
                    "map.facing_fade: tick {} {}",
                    packet.tick.0,
                    fade.nodes
                        .iter()
                        .map(|(tree, node, alpha)| format!("tree {tree} node {node} = {alpha}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            });
            if let Some(line) = facing_fade {
                packet.diagnostics.push(line);
            }
            // The particle lane's own lines from the content build, which is
            // where the light manager and the engine draws meet
            // (`scene_pass::apply_particle_colour_rates`). Only the
            // `particles.` prefix is forwarded: the rest of the content
            // diagnostics belong to the GPU owner's report, and this path runs
            // headless too, where that report does not exist.
            for line in &content.diagnostics {
                let forwarded =
                    line.starts_with("particles.") || line.starts_with("picture.package-left-out");
                if forwarded && !packet.diagnostics.contains(line) {
                    packet.diagnostics.push(line.clone());
                }
            }
            if map_morph_probe_tick(packet.tick.0)
                && let Some(map) = &packet.map
                && let Some(pose) = &map.pose
            {
                // The map is package0 in compose_scene. Read this packet's
                // completed upload bytes, not a freshly evaluated test pose.
                for morph in pose.pose.morph_writes() {
                    eprintln!(
                        "map.morph.play tick={} map={} frame={:?} node={} target={} weight={} pose={:016x} content={:016x} {}",
                        packet.tick.0,
                        map.map,
                        map.animation_frame,
                        morph.node,
                        morph.target_id,
                        morph.weight,
                        map.pose_digest,
                        packet.content,
                        content
                            .morph_vertex_probe(0, morph.node)
                            .unwrap_or_else(|| "upload=absent-or-invalid".to_owned())
                    );
                }
            }
        }
        packet.prepared_scene = retained;
        (accuracy_faults, stages)
    }

    fn fill_map(&mut self, snapshot: &TickSnapshot, packet: &mut crate::playback::FramePacket) {
        // The projector manager's state after this tick's run; empty on every
        // map that has no projector, which leaves the scene untouched.
        self.projectors =
            Some(Arc::clone(&snapshot.map.projectors)).filter(|projectors| !projectors.is_empty());
        let Some(map) = snapshot.map.displayed else {
            return;
        };
        let Some(phases) = snapshot.map.environment_phases.filter(|_| {
            snapshot
                .map
                .background_owner
                .is_some_and(|owner| owner.map == map)
        }) else {
            packet.diagnostics.push(format!(
                "picture: displayed map {map} has no active primary background phase owner"
            ));
            return;
        };
        let transition = snapshot.map.transition;
        // The dependency list, from the session's own published preparation
        // facts, before anything is asked for. A snapshot exists only after the
        // event was prepared, so this read is not a race with the main thread's
        // preload — it is the same list, read where the decision is made.
        self.sync_map_dependencies();

        let mut controls = self.map_controls;
        let day_frame = f64::from(snapshot.map.day_frame());
        controls.day_frame = day_frame;
        controls.environment_phases = Some(phases);
        if let Some(transition) = transition
            && transition.map != map
        {
            // Stage the incoming scene during the outgoing fade, without
            // admitting it as a visible dependency of this picture.
            let (incoming, _) = self.loading.request_map(transition.map, controls);
            self.loading.stage_map(incoming);
        }
        let (key, discovered) = self.loading.request_map(map, controls);
        self.loading.stage_map(key);
        // The map's own disclosures are the same every tick, so they are stated
        // when the map changes and not once per picture: the tick path
        // allocates a diagnostic only where there is a new fact.
        let announce = self.map_announced != Some(key);
        self.map_announced = Some(key);
        if announce && !discovered {
            packet.diagnostics.push(format!(
                "picture: map {map} was not named by the PreparedEvent dependency list, so its \
                 archive is being read during play; plan section 3 makes an unexpected dependency \
                 an explicit buffering state and any such buffering fails uninterrupted-playback \
                 acceptance"
            ));
        }
        let map_state = self.loading.map(key);
        if announce {
            let state = match &map_state {
                Some(MapState::Ready(_)) => "ready",
                Some(MapState::Pending) => "pending",
                Some(MapState::Unavailable { .. }) => "error",
                None => "missing",
            };
            admission_trace::record(
                "picture",
                &format!("tick {} first displays map {map}: {state}", snapshot.tick.0),
            );
        }
        match map_state {
            Some(MapState::Ready(scene)) => {
                let items: usize = scene
                    .prepared
                    .placements
                    .iter()
                    .map(|placement| placement.items)
                    .sum();
                // The scene's own disclosures belong to the first picture that
                // draws it, which is not the picture that first asked for it.
                let announce = self.map_drawn != Some(key);
                self.map_drawn = Some(key);
                if announce {
                    if let Some(transition) = transition {
                        packet.diagnostics.push(format!(
                            "picture: a map transition to {} (slot {} → {}, started at tick {}, \
                             {} fade frames) is under way; the picture draws displayed map {map}",
                            transition.map,
                            transition.from_slot,
                            transition.to_slot,
                            transition.started_tick,
                            transition.fade_frames,
                        ));
                    }
                    for note in &scene.notes {
                        packet.diagnostics.push(format!("picture: {note}"));
                    }
                }

                let animation_frame = snapshot.map.animation_frame();
                let mut light_notes = Vec::new();
                let mut live_ambient = match scene
                    .prepared
                    .live_ambient_at_frame(day_frame, phases.ambient)
                {
                    Ok(ambient) => ambient,
                    Err(error) => {
                        light_notes.push(format!(
                            "picture: map ambient could not be sampled at live day frame \
                             {day_frame} ({error}); the structurally prepared ambient remains"
                        ));
                        None
                    }
                };
                let mut live_fog = match scene
                    .prepared
                    .live_fog_at_frames(phases.fog_distance, phases.fog_colour_controls)
                {
                    Ok(fog) => fog,
                    Err(error) => {
                        light_notes.push(format!(
                            "picture: map fog could not be sampled at live day frame {day_frame} \
                             ({error}); the map-authored fog day channels remain unavailable"
                        ));
                        None
                    }
                };
                let day_only = std::env::var_os("LYCORIS_LIGHT_RATE")
                    .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("day"));
                let rate_animation_frame = if day_only { None } else { animation_frame };

                let live_rates = match scene.prepared.live_light_rates_with_objects_at_frame(
                    phases.background,
                    rate_animation_frame,
                    &snapshot.map.object_animation.frames,
                ) {
                    Ok(rates) => {
                        self.map_facts.live_rates = Some(rates.clone());
                        Some(rates)
                    }
                    Err(error) => {
                        light_notes.push(format!(
                            "picture: map light rates could not be sampled at live day frame \
                             {day_frame} and map frame {} ({error}); structurally prepared rates \
                             remain",
                            rate_animation_frame
                                .map_or_else(|| "none".to_owned(), |frame| frame.to_string())
                        ));
                        None
                    }
                };
                if let (Some(retained), Some(ambient)) =
                    (snapshot.map.ambient, live_ambient.as_mut())
                {
                    ambient.manager_310 = retained;
                    ambient.source = lycoris_render::ambient::AmbientSource::RetainedEnvironment;
                }
                let mut lights = scene.lights.as_ref().map(|base| {
                    let (bindings, notes) = crate::map_view::tick_map_lighting(
                        base,
                        live_ambient.as_ref(),
                        live_rates.as_ref(),
                    );
                    light_notes.extend(notes);
                    bindings
                });
                // The map's flare layouts live in the engine's map state.
                if let Some(bindings) = lights.as_mut() {
                    let owner = bindings.source.clone();
                    bindings.attach_lens_flare_streaks(&owner, &snapshot.map.lens_flares);
                }

                if let (Some(retained), Some(bindings)) = (snapshot.map.ambient, lights.as_mut()) {
                    bindings.ambient = retained;
                    bindings.ambient_source =
                        lycoris_render::ambient::AmbientSource::RetainedEnvironment;
                }
                // SAF entry types 332-335 store the light manager's hemisphere
                // colours; while hemisphere lighting is on, the shading takes
                // the hemisphere coefficient's ambient and its directional row.
                if let Some(bindings) = lights.as_mut() {
                    bindings.store_hemisphere(snapshot.map.hemisphere);
                    if let Some(ambient) = bindings.hemisphere_390(bindings.ambient) {
                        bindings.ambient = ambient;
                    }
                }

                let (pose, pose_notes) =
                    match scene.prepared.map_pose_with_objects_and_root_at_frame(
                        phases.background,
                        animation_frame,
                        &snapshot.map.object_animation.frames,
                        snapshot
                            .map
                            .root_position_before_animation
                            .map(|root| (root.node, root.position)),
                    ) {
                        Ok(Some(pose)) => {
                            let note = pose.summary();
                            (
                                Some(std::sync::Arc::new(pose)),
                                vec![format!("picture: {note}")],
                            )
                        }
                        Ok(None) => (None, Vec::new()),
                        Err(error) => (
                            None,
                            vec![format!(
                                "picture: map animation pose not sampled at frame {} ({error})",
                                animation_frame
                                    .map_or_else(|| "none".to_owned(), |frame| format!("{frame}")),
                            )],
                        ),
                    };
                // Wave modifiers write the tree's vertices every Run, so a map
                // with any keeps a live pose even without a slot-4 animation.
                let mut pose_notes = pose_notes;
                let (pose, wave_pose) = if snapshot.map.waves.is_empty() {
                    (pose, None)
                } else {
                    match pose {
                        Some(sampled) => {
                            let mut sampled = (*sampled).clone();
                            match sampled.pose.push_waves(&snapshot.map.waves) {
                                Ok(()) => (Some(std::sync::Arc::new(sampled)), None),
                                Err(error) => {
                                    pose_notes.push(format!(
                                        "picture: map wave modifier grids not attached ({error})"
                                    ));
                                    (Some(std::sync::Arc::new(sampled)), None)
                                }
                            }
                        }
                        None => {
                            let mut stored = lycoris_render::pose::ScenePose::stored();
                            match stored.push_waves(&snapshot.map.waves) {
                                Ok(()) => (None, Some(std::sync::Arc::new(stored))),
                                Err(error) => {
                                    pose_notes.push(format!(
                                        "picture: map wave modifier grids not attached ({error})"
                                    ));
                                    (None, None)
                                }
                            }
                        }
                    }
                };
                // Billboard nodes turn to the current camera every Run, so a
                // map with any keeps a live pose too.
                let billboards = &scene.prepared.billboards;
                let (pose, wave_pose) = match snapshot.camera_frame {
                    Some(camera) if !billboards.is_empty() => {
                        let turned = match &pose {
                            Some(sampled) => {
                                let mut sampled = (**sampled).clone();
                                billboards
                                    .apply(&mut sampled.pose, &camera.world)
                                    .map(|()| (Some(std::sync::Arc::new(sampled)), None))
                            }
                            None => {
                                let mut stored = wave_pose.as_deref().cloned().unwrap_or_default();
                                billboards
                                    .apply(&mut stored, &camera.world)
                                    .map(|()| (None, Some(std::sync::Arc::new(stored))))
                            }
                        };
                        match turned {
                            Ok(turned) => turned,
                            Err(error) => {
                                pose_notes.push(format!(
                                    "picture: map billboard nodes not turned to camera ({error})"
                                ));
                                (pose, wave_pose)
                            }
                        }
                    }
                    _ => (pose, wave_pose),
                };
                // Slot 0's object visibility (named, landscape and battle
                // writes and the attach seeds) gives each object its value and
                // bit 0x40, which can show an object the file hides at spawn.
                let sampled = pose
                    .as_ref()
                    .map(|pose| &pose.pose)
                    .or(wave_pose.as_deref());
                let object_frame = match scene.prepared.object_visibility_frame(
                    &snapshot.map.object_visibility,
                    sampled,
                    &snapshot.map.object_rates,
                ) {
                    Ok(frame) => frame,
                    Err(error) => {
                        pose_notes.push(format!(
                            "picture: the map's object visibility could not be resolved \
                             ({error}); objects keep the file's visibility"
                        ));
                        None
                    }
                };
                let (pose, wave_pose) = match &object_frame {
                    Some(frame) => match scene.prepared.pose_with_object_visibility(
                        frame,
                        pose.clone(),
                        wave_pose.clone(),
                    ) {
                        Ok(posed) => posed,
                        Err(error) => {
                            pose_notes.push(format!(
                                "picture: the map's object visibility could not be applied to \
                                 its pose ({error}); objects it shows that the file hides stay \
                                 hidden"
                            ));
                            (pose, wave_pose)
                        }
                    },
                    None => (pose, wave_pose),
                };
                let pose_digest = pose
                    .as_ref()
                    .map(|pose| &pose.pose)
                    .or(wave_pose.as_deref())
                    .map_or(0, lycoris_render::map_pose::pose_digest);
                let pose_parts = pose
                    .as_ref()
                    .map(|pose| &pose.pose)
                    .or(wave_pose.as_deref())
                    .map_or_else(
                        lycoris_render::map_pose::PoseDigestParts::default,
                        lycoris_render::map_pose::pose_digest_parts,
                    );
                let hidden_nodes = scene
                    .prepared
                    .live_hidden_nodes(&snapshot.map.visibility, object_frame.as_ref());
                // The engine's LOD bits of the first tree's group members.
                let lod_hidden =
                    scene
                        .prepared
                        .object_visibility
                        .as_ref()
                        .map_or_else(Vec::new, |prepared| {
                            lycoris_engine::lod::hidden_nodes(
                                snapshot.map.lod_members.get(&map),
                                prepared.tree().lod_groups(),
                            )
                        });
                // Per object when a background zone change after the hide
                // shows objects.
                let display_visible = scene.prepared.display_visible(&snapshot.map.visibility);

                // A limit's background tint multiplies the map's own colour
                // and, below, the fog colour.
                let tint = snapshot.map.background_tint;
                let mut colour_rate = snapshot.map.colour_rate;
                for (rate, tint) in colour_rate.iter_mut().zip(tint) {
                    *rate *= f32::from(tint) / 128.0;
                }

                let mut environment_colour = snapshot.map.environment_colour;

                if let Some(fog) = &mut live_fog {
                    fog.apply_event_colour(
                        environment_colour,
                        snapshot.map.environment_colour_animation_active,
                    );
                    environment_colour = Some(fog.environment_colour);
                    // SAF entry types 82-88 on the active camera's FOGCOL and
                    // rates. A store this frame's world fog came after stands
                    // only where the world fog has no fog colour controller or
                    // colour animation, fog near or fog far controller to write
                    // that field.
                    let stores = snapshot.map.camera_fog.standing(
                        fog.channels.colour.present()
                            || snapshot.map.environment_colour_animation_active,
                        fog.channels.near_rate.present(),
                        fog.channels.far_rate.present(),
                    );
                    if !stores.is_empty() {
                        fog.camera.colour_540 = stores.colour_word(fog.camera.colour_540);
                        if let Some(rate) = stores.far_rate_550 {
                            fog.camera.set_fog_far_rate(rate);
                        }
                        if let Some(rate) = stores.near_rate_554 {
                            fog.camera.set_fog_near_rate(rate);
                        }
                    }
                }
                let fog = match live_fog
                    .as_ref()
                    .map(crate::scene_pass::SceneFog::from_state)
                    .transpose()
                {
                    Ok(fog) => fog.map(|fog| fog.tinted(tint)),
                    Err(error) => {
                        light_notes.push(format!(
                            "picture: live map fog could not be reduced for rendering ({error}); \
                             this picture is drawn without fog"
                        ));
                        None
                    }
                };

                if let Some(pose) = &pose {
                    if lights.is_none() {
                        lights = scene.lights.clone();
                    }
                    if let Some(bindings) = &mut lights
                        && let Err(error) = bindings.apply_map_pose(pose)
                    {
                        light_notes
                            .push(format!("lighting: animated light matrix refused ({error})"));
                    }
                }
                let light_shadows = snapshot.map.visibility.light_shadows();
                if !light_shadows.is_empty() {
                    if lights.is_none() {
                        lights = scene.lights.clone();
                    }
                    if let Some(bindings) = &mut lights {
                        bindings.apply_light_shadows(light_shadows);
                    }
                }
                self.map_facts.pose_tracks = pose.as_ref().map(|pose| pose.animated_tracks());
                self.map_facts.day_frame = Some(snapshot.map.day_frame());
                self.map_facts.live_ambient = live_ambient;
                self.map_facts.live_fog = live_fog;
                // The rates are the same every tick in shape and differ only in
                // value, so the notes are stated when the map changes and not
                // once per picture, exactly as the scene's own are.
                if announce {
                    for note in light_notes.into_iter().chain(pose_notes) {
                        packet.diagnostics.push(note);
                    }
                }
                self.map_facts.pictures = self.map_facts.pictures.saturating_add(1);
                self.map_facts.items = items;
                self.map_facts.items_total =
                    self.map_facts.items_total.saturating_add(items as u64);
                self.map_facts.scene = Some(scene.summary());
                self.map_facts.animation_frame = animation_frame;
                packet.map = Some(MapPlacement {
                    object_registration: snapshot.map.object_registration,
                    renderer_constructor_flags_59d: snapshot.map.renderer_constructor_flags_59d,
                    object_alphas: snapshot.map.object_display.clone(),
                    object_rates: snapshot.map.object_rates.clone(),
                    palette_morphs: snapshot.map.palette_morphs.clone(),
                    lights,
                    animation_frame,
                    pose,
                    wave_pose,
                    pose_digest,
                    pose_parts,
                    map,
                    revision: key.revision,
                    disk: scene.prepared.disk,
                    address: scene.prepared.address.clone(),
                    receiver: scene.prepared.is_receiver(),
                    items,
                    hidden_by_script: scene.hidden_nodes.len(),
                    hidden_nodes,
                    lod_hidden,
                    display_visible,
                    colour_rate,
                    environment_colour,
                    camp_clear: snapshot.map.camp_clear,
                    fog,
                    transition: transition.map(|transition| transition.map),
                    scene,
                });
            }
            Some(MapState::Pending) | None => {
                packet.buffering = packet.buffering.saturating_add(1);
                self.map_facts.buffering = self.map_facts.buffering.saturating_add(1);
                // Announced once per map; the counter carries how many pictures
                // it cost, and `packet.buffering` is what the presenter turns
                // into the explicit `Buffering` state on every one of them.
                if announce {
                    packet.diagnostics.push(match transition {
                        Some(transition) => format!(
                            "picture: displayed map {map} during the transition to {} started at \
                             tick {} is buffering: its archive is still being prepared",
                            transition.map, transition.started_tick
                        ),
                        None => format!(
                            "picture: map {map} is still being prepared, so this picture draws no \
                             map"
                        ),
                    });
                }
            }
            Some(MapState::Unavailable { reason }) => {
                if announce {
                    packet
                        .diagnostics
                        .push(format!("picture: map unavailable: {reason}"));
                }
            }
        }
    }

    fn fill_particles(
        &mut self,
        snapshot: &TickSnapshot,
        packet: &mut crate::playback::FramePacket,
    ) {
        self.particles = None;
        // No particle content until this tick prepares one: a packet that draws
        // no particle contributes nothing to the presenter's content word.
        packet.particle_content = 0;
        // `LYCORIS_PARTICLE_DRAW=off` is this pass's measurement switch, so a
        // before/after pair comes out of **one** build, the same way
        // `LYCORIS_SHADOW_ABLATE` works for the shadow pass. It is off only when
        // the variable says so, and the picture says which it ran under.
        if std::env::var_os("LYCORIS_PARTICLE_DRAW").is_some_and(|value| value == "off") {
            if !snapshot.sprites.is_empty() {
                packet.diagnostics.push(format!(
                    "particles.ablated: LYCORIS_PARTICLE_DRAW=off, so this picture's {} live \
                     element(s) are prepared and not drawn. A measurement switch, never an \
                     acceptance configuration",
                    snapshot.sprites.len()
                ));
            }
            return;
        }

        let mut candidates: Vec<ParticleSource<'_>> = Vec::new();
        if let Some(map) = snapshot.particle_map.as_ref() {
            candidates.push(ParticleSource {
                pack: &map.pack,
                bindings: &map.bindings,
                model_index: crate::map_view::MAP_MODEL_INDEX,
                owner: format!("map {}", map.pack.map),
                drawn: true,
                colour_rate: [1.0; 4],
                object_colour_rates: &[],
                object_rates_complete: false,
                node_visibility: &[],
                specified_camera: false,
            });
        }
        for actor in &snapshot.particle_actors {
            candidates.push(ParticleSource {
                pack: &actor.pack,
                bindings: &actor.bindings,
                model_index: u32::from(actor.actor.index).saturating_add(ACTOR_MODEL_INDEX_BASE),
                owner: format!("actor slot {} disk {}", actor.actor.index, actor.disk.0),
                drawn: actor.drawn,
                colour_rate: actor.colour_rate,
                object_colour_rates: &actor.object_colour_rates,
                object_rates_complete: true,
                node_visibility: &actor.node_visibility,
                specified_camera: snapshot
                    .actors
                    .iter()
                    .find(|entry| entry.id == actor.actor)
                    .is_some_and(|entry| entry.clone_of.is_none() || entry.bustup_camera.is_some()),
            });
        }
        if candidates.is_empty() && snapshot.tails.is_empty() && snapshot.kh2_trails.is_empty() {
            if !snapshot.sprites.is_empty() {
                packet.diagnostics.push(format!(
                    "particles.unbound-engines: {} live element(s) have no particle presentation; not drawn",
                    snapshot.sprites.len()
                ));
            }
            return;
        }

        let mut sources: Vec<crate::scene_pass::ParticleSourceDraws> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut live_total = 0usize;
        let mut used: Vec<String> = Vec::new();
        for source in &candidates {
            let digest = source.pack.content_digest.clone();
            if !source.drawn {
                used.push(digest);
                continue;
            }
            if !self.particle_packs.iter().any(|(held, _)| *held == digest) {
                match lycoris_render::particle_draw::prepare_pack(source.pack) {
                    Ok(prepared) => self.particle_packs.push((digest.clone(), prepared)),
                    Err(error) => {
                        packet.diagnostics.push(format!(
                            "particles.pack-refused: {} ({error}); no particle drawn from it",
                            source.pack.source_address
                        ));
                        continue;
                    }
                }
            }
            used.push(digest.clone());
            let Some((_, prepared)) = self.particle_packs.iter().find(|(held, _)| *held == digest)
            else {
                continue;
            };
            let mut source_notes = Vec::new();
            // The unbound note is the **picture's**, not this pack's: every
            // other owner's engines are in the same published sprite page and
            // would each be named unbound by every pack but their own.
            let visible_bindings: Vec<(usize, usize)> = source
                .bindings
                .iter()
                .map(|b| (b.engine, b.material))
                .filter(|(_, material)| {
                    let Some(node) = source.pack.tree.get(*material) else {
                        return true;
                    };
                    particle_node_visible(source.node_visibility, node.node_index)
                })
                .collect();
            let mut draws = match lycoris_render::particle_draw::map_draws_of(
                source.pack,
                prepared,
                &visible_bindings,
                &snapshot.sprites,
                source.model_index,
                &mut source_notes,
                false,
            ) {
                Ok(draws) => draws,
                Err(error) => {
                    packet.diagnostics.push(format!(
                        "particles.draw-refused: {} ({error}); no particle drawn from {}",
                        source.pack.source_address, source.owner
                    ));
                    continue;
                }
            };
            for draw in &mut draws {
                draw.screen_locked &= source.specified_camera;
                let Some((index, binding)) = source.bindings.iter().enumerate().find(|(_, b)| {
                    source
                        .pack
                        .tree
                        .get(b.material)
                        .is_some_and(|node| node.node_index == draw.node_index as usize)
                }) else {
                    continue;
                };
                let mut rate = source
                    .object_colour_rates
                    .get(index)
                    .copied()
                    .unwrap_or([1.; 4]);
                if !source.object_rates_complete {
                    rate = std::array::from_fn(|lane| source.colour_rate[lane] * rate[lane]);
                }
                rate[3] *= binding.facing_alpha_bits.map_or(1., f32::from_bits);
                draw.set_programmable_colour_rate(rate);
            }

            let live: usize = draws.iter().map(|draw| draw.elements.len()).sum();
            live_total += live;
            if live != 0 && !self.particle_notes.contains(&digest) {
                self.particle_notes.push(digest.clone());
                source_notes.extend(prepared.notes.iter().cloned());
                let submitting = draws
                    .iter()
                    .filter(|draw| !draw.elements.is_empty())
                    .count();
                let nodes: Vec<u32> = draws.iter().map(|draw| draw.node_index).collect();
                let buckets: std::collections::BTreeSet<u8> =
                    draws.iter().map(|draw| draw.bucket).collect();
                let blends: std::collections::BTreeSet<&str> =
                    draws.iter().map(|draw| draw.blend.name()).collect();
                let spheres: Vec<String> = draws
                    .iter()
                    .map(|draw| {
                        format!(
                            "node {} centre ({:.4}, {:.4}, {:.4}) radius {:.4}",
                            draw.node_index,
                            draw.sphere.center[0],
                            draw.sphere.center[1],
                            draw.sphere.center[2],
                            draw.sphere.radius
                        )
                    })
                    .collect();
                source_notes.push(format!(
                    "particles.ordered-draw: {} {}: {} engine(s) from {} tree node(s) {nodes:?}, {submitting} submitting a chain at tick {} with {live} live element(s); bucket(s) {buckets:?}, blend(s) {blends:?}; get bounding sphere {spheres:?}. One chain per engine (make tag debug); together emitters contribute none",
                    source.pack.source_address,
                    source.owner,
                    draws.len(),
                    source.pack.tree.len(),
                    snapshot.tick.0,
                ));
            }
            notes.append(&mut source_notes);
            sources.push(crate::scene_pass::ParticleSourceDraws {
                pack: std::sync::Arc::clone(source.pack),
                draws,
                persistence_flags_59d: snapshot.map.renderer_constructor_flags_59d,
            });
        }
        // Drop the draw facts of any owner this tick no longer names, so the
        // cache stays bounded by the live owners rather than by the session.
        self.particle_packs
            .retain(|(digest, _)| used.contains(digest));
        self.particle_notes.retain(|digest| used.contains(digest));
        // Elements whose engine no owner published a binding for: the union,
        // once, rather than once per source.
        let owned: usize = snapshot
            .sprites
            .iter()
            .filter(|element| {
                candidates.iter().any(|source| {
                    source
                        .bindings
                        .iter()
                        .any(|binding| binding.engine == element.engine)
                })
            })
            .count();
        if owned < snapshot.sprites.len() {
            notes.push(format!(
                "particles.unbound-engines: {} of {} published live element(s) belong to engines with no published material owner (a together emitter's partner, or a tree whose owner published no binding; search particle debug); they are counted and not drawn",
                snapshot.sprites.len() - owned,
                snapshot.sprites.len()
            ));
        }
        if sources.len() > 1 && live_total != 0 {
            notes.push(format!(
                "particles.multi-source-draw: {} particle source(s) submit chains in this picture ({live_total} live element(s) in total); make tag builds one chain per engine whatever package owns it, and SceneParticles now carries the source per draw",
                sources.len()
            ));
        }
        if sources.is_empty() && snapshot.tails.is_empty() && snapshot.kh2_trails.is_empty() {
            return;
        }
        // Every particle fact is a **picture** fact, so it reaches the run
        // report's notes rather than only the scene's own diagnostics. The
        // status walk drops a line it has already recorded, so a per-tick note
        // is stated once.
        packet.diagnostics.extend(notes.iter().cloned());
        let particles = crate::scene_pass::SceneParticles {
            tick: snapshot.tick.0,
            // One immutable page per tick, pinned for the life of the content
            // prepared from it. Its **address** is not the identity: see
            // `SceneParticles::digest`.
            page: Some(std::sync::Arc::new(snapshot.sprites.clone())),
            sources,
            tails: snapshot
                .tails
                .iter()
                .chain(&snapshot.kh2_trails)
                .cloned()
                .collect(),
            notes,
        };
        // What the presenter compares. A picture's particles are part of what
        // it draws, so they belong in its content word: without them a tick in
        // which only the fire moved is an unchanged content word, the presenter
        // skips `ScenePass::rewrite_content` for that picture, and it keeps the
        // previous tick's quads and colours.
        packet.particle_content = particles.digest();
        if crate::scene_pass::particle_probe() {
            eprintln!(
                "particles.probe published tick={} page={:#018x} digest={:016x} elements={} \
                 sources={}",
                snapshot.tick.0,
                particles
                    .page
                    .as_ref()
                    .map_or(0, |page| std::sync::Arc::as_ptr(page) as usize),
                particles.digest(),
                snapshot.sprites.len(),
                particles.sources.len(),
            );
        }
        self.particles = Some(particles);
    }

    fn fill(&mut self, snapshot: &TickSnapshot, packet: &mut crate::playback::FramePacket) {
        self.prepared_fill = self.prepared_fill.wrapping_add(1);
        packet.global_visual = snapshot.global_visual.clone();
        let mut identity = lycoris_core::digest::Digest::new();
        identity.update(snapshot.digest().as_bytes());
        packet.prepared_identity = identity.finish();
        self.fill_particles(snapshot, packet);
        // The camera. A snapshot that published no camera is reported as "no
        // script camera" and the view falls back to the free camera. An
        // all-zero camera is not treated as a real one.
        let camera = snapshot.camera;
        packet.camera = CameraPlan {
            position: [camera.position.x, camera.position.y, camera.position.z],
            target: [camera.target.x, camera.target.y, camera.target.z],
            fov: camera.fov,
            widescreen: camera.widescreen,
            // A `CameraFrame` is the whole projection `CameraSystem::run`
            // produced. Without one there is no script camera: the
            // position/target/fov triple alone carries no viewport, angle or
            // near, so it is **not** promoted into one.
            frame: snapshot.camera_frame,
            script_camera: snapshot.camera_frame.is_some(),
            event_framing: camera.event_framing,
            selected: camera.selected,

            focus: snapshot.map.focus,
        };
        packet.overlay.fade = snapshot.fade;
        packet.dissolve = snapshot.dissolve;
        packet.battle_in = snapshot.battle_in;
        packet.myopia = snapshot.myopia;
        packet.mosaics.clone_from(&snapshot.mosaics);
        packet.kh2_frame_history = snapshot.kh2_frame_history;
        packet.light_filters = Some(snapshot.map.light_filters);
        packet
            .overlay
            .script_sprites
            .clone_from(&snapshot.script_sprites);
        packet
            .overlay
            .open_windows
            .extend_from_slice(&snapshot.messages.open_windows);
        packet.overlay.unresolved_message_commands = snapshot.messages.unresolved_commands;
        packet.overlay.message = Some(snapshot.message.clone());
        packet.overlay.camp_menu = snapshot.camp_menu.clone();
        packet.overlay.camp_presentation = snapshot.camp_presentation.clone();
        packet.overlay.battle_windows = snapshot.battle_windows.clone();
        packet.overlay.debug_text = snapshot.debug_text.clone();
        packet.overlay.in_game_pause = snapshot.in_game_pause;
        #[cfg(feature = "step2-debug")]
        {
            packet.overlay.debug_menu = snapshot.debug_menu.clone();
            packet.overlay.debug_free_camera = snapshot.debug_free_camera;
        }

        // The map the actors stand on, before them in the packet exactly as it
        // is before them in the paint order.
        self.fill_map(snapshot, packet);

        // Package identity stays in character-slot order; the game's model
        // registration serials carry the independent paint-order tie-break.
        let mut poses = PoseCursor::new(&snapshot.poses);
        let mut tree_lights: Vec<TreeLightRequest> = Vec::new();
        for actor in &snapshot.actors {
            let model_index = u32::from(actor.id.index).saturating_add(ACTOR_MODEL_INDEX_BASE);

            let yaw_only = lycoris_render::published::posture_is_yaw_only(actor.placement.posture);
            if !yaw_only {
                self.facts.not_yaw_only = self.facts.not_yaw_only.saturating_add(1);
            }
            let root = match lycoris_render::published::placement_matrix(actor.placement) {
                Ok(root) => root,
                Err(error) => {
                    packet.diagnostics.push(format!(
                        "picture: character {} publishes a placement that does not compose \
                         ({error}); its translated position is used and its posture is not",
                        actor.character
                    ));
                    lycoris_assets::transform::translated_root([
                        actor.placement.position.x,
                        actor.placement.position.y,
                        actor.placement.position.z,
                    ])
                    .unwrap_or(lycoris_assets::transform::NodeMatrices {
                        base: IDENTITY_ROWS,
                        world: IDENTITY_ROWS,
                    })
                }
            };
            let mut placement = ScenePlacement {
                model_camera_binding: actor.model_camera_binding(),
                actor: actor.id,
                character: actor.character,
                variant: actor.variant,
                disk: actor.file,
                selector: actor.modelling_selector,
                address: None,
                package: None,
                prepared_materials: None,
                tree_segment: 0,
                tree_offset: 0,
                root,
                pose: None,
                pose_word: 0,
                page: None,
                pose_tracks: 0,
                pose_bound: 0,
                pose_unbound: 0,
                yaw_only,
                model_index,
                object_registration: actor.object_registration,
                position: [
                    actor.placement.position.x,
                    actor.placement.position.y,
                    actor.placement.position.z,
                ],
                yaw: actor.placement.posture.yaw,
                visible: actor.visible,
                items: 0,
                triangles: 0,
                hidden_at_spawn: 0,
                unresolved: None,

                palette_morph: actor.palette_morph,

                colour_rate: actor.colour_rate,
                node_colour_rates: actor.node_colour_rates.clone(),
                node_palette_morphs: actor.node_palette_morphs.clone(),
                texture_modifiers: actor.texture_modifiers.clone(),
                waves: actor.waves.clone(),
                shadow_colour_rate: {
                    let mut rate = actor.colour_rate;
                    rate[3] = actor.camera_alpha;
                    rate
                },

                bustup: actor.bustup_camera.and_then(|slot| {
                    let published = snapshot
                        .message
                        .bustup
                        .slots
                        .get(usize::from(slot))
                        .copied()
                        .flatten()?;
                    Some(crate::scene_pass::BustupDraw {
                        slot,
                        offset: published.offset,
                        rotation: published.offset_rotation,
                        nudge: published.camera_nudge,
                        widescreen: snapshot
                            .message
                            .bustup
                            .camera
                            .is_some_and(|camera| camera.widescreen),
                        scissor: actor.scissor,
                    })
                }),
            };
            let Some(disk) = actor.file else {
                placement.unresolved = Some(format!(
                    "character {} has no disk file: entity file lookup accepts no band for it",
                    actor.character
                ));
                packet.placements.push(placement);
                continue;
            };
            let selector = actor.modelling_selector;
            self.loading.request(actor.character, disk, selector);
            match self.loading.get(disk, selector) {
                Some(PackageState::Ready {
                    address,
                    bytes,
                    prepared_materials,
                }) => {
                    let published = poses.next(actor.id);
                    // The published page is carried by `Arc`, not copied: the
                    // session republishes the same page for as long as this
                    // actor's rows do not move, so the presenter can decide in
                    // one pointer comparison whether its uploaded content for
                    // this placement is still the tick's.
                    placement.page = published.map(|published| Arc::clone(&published.tracks));

                    let light_request_start = tree_lights.len();
                    if actor.data_attached && !self.tree_lights_absent.contains(&(disk.0, selector))
                    {
                        let mut drives: Vec<lycoris_render::lighting::TreeLightDrive> = Vec::new();
                        if let Some(published) = published {
                            for track in published.tracks.tracks() {
                                let pose = track.pose;
                                if pose.light_intensity.is_none()
                                    && pose.light_colour.iter().all(Option::is_none)
                                {
                                    continue;
                                }
                                push_tree_light_drive(
                                    &mut drives,
                                    lycoris_render::lighting::TreeLightDrive {
                                        name: String::from_utf8_lossy(track.name()).into_owned(),
                                        intensity: pose.light_intensity,
                                        colour: pose.light_colour,
                                    },
                                );
                            }
                        }
                        tree_lights.push(TreeLightRequest {
                            key: (disk.0, selector),
                            owner: format!(
                                "actor slot {} character {} disk {} model {}",
                                actor.id.index,
                                actor.character,
                                disk.0,
                                PackageKey {
                                    disk: disk.0,
                                    selector
                                }
                                .model()
                            ),
                            package: Arc::clone(&bytes),
                            root,
                            drives,
                            pose: None,
                            lens_flares: Arc::clone(&actor.lens_flares),
                            actor_slot: actor.id.index,
                        });
                    }

                    let face = snapshot.face.for_actor(actor.id, actor.clone_of);
                    let posed = match apply_pose(
                        &bytes,
                        published,
                        &actor.shadows,
                        Some(&actor.head_look),
                        actor.eye_uv.as_ref(),
                        face,
                        actor.camera_alpha,
                        &actor.node_colour_rates,
                        &actor.node_scales,
                        &actor.node_visibility,
                        &actor.texture_modifiers,
                        &actor.waves,
                        &mut packet.poses,
                    ) {
                        Ok(posed) => posed,
                        Err(error) => {
                            placement.unresolved = Some(format!("{address}: {error}"));
                            packet.diagnostics.push(format!(
                                "picture: {address} carries no poseable hierarchy: {error}"
                            ));
                            packet.placements.push(placement);
                            continue;
                        }
                    };
                    placement.tree_segment = posed.tree_segment;
                    placement.tree_offset = posed.tree_offset;
                    placement.pose = Some(posed.pose);
                    if let Some(request) = tree_lights.get_mut(light_request_start) {
                        request.pose = Some(posed.pose);
                    }
                    placement.pose_word = posed.word;
                    if let Some(stats) = posed.stats {
                        placement.pose_tracks = stats.tracks;
                        placement.pose_bound = stats.bound;
                        placement.pose_unbound = stats.unbound;
                        self.facts.applied = self.facts.applied.saturating_add(1);
                        self.facts.tracks = self.facts.tracks.saturating_add(stats.tracks as u64);
                        self.facts.bound = self.facts.bound.saturating_add(stats.bound as u64);
                        self.facts.unbound =
                            self.facts.unbound.saturating_add(stats.unbound as u64);
                        self.facts.rotation_axis_lanes = self
                            .facts
                            .rotation_axis_lanes
                            .saturating_add(stats.rotation_axis_lanes as u64);
                        self.facts.rotation_axis_applied = self
                            .facts
                            .rotation_axis_applied
                            .saturating_add(stats.rotation_axis_applied as u64);
                        self.facts.rotation_axis_unconverted = self
                            .facts
                            .rotation_axis_unconverted
                            .saturating_add(stats.rotation_axis_unconverted as u64);
                        self.facts.uv_shift_lanes = self
                            .facts
                            .uv_shift_lanes
                            .saturating_add(stats.uv_shift_lanes as u64);
                        self.facts.uv_shift_tracks = self
                            .facts
                            .uv_shift_tracks
                            .saturating_add(stats.uv_shift_tracks as u64);
                        self.facts.morph_weights = self
                            .facts
                            .morph_weights
                            .saturating_add(stats.morph_weights as u64);
                        self.facts.head_look_joints = self
                            .facts
                            .head_look_joints
                            .saturating_add(stats.head_look_joints as u64);
                        self.facts.head_look_without_look_node = self
                            .facts
                            .head_look_without_look_node
                            .saturating_add(stats.head_look_without_look_node as u64);
                        self.facts.note_unbound(&stats);
                    }
                    let key = PlacementKey {
                        disk: disk.0,
                        model_camera_binding: placement.model_camera_binding,
                        selector,
                        tree_segment: posed.tree_segment,
                        animation_serial: actor.animation_serial,
                        paint: posed.paint,
                    };
                    let prepared = match self.prepared.get_mut(&key) {
                        Some(prepared) => {
                            self.facts.paint_reused = self.facts.paint_reused.saturating_add(1);
                            prepared.used = self.prepared_fill;
                            prepared.clone()
                        }
                        None => {
                            let pose = packet.poses.get(posed.pose);
                            let prepared = prepare_placement(
                                &bytes,
                                posed.tree_segment,
                                model_index,
                                placement.model_camera_binding,
                                pose,
                            );
                            self.facts.paint_built = self.facts.paint_built.saturating_add(1);
                            match prepared {
                                Ok(prepared) => {
                                    remember_placement(
                                        &mut self.prepared,
                                        key,
                                        prepared.clone(),
                                        self.prepared_fill,
                                    );
                                    prepared
                                }
                                Err(error) => {
                                    placement.unresolved = Some(format!("{address}: {error}"));
                                    packet.diagnostics.push(format!(
                                        "picture: {address} produced no paint items: {error}"
                                    ));
                                    packet.placements.push(placement);
                                    continue;
                                }
                            }
                        }
                    };
                    placement.address = Some(address);
                    placement.package = Some(bytes);
                    placement.prepared_materials = prepared_materials;
                    placement.items = prepared.items;
                    placement.triangles = prepared.triangles;
                    placement.hidden_at_spawn = prepared.hidden_at_spawn;
                    if prepared.diagnostics != 0 {
                        packet.diagnostics.push(format!(
                            "picture: {} scene-preparation diagnostic(s) for character {}",
                            prepared.diagnostics, actor.character
                        ));
                    }
                }
                Some(PackageState::Pending) | None => {
                    packet.buffering = packet.buffering.saturating_add(1);
                    let reason = format!(
                        "picture tick {}: character {} variant {} actor {:?} package (disk {}, \
                         model {}) is still loading",
                        snapshot.tick.0,
                        actor.character,
                        actor.variant,
                        actor.id,
                        disk.0,
                        PackageKey {
                            disk: disk.0,
                            selector
                        }
                        .model()
                    );
                    packet.diagnostics.push(reason.clone());
                    placement.unresolved = Some(reason);
                }
                Some(PackageState::Unavailable { reason }) => {
                    placement.unresolved = Some(reason.clone());
                    packet
                        .diagnostics
                        .push(format!("picture: package unavailable: {reason}"));
                }
            }
            packet.placements.push(placement);
        }
        self.apply_tree_lights(tree_lights, packet);
        // The layout generation is topology only: `layout_key` is the ordered
        // `(model index, disk, tree segment)` of every placement that resolved,
        // so a picture whose actors only moved or changed pose keeps it, and
        // one that gained, lost or reordered an actor replaces it.
        packet.write_layout_key(&mut self.layout_key);
        let (generation, reused) = self.layouts.observe(&self.layout_key);
        packet.layout = generation;
        packet.layout_reused = reused;
        // What changed *inside* the layout: the composed roots and the poses.
        // The presenter compares this against what it last uploaded.
        packet.content = packet.content_word();
    }

    fn apply_tree_lights(
        &mut self,
        requests: Vec<TreeLightRequest>,
        packet: &mut crate::playback::FramePacket,
    ) {
        if requests.is_empty() {
            return;
        }
        // `LYCORIS_TREE_LIGHTS=off` measures the picture without this rule —
        // the map's own manager rows alone — from the **same**
        // binary, so a before/after pair needs no revert build. A measurement
        // switch, never a policy.
        if std::env::var_os("LYCORIS_TREE_LIGHTS")
            .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"))
        {
            return;
        }
        let Some(map) = packet.map.as_mut() else {
            return;
        };
        let mut identities: Vec<String> = Vec::new();
        let mut notes = Vec::new();
        for request in requests {
            // Probe before creating anything. A package with no FSS light node
            // must leave `MapPlacement::lights` exactly as `fill_map` left it —
            // including `None`, which is what makes a map with no authored
            // `TGIL` keep every record's stored vertex colour.
            match crate::materials::LightBindings::light_node_count(&request.package) {
                Ok(0) => {
                    self.tree_lights_absent.insert(request.key);
                    continue;
                }
                Ok(_) => {}
                Err(error) => {
                    self.tree_lights_absent.insert(request.key);
                    identities.push(format!("refused:{}", request.owner));
                    notes.push(format!(
                        "lighting: {} light nodes could not be read ({error}); the manager list \
                         keeps the map's rows alone",
                        request.owner
                    ));
                    continue;
                }
            }
            // The manager list this picture shades with. `MapPlacement::lights`
            // falls back to the preparation's own list, so it is copied before
            // the first append rather than the shared one being mutated.
            let address = map.address.clone();
            let scene_lights = map.scene.lights.clone();
            let bindings = map.lights.get_or_insert_with(|| {
                scene_lights.unwrap_or_else(|| crate::materials::LightBindings::empty(address))
            });
            let pose = request.pose.and_then(|index| packet.poses.get(index));
            match bindings.extend_from_tree_posed(
                &request.owner,
                &request.package,
                request.root,
                &request.drives,
                pose,
            ) {
                Ok(rows) if rows.is_empty() => {
                    self.tree_lights_absent.insert(request.key);
                }
                Ok(rows) => {
                    bindings.attach_actor_lens_flares(
                        &request.owner,
                        request.actor_slot,
                        &request.lens_flares,
                    );
                    for (identity, note) in rows {
                        identities.push(identity);
                        notes.push(format!("tick {}: {note}", packet.tick.0));
                    }
                }
                Err(error) => {
                    // A package whose light node cannot be resolved is named
                    // once and then left alone, exactly as an unposeable
                    // hierarchy is: the picture keeps the map's own lights.
                    self.tree_lights_absent.insert(request.key);
                    identities.push(format!("refused:{}", request.owner));
                    notes.push(format!(
                        "lighting: {} light nodes refused ({error}); the manager list keeps the \
                         map's rows alone",
                        request.owner
                    ));
                }
            }
        }

        let trace = std::env::var_os("LYCORIS_TREE_LIGHTS")
            .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("trace"));
        if !identities.is_empty() && (trace || identities != self.tree_light_notes) {
            self.tree_light_notes = identities;
            packet.diagnostics.extend(notes);
        }
    }
}

/// A 4x4 identity, for the one placement fallback that needs one.
const IDENTITY_ROWS: lycoris_assets::skin::MatrixRows = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Walks the snapshot's `poses` beside its `actors`.
///
/// Both are published in character-slot index order and an actor the animation
/// stage sampled nothing for simply has no row, so
/// one forward cursor answers every actor in one pass rather than searching the
/// list per actor.
struct PoseCursor<'a> {
    poses: &'a [lycoris_engine::session::ActorPosePresentation],
    at: usize,
}

impl<'a> PoseCursor<'a> {
    fn new(poses: &'a [lycoris_engine::session::ActorPosePresentation]) -> Self {
        Self { poses, at: 0 }
    }

    /// The published pose for `actor`, or `None` when the stage sampled none.
    fn next(
        &mut self,
        actor: lycoris_engine::actors::ActorId,
    ) -> Option<&'a lycoris_engine::session::ActorPosePresentation> {
        while let Some(pose) = self.poses.get(self.at) {
            if pose.actor == actor {
                self.at += 1;
                return Some(pose);
            }
            // The rows are a subsequence of the actors, so a row that names a
            // slot **before** this actor belongs to an actor already passed and
            // is skipped; one that names a later slot is left for it.
            if pose.actor.index <= actor.index {
                self.at += 1;
                continue;
            }
            return None;
        }
        None
    }
}

/// What [`apply_pose`] resolved for one placement.
struct PosedPlacement {
    tree_segment: usize,
    tree_offset: usize,
    pose: usize,
    paint: u64,
    word: u64,
    stats: Option<lycoris_render::published::PublishedPoseStats>,
}

fn apply_actor_node_alpha(
    poses: &mut lycoris_render::published::PublishedPoses,
    pose: usize,
    nodes: usize,
    fallback: f32,
    rates: &[lycoris_engine::session::NodeColourRatePresentation],
) -> io::Result<()> {
    if rates.is_empty() {
        return poses.apply_alpha(pose, nodes, fallback);
    }
    let alphas: Vec<_> = (0..nodes)
        .map(|node| {
            let alpha = rates
                .iter()
                .find(|rate| rate.node as usize == node)
                .map_or(fallback, |rate| rate.value[3]);
            (node, alpha)
        })
        .collect();
    poses.apply_node_alphas(pose, nodes, &alphas)
}

fn apply_pose(
    bytes: &[u8],
    published: Option<&lycoris_engine::session::ActorPosePresentation>,
    shadows: &lycoris_engine::animation_shadow::ShadowPublication,
    head_look: Option<&lycoris_engine::session::HeadLookPresentation>,
    eye_uv: Option<&lycoris_engine::head_look::eye::EyeUvOutput>,
    face: Option<&lycoris_engine::face::FacePresentation>,
    camera_alpha: f32,
    node_colour_rates: &[lycoris_engine::session::NodeColourRatePresentation],
    node_scales: &[lycoris_engine::session::NodeScalePresentation],
    node_visibility: &[lycoris_engine::session::NodeVisibilityPresentation],
    texture_modifiers: &[lycoris_engine::session::NodeTextureModifierPresentation],
    waves: &[lycoris_engine::wave_modifier::WavePresentation],
    poses: &mut lycoris_render::published::PublishedPoses,
) -> io::Result<PosedPlacement> {
    let segments = lycoris_formats::chain::segments(bytes, 65536)?;
    let (tree_segment, segment) = segments
        .iter()
        .enumerate()
        .find(|(_, segment)| segment.magic == *b"FSS\0")
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "the package carries no FSS hierarchy",
            )
        })?;
    let tree_offset = segment.offset;
    let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
    let mut uv_modifiers = Vec::new();
    let mut seen_uv = std::collections::BTreeSet::new();
    for row in texture_modifiers {
        if row.mesh.tree_offset != tree_offset {
            continue;
        }
        if let lycoris_engine::animation_texture_modifier::TextureModifierValue::UvShift { lanes } =
            row.value
        {
            if seen_uv.insert(row.mesh.node) {
                uv_modifiers.push((row.mesh.node, lanes.map(f32::from_bits)));
            }
        }
    }
    let Some(published) = published else {
        let pose = poses.push_stored()?;
        poses.apply_shadow_publication(pose, shadows)?;
        poses.apply_visibility(
            pose,
            tree.nodes.len(),
            node_visibility
                .iter()
                .filter(|row| row.hidden_6c_40.is_none())
                .map(|row| (row.node, row.value)),
        )?;
        poses.apply_forced_visibility(
            pose,
            tree.nodes.len(),
            node_visibility
                .iter()
                .filter_map(|row| row.hidden_6c_40.map(|hidden| (row.node, row.value, hidden))),
        )?;
        apply_actor_node_alpha(
            poses,
            pose,
            tree.nodes.len(),
            camera_alpha,
            node_colour_rates,
        )?;
        poses.apply_node_scales(
            pose,
            tree_offset,
            tree.nodes.len(),
            node_scales.iter().map(|row| (row.node, row.value)),
        )?;
        poses.apply_uv_modifiers(pose, tree_offset, tree.nodes.len(), &uv_modifiers)?;
        poses.apply_waves(pose, waves)?;
        if let Some(output) = eye_uv {
            poses.apply_eye_uv(pose, &tree, tree_offset, output)?;
        }
        let (paint, word) = poses
            .get(pose)
            .map(|pose| pose_words(pose, &segments))
            .transpose()?
            .unwrap_or((0, 0));
        return Ok(PosedPlacement {
            tree_segment,
            tree_offset,
            pose,
            paint,
            word,
            stats: None,
        });
    };
    let actor = lycoris_render::published::PublishedActor {
        pose: published,
        head_look,
        eye_uv,
        face,
    };
    let (pose, stats) = poses.push_published(&tree, tree_offset, &actor)?;
    poses.apply_shadow_publication(pose, shadows)?;
    poses.apply_visibility(
        pose,
        tree.nodes.len(),
        node_visibility
            .iter()
            .filter(|row| row.hidden_6c_40.is_none())
            .map(|row| (row.node, row.value)),
    )?;
    poses.apply_forced_visibility(
        pose,
        tree.nodes.len(),
        node_visibility
            .iter()
            .filter_map(|row| row.hidden_6c_40.map(|hidden| (row.node, row.value, hidden))),
    )?;
    apply_actor_node_alpha(
        poses,
        pose,
        tree.nodes.len(),
        camera_alpha,
        node_colour_rates,
    )?;
    poses.apply_node_scales(
        pose,
        tree_offset,
        tree.nodes.len(),
        node_scales.iter().map(|row| (row.node, row.value)),
    )?;
    poses.apply_uv_modifiers(pose, tree_offset, tree.nodes.len(), &uv_modifiers)?;
    poses.apply_waves(pose, waves)?;
    if let Some(output) = eye_uv {
        poses.apply_eye_uv(pose, &tree, tree_offset, output)?;
    }
    let (paint, word) = poses
        .get(pose)
        .map(|pose| pose_words(pose, &segments))
        .transpose()?
        .unwrap_or((0, 0));
    Ok(PosedPlacement {
        tree_segment,
        tree_offset,
        pose,
        paint,
        word,
        stats: Some(stats),
    })
}

fn prepare_placement(
    bytes: &[u8],
    tree: usize,
    model_index: u32,
    model_camera_binding: Option<lycoris_engine::session::ModelCameraBinding>,
    pose: Option<&lycoris_render::pose::ScenePose>,
) -> io::Result<PreparedPlacement> {
    let segments = lycoris_formats::chain::segments(bytes, 65536)?;
    let options = lycoris_render::scene::BuildOptions {
        model_index,
        specified_camera: model_camera_binding.map(|_| false),
        specified_camera_sets_bucket: model_camera_binding
            .is_none_or(lycoris_engine::session::ModelCameraBinding::sets_screen_bucket),
        ..Default::default()
    };
    let stored = lycoris_render::pose::ScenePose::stored();
    let preparation = lycoris_render::scene::build_tree_posed(
        bytes,
        &segments,
        tree,
        &options,
        pose.unwrap_or(&stored),
    )?;
    Ok(PreparedPlacement {
        items: preparation.list.items.len(),
        triangles: preparation
            .list
            .items
            .iter()
            .map(|item| item.triangles as usize)
            .sum(),
        hidden_at_spawn: preparation.hidden_at_spawn.len(),
        diagnostics: preparation.diagnostics.len(),
        used: 0,
    })
}

#[cfg(test)]
#[path = "../tests/unit/picture_worker/tests.rs"]
mod tests;

#[cfg(test)]
include!("../tests/unit/picture_worker/helpers.rs");
