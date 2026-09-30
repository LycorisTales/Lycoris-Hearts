//! The bounded loading service the browsers run on.
//!
//! Plan section 3: one source-read coordinator and at most two decoding
//! workers, with progress and Cancel throughout. The coordinator owns the only
//! `AssetSource` and performs every read; the workers only decode bytes the
//! coordinator handed them. Nothing here touches the GPU, the window or any
//! simulation clock, and completion order carries no meaning beyond display.
use crate::catalog::{
    self, MapRow, ModelDetail, ModelRow, ModelStructure, SlotFacts, SourceIdentity,
};
use lycoris_assets::map_archive::PreparedMapArchive;
use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread,
};

/// Decoding workers. The plan's ceiling, not a tuning knob.
pub const DECODE_WORKERS: usize = 2;
/// In-flight decode items. Bounded so a slow decode stalls reads instead of
/// growing a queue.
const WORK_DEPTH: usize = DECODE_WORKERS;
/// Updates buffered towards the UI before the producers block.
const UPDATE_DEPTH: usize = 256;

fn limit() -> usize {
    DEFAULT_READ_LIMIT as usize
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    ModelIndex,
    MapIndex,
    Package,
    MapScene,
}

impl JobKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::ModelIndex => "Scanning entity packages",
            Self::MapIndex => "Scanning map archives",
            Self::Package => "Loading package",
            Self::MapScene => "Preparing map scene",
        }
    }
}

/// What the caller asks the service to do. Starting any job cancels the one in
/// flight: there is exactly one coordinator.
#[derive(Debug, Clone)]
pub enum Job {
    /// Enumerate kind-0 entity packages, then read and decode each one's
    /// segment chain.
    Models { path: PathBuf },
    /// Enumerate map archives, then read and decode each one's attachments.
    Maps { path: PathBuf },
    /// Read one package and produce its inspector detail plus the bytes the
    /// viewing area uploads.
    Package { path: PathBuf, address: String },
    /// Prepare one map archive's static scene through
    /// `lycoris_render::map_scene::prepare_archive`, under the environment
    /// controls the Maps inspector currently names. The coordinator reads the
    /// archive; a worker does every decode, so a long map prepares with the
    /// same progress and Cancel a corpus scan has.
    MapScene {
        path: PathBuf,
        map: u32,
        controls: Box<crate::map_view::EnvironmentControls>,
    },
    /// Prepare the explicit static volume integration: one map archive's scene
    /// and terrain slots against one hand-chosen FSS attachment of one model.
    VolumePreview {
        path: PathBuf,
        map: u32,
        model_address: String,
        tree: usize,
        node: usize,
    },
}

impl Job {
    fn kind(&self) -> JobKind {
        match self {
            Self::Models { .. } => JobKind::ModelIndex,
            Self::Maps { .. } => JobKind::MapIndex,
            Self::Package { .. } | Self::VolumePreview { .. } => JobKind::Package,
            Self::MapScene { .. } => JobKind::MapScene,
        }
    }
    fn path(&self) -> &Path {
        match self {
            Self::Models { path }
            | Self::Maps { path }
            | Self::Package { path, .. }
            | Self::MapScene { path, .. }
            | Self::VolumePreview { path, .. } => path,
        }
    }
}

pub enum Update {
    Identity(Box<SourceIdentity>),
    ModelIndex(Vec<ModelRow>),
    ModelStructure {
        address: String,
        result: Result<ModelStructure, String>,
    },
    MapIndex(Vec<MapRow>),
    MapSlots {
        map: u32,
        result: Result<([bool; 9], Vec<SlotFacts>), String>,
    },
    Package {
        address: String,
        bytes: Vec<u8>,
        detail: Result<Box<ModelDetail>, String>,
    },
    MapScene {
        map: u32,
        result: Result<Box<crate::map_view::PreparedMap>, String>,
    },
    VolumePreview {
        result: Result<Vec<lycoris_assets::terrain_shadow::PreparedVolumeDraw>, String>,
    },
    Failed(String),
    Finished {
        cancelled: bool,
    },
}

