//! Upscaled textures: where a disc's cache lives, whether it is in use, and
//! the job that prepares it.
//!
//! The cache is one folder per disc under the machine's cache location, not
//! under the settings folder: it is large, it can be made again from the
//! disc, and it should neither roam with a profile nor be backed up. A stamp
//! file marks a folder whose bake reached the end.
use crate::texture_bake::{BakeProgress, Baker, bake_disc};
use lycoris_formats::source::{AssetSource, DEFAULT_READ_LIMIT, open_base_source, open_source};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

const APP_FOLDER: &str = "Lycoris Tales";
const CACHE_FOLDER: &str = "upscaled";
/// The stamp a finished cache carries. Its contents name the cache's
/// version, so a build whose upscaler or file layout differs does not take
/// an older cache for its own.
const STAMP_FILE: &str = "complete";
const STAMP: &str = "1\n";

/// `~/Library/Caches/Lycoris Tales/upscaled` on macOS and iOS,
/// `%LOCALAPPDATA%\Lycoris Tales\upscaled` on Windows, and the XDG cache
/// location (or `~/.cache`) elsewhere. `None` when the environment names no
/// such place; the textures then stay as the disc has them.
#[must_use]
pub fn cache_root() -> Option<PathBuf> {
    // A relative location would move with the working directory.
    let set = |key: &str| std::env::var_os(key).filter(|value| Path::new(value).is_absolute());
    #[cfg(target_vendor = "apple")]
    if let Some(home) = set("HOME") {
        return Some(
            PathBuf::from(home)
                .join("Library")
                .join("Caches")
                .join(APP_FOLDER)
                .join(CACHE_FOLDER),
        );
    }
    for key in ["LOCALAPPDATA", "XDG_CACHE_HOME"] {
        if let Some(value) = set(key) {
            return Some(PathBuf::from(value).join(APP_FOLDER).join(CACHE_FOLDER));
        }
    }
    Some(
        PathBuf::from(set("HOME")?)
            .join(".cache")
            .join(APP_FOLDER)
            .join(CACHE_FOLDER),
    )
}

/// A file-name-safe identity for a disc: its product code and a digest of
/// the size of every file it holds. The same disc gives the same identity
/// wherever its image is kept; two releases never share one.
pub fn disc_identity(source: &dyn AssetSource) -> io::Result<String> {
    let code = lycoris_formats::build::identify(source)?.product_code;
    let mut digest = lycoris_core::digest::Digest::new();
    digest.update(code.as_bytes());
    for index in source.indices() {
        digest.update(&index.0.to_le_bytes());
        digest.update(&source.size(index).unwrap_or(0).to_le_bytes());
    }
    let code: String = code
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .collect();
    let digest: String = digest.finish_hex().chars().take(16).collect();
    Ok(format!("{code}-{digest}"))
}

/// The cache folder of the disc at `path`: the disc as it is on disk, with
/// no mods over it, so a mod never moves the cache.
pub fn cache_dir(path: &Path) -> io::Result<PathBuf> {
    let root = cache_root().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no cache location in the environment",
        )
    })?;
    let source = open_base_source(path, DEFAULT_READ_LIMIT)?;
    Ok(root.join(disc_identity(source.as_ref())?))
}

/// Whether `cache` holds a finished bake of this build's version.
#[must_use]
pub fn is_complete(cache: &Path) -> bool {
    std::fs::read_to_string(cache.join(STAMP_FILE)).is_ok_and(|stamp| stamp == STAMP)
}