enum Work {
    /// The stored entity entry, still compressed: the worker decodes both the
    /// model chain and the CharaAttrData block out of it.
    Structure {
        address: String,
        entry: Vec<u8>,
    },
    Detail {
        address: String,
        entry: Vec<u8>,
    },
    MapSlots {
        map: u32,
        archive: Box<PreparedMapArchive>,
    },
    MapScene {
        map: u32,
        archive: Box<PreparedMapArchive>,
        controls: Box<crate::map_view::EnvironmentControls>,
    },
    VolumePreview {
        model: Vec<u8>,
        archive: Box<PreparedMapArchive>,
        tree: usize,
        node: usize,
    },
}

struct Running {
    kind: JobKind,
    cancel: Arc<AtomicBool>,
    updates: Receiver<Update>,
    done: Arc<AtomicUsize>,
    total: Arc<AtomicUsize>,
}

#[derive(Default)]
pub struct LoadingService {
    running: Option<Running>,
}

impl Drop for LoadingService {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl LoadingService {
    /// Start `job`, cancelling any job already running.
    pub fn start(&mut self, job: Job) {
        self.cancel();
        let kind = job.kind();
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        let (updates_tx, updates_rx) = sync_channel(UPDATE_DEPTH);
        let (work_tx, work_rx) = sync_channel(WORK_DEPTH);
        let work_rx = Arc::new(Mutex::new(work_rx));
        let mut workers = Vec::new();
        for _ in 0..DECODE_WORKERS {
            let work_rx = Arc::clone(&work_rx);
            let updates = updates_tx.clone();
            let done = Arc::clone(&done);
            let cancel = Arc::clone(&cancel);
            // A worker that cannot be spawned is reported by the coordinator's
            // own progress; the service still functions with fewer workers.
            if let Ok(handle) = thread::Builder::new()
                .name("lycoris-decode".into())
                .spawn(move || decode_worker(&work_rx, &updates, &done, &cancel))
            {
                workers.push(handle);
            }
        }
        drop(work_rx);
        let coordinator_cancel = Arc::clone(&cancel);
        let coordinator_total = Arc::clone(&total);
        let spawned = thread::Builder::new()
            .name("lycoris-source".into())
            .spawn(move || {
                let cancelled = match coordinate(
                    &job,
                    &work_tx,
                    &updates_tx,
                    &coordinator_cancel,
                    &coordinator_total,
                ) {
                    Ok(cancelled) => cancelled,
                    Err(error) => {
                        let _ = updates_tx.send(Update::Failed(error));
                        true
                    }
                };
                // **`Finished` is the last word, and it has to be.**
                // `LoadingService::poll` retires the running job — and with it
                // the only `Receiver<Update>` — the moment it drains a
                // `Finished`, so any update still on its way afterwards is
                // delivered into a disconnected channel and lost. The
                // coordinator only *dispatches* work: a `MapScene` or `Package`
                // selection is decoded by a worker for as long as the archive
                // takes, which is far longer than the frame the coordinator
                // returns in. Sending `Finished` here without waiting therefore
                // dropped every answer whose decode outlived the read, and the
                // Maps browser sat on "Preparing map …" for ever because
                // `Update::MapScene` never reached `MapViewState::finish`.
                //
                // Dropping the work sender ends each worker's `recv`, so
                // joining them is bounded by the item in flight — the same item
                // whose answer the caller is waiting for — and cancellation is
                // still prompt, because a cancelled worker stops between items
                // and a dropped receiver makes its send fail at once.
                drop(work_tx);
                for worker in workers {
                    let _ = worker.join();
                }
                let _ = updates_tx.send(Update::Finished { cancelled });
            });
        if spawned.is_err() {
            return;
        }
        self.running = Some(Running {
            kind,
            cancel,
            updates: updates_rx,
            done,
            total,
        });
    }

    /// Ask the running job to stop. Threads observe the flag between items and
    /// exit; the receiver is dropped so any blocked send fails immediately.
    pub fn cancel(&mut self) {
        if let Some(running) = self.running.take() {
            running.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    pub fn kind(&self) -> Option<JobKind> {
        self.running.as_ref().map(|running| running.kind)
    }

    /// `(done, total)`; `total` is zero until the coordinator has enumerated.
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.running.as_ref().map(|running| {
            (
                running.done.load(Ordering::Relaxed),
                running.total.load(Ordering::Relaxed),
            )
        })
    }

    /// Drain everything produced since the last call. Never blocks.
    pub fn poll(&mut self) -> Vec<Update> {
        let mut drained = Vec::new();
        let mut finished = false;
        if let Some(running) = &self.running {
            while let Ok(update) = running.updates.try_recv() {
                if matches!(update, Update::Finished { .. }) {
                    finished = true;
                }
                drained.push(update);
                if drained.len() >= UPDATE_DEPTH {
                    break;
                }
            }
        }
        if finished {
            self.running = None;
        }
        drained
    }
}

fn stopped(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed)
}

/// Push one item, honouring cancellation while the queue is full.
fn dispatch(work: &SyncSender<Work>, cancel: &AtomicBool, mut item: Work) -> bool {
    loop {
        if stopped(cancel) {
            return false;
        }
        match work.try_send(item) {
            Ok(()) => return true,
            Err(TrySendError::Full(returned)) => {
                item = returned;
                thread::yield_now();
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
}

/// The single source-read thread. Opens the source, identifies the build from
/// its own evidence, enumerates, then reads each item and hands the bytes to a
/// decoding worker.
fn coordinate(
    job: &Job,
    work: &SyncSender<Work>,
    updates: &SyncSender<Update>,
    cancel: &AtomicBool,
    total: &AtomicUsize,
) -> Result<bool, String> {
    let source = open_source(job.path(), DEFAULT_READ_LIMIT).map_err(|error| error.to_string())?;
    let source = source.as_ref();
    let revision = source.revision().map_err(|error| error.to_string())?;
    let path = job.path().display().to_string();
    let identity = catalog::identify(source, &path).ok();
    // Every shipped build shares one group layout, so an unidentified source
    // still classifies; it is the identity that is missing, not the formula.
    let build = identity
        .as_ref()
        .map_or(lycoris_core::GameBuild::Unknown, |identity| {
            identity.build_kind
        });
    if let Some(identity) = identity
        && updates.send(Update::Identity(Box::new(identity))).is_err()
    {
        return Ok(true);
    }
    match job {
        Job::Package { address, .. } => {
            total.store(1, Ordering::Relaxed);
            let entry = catalog::entry_bytes(source, address, limit())
                .map_err(|error| format!("{address}: {error}"))?;
            source
                .validate_revision(&revision)
                .map_err(|error| error.to_string())?;
            Ok(!dispatch(
                work,
                cancel,
                Work::Detail {
                    address: address.clone(),
                    entry,
                },
            ))
        }
        Job::MapScene { map, controls, .. } => {
            total.store(1, Ordering::Relaxed);
            let archive = catalog::map_archive(source, *map, limit())
                .map_err(|error| format!("map {map}: {error}"))?;
            source
                .validate_revision(&revision)
                .map_err(|error| error.to_string())?;
            Ok(!dispatch(
                work,
                cancel,
                Work::MapScene {
                    map: *map,
                    archive: Box::new(archive),
                    controls: controls.clone(),
                },
            ))
        }
        Job::VolumePreview {
            map,
            model_address,
            tree,
            node,
            ..
        } => {
            total.store(1, Ordering::Relaxed);
            let model = catalog::package_bytes(source, model_address, limit())
                .map_err(|error| format!("{model_address}: {error}"))?;
            let archive = catalog::map_archive(source, *map, limit())
                .map_err(|error| format!("map {map}: {error}"))?;
            source
                .validate_revision(&revision)
                .map_err(|error| error.to_string())?;
            Ok(!dispatch(
                work,
                cancel,
                Work::VolumePreview {
                    model,
                    archive: Box::new(archive),
                    tree: *tree,
                    node: *node,
                },
            ))
        }
        Job::Models { .. } => {
            let rows =
                catalog::model_index(source, build, limit()).map_err(|error| error.to_string())?;
            source
                .validate_revision(&revision)
                .map_err(|error| error.to_string())?;
            total.store(rows.len(), Ordering::Relaxed);
            let addresses: Vec<String> = rows.iter().map(|row| row.address.clone()).collect();
            if updates.send(Update::ModelIndex(rows)).is_err() {
                return Ok(true);
            }
            for address in addresses {
                if stopped(cancel) {
                    return Ok(true);
                }
                match catalog::entry_bytes(source, &address, limit()) {
                    Ok(entry) => {
                        if !dispatch(work, cancel, Work::Structure { address, entry }) {
                            return Ok(true);
                        }
                    }
                    Err(error) => {
                        if updates
                            .send(Update::ModelStructure {
                                address,
                                result: Err(error.to_string()),
                            })
                            .is_err()
                        {
                            return Ok(true);
                        }
                    }
                }
            }
            Ok(stopped(cancel))
        }
        Job::Maps { .. } => {
            let rows = catalog::map_index(source).map_err(|error| error.to_string())?;
            source
                .validate_revision(&revision)
                .map_err(|error| error.to_string())?;
            total.store(rows.len(), Ordering::Relaxed);
            let ids: Vec<u32> = rows.iter().map(|row| row.map).collect();
            if updates.send(Update::MapIndex(rows)).is_err() {
                return Ok(true);
            }
            for map in ids {
                if stopped(cancel) {
                    return Ok(true);
                }
                match catalog::map_archive(source, map, limit()) {
                    Ok(archive) => {
                        if !dispatch(
                            work,
                            cancel,
                            Work::MapSlots {
                                map,
                                archive: Box::new(archive),
                            },
                        ) {
                            return Ok(true);
                        }
                    }
                    Err(error) => {
                        if updates
                            .send(Update::MapSlots {
                                map,
                                result: Err(error.to_string()),
                            })
                            .is_err()
                        {
                            return Ok(true);
                        }
                    }
                }
            }
            Ok(stopped(cancel))
        }
    }
}

fn decode_worker(
    work: &Mutex<Receiver<Work>>,
    updates: &SyncSender<Update>,
    done: &AtomicUsize,
    cancel: &AtomicBool,
) {
    loop {
        let item = {
            let Ok(guard) = work.lock() else {
                return;
            };
            guard.recv()
        };
        let Ok(item) = item else {
            return;
        };
        if stopped(cancel) {
            return;
        }
        let update = match item {
            Work::Structure { address, entry } => Update::ModelStructure {
                address,
                result: catalog::decode_entry(&entry, limit())
                    .and_then(|entry| catalog::structure(&entry))
                    .map_err(|error| error.to_string()),
            },
            Work::Detail { address, entry } => match catalog::decode_entry(&entry, limit()) {
                Ok(entry) => Update::Package {
                    detail: catalog::detail(&address, &entry)
                        .map(Box::new)
                        .map_err(|error| error.to_string()),
                    address,
                    bytes: entry.package,
                },
                // An entry that does not decode has no package to show: report
                // it rather than asking the viewing area to upload nothing.
                Err(error) => Update::Failed(format!("{address}: {error}")),
            },
            Work::MapSlots { map, archive } => Update::MapSlots {
                map,
                result: catalog::map_slots_of(&archive, limit()).map_err(|error| error.to_string()),
            },
            Work::MapScene {
                map,
                archive,
                controls,
            } => Update::MapScene {
                map,
                result: crate::map_view::prepare(&archive, &controls, limit())
                    .map(Box::new)
                    .map_err(|error| error.to_string()),
            },
            Work::VolumePreview {
                model,
                archive,
                tree,
                node,
            } => Update::VolumePreview {
                result: catalog::volume_preview(&model, &archive, tree, node, limit())
                    .map_err(|error| error.to_string()),
            },
        };
        done.fetch_add(1, Ordering::Relaxed);
        if updates.send(update).is_err() {
            return;
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/browser/tests.rs"]
mod tests;