/// Delete a disc's cache. A folder that is not there is not an error. The
/// stamp goes first, so a deletion that fails part-way never leaves a
/// folder that still reads as finished.
pub fn remove(cache: &Path) -> io::Result<()> {
    match std::fs::remove_file(cache.join(STAMP_FILE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    match std::fs::remove_dir_all(cache) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The bytes a disc's cache holds on disk.
#[must_use]
pub fn bytes_on_disk(cache: &Path) -> u64 {
    std::fs::read_dir(cache)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .map(|metadata| metadata.len())
        .sum()
}

/// The bytes a whole cache was measured to take (8.4 GiB for the one release
/// measured), rounded up: what a bake is told to have room for.
pub const BAKE_BYTES: u64 = 9 * 1024 * 1024 * 1024;

/// What a bake into `cache` still needs and what the volume has left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    /// Bytes the bake is expected still to write: [`BAKE_BYTES`] less what
    /// an earlier, unfinished bake left there.
    pub needed: u64,
    /// Bytes free on the cache's volume; `None` where the host does not say.
    pub free: Option<u64>,
}

impl Room {
    /// Whether the bake may start: it may when there is room, and when the
    /// host cannot say how much there is.
    #[must_use]
    pub fn enough(self) -> bool {
        self.free.is_none_or(|free| free >= self.needed)
    }
}

/// The room a bake into `cache` needs and has.
#[must_use]
pub fn room(cache: &Path) -> Room {
    Room {
        needed: BAKE_BYTES.saturating_sub(bytes_on_disk(cache)),
        free: lycoris_platform::disk::free_bytes(cache),
    }
}

/// The room making `cache` again from nothing needs and has: all of it, and
/// what is free once the cache there now has been deleted.
#[must_use]
pub fn room_to_rebuild(cache: &Path) -> Room {
    let held = bytes_on_disk(cache);
    Room {
        needed: BAKE_BYTES,
        free: lycoris_platform::disk::free_bytes(cache).map(|free| free.saturating_add(held)),
    }
}

static ACTIVE: RwLock<Option<Arc<Path>>> = RwLock::new(None);

/// The cache the loaded game draws its textures from, or `None` when it
/// draws the disc's own. Set as a game is loaded and read wherever a texture
/// is prepared, uploaded or budgeted.
#[must_use]
pub fn active() -> Option<Arc<Path>> {
    ACTIVE.read().ok().and_then(|active| active.clone())
}

/// Choose the cache the next loaded game draws from, or none.
pub fn set_active(cache: Option<&Path>) {
    if let Ok(mut active) = ACTIVE.write() {
        *active = cache.map(Arc::from);
    }
}

/// How a bake stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BakeState {
    Running,
    /// The bake reached the end and the cache is stamped.
    Finished,
    /// The bake was stopped; what it wrote stays for the next one.
    Stopped,
    Failed(String),
}

/// A bake running on a thread of its own, with a device of its own on the
/// window's adapter, so it neither shares nor stalls the window's queue.
pub struct Bake {
    progress: Arc<Mutex<(BakeProgress, BakeState)>>,
    cancel: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Bake {
    /// Start baking the disc at `disc` into `cache`.
    pub fn start(adapter: &wgpu::Adapter, disc: PathBuf, cache: PathBuf) -> io::Result<Self> {
        let progress = Arc::new(Mutex::new((BakeProgress::default(), BakeState::Running)));
        let cancel = Arc::new(AtomicBool::new(false));
        let (adapter, shared, stop) = (adapter.clone(), Arc::clone(&progress), Arc::clone(&cancel));
        let thread = std::thread::Builder::new()
            .name("upscaled texture bake".into())
            .spawn(move || {
                let run = || -> io::Result<BakeProgress> {
                    let (device, queue) =
                        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                            label: Some("upscaled texture bake"),
                            required_features: adapter.features() & wgpu::Features::SHADER_F16,
                            ..Default::default()
                        }))
                        .map_err(io::Error::other)?;
                    let baker = Baker::new(&device, &queue)?;
                    let source = open_source(&disc, DEFAULT_READ_LIMIT)?;
                    let done = bake_disc(source.as_ref(), &baker, &cache, &stop, |progress| {
                        if let Ok(mut shared) = shared.lock() {
                            shared.0 = progress;
                        }
                    })?;
                    if !done.stopped {
                        std::fs::write(cache.join(STAMP_FILE), STAMP)?;
                    }
                    Ok(done)
                };
                let (done, state) = match run() {
                    Ok(done) if done.stopped => (Some(done), BakeState::Stopped),
                    Ok(done) => (Some(done), BakeState::Finished),
                    Err(error) => (None, BakeState::Failed(error.to_string())),
                };
                if let Ok(mut shared) = shared.lock() {
                    if let Some(done) = done {
                        shared.0 = done;
                    }
                    shared.1 = state;
                }
            })?;
        Ok(Self {
            progress,
            cancel,
            thread: Some(thread),
        })
    }

    /// The running totals and how the bake stands. A thread that ended
    /// without saying how (it panicked: a device error, say) has failed, so
    /// the screen waiting on it is never left waiting.
    #[must_use]
    pub fn progress(&self) -> (BakeProgress, BakeState) {
        let ended = self
            .thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished());
        let stopped = || BakeState::Failed("the bake stopped unexpectedly".into());
        match self.progress.lock() {
            Ok(shared) if shared.1 == BakeState::Running && ended => (shared.0, stopped()),
            Ok(shared) => shared.clone(),
            Err(_) => (BakeProgress::default(), stopped()),
        }
    }

    /// Ask the bake to stop at its next source.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Whether the bake has been asked to stop.
    #[must_use]
    pub fn cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Drop for Bake {
    fn drop(&mut self) {
        self.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/upscaled/tests.rs"]
mod tests;
