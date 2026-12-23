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

const APP_FOLDER: &str = "Lycoris Hearts";
const CACHE_FOLDER: &str = "upscaled";
/// The cache's version: written to its version file as a bake starts and to
/// its stamp once the bake has reached the end. A folder of another version
/// is emptied before a bake writes into it.
const VERSION: &str = "5\n";
const VERSION_FILE: &str = "version";
const STAMP_FILE: &str = "complete";

/// `~/Library/Caches/Lycoris Hearts/upscaled` on macOS and iOS,
/// `%LOCALAPPDATA%\Lycoris Hearts\upscaled` on Windows, and the XDG cache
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
    std::fs::read_to_string(cache.join(STAMP_FILE)).is_ok_and(|stamp| stamp == VERSION)
}

/// Whether what `cache` holds was written by this build's version, so a
/// bake may keep it and go on from there.
#[must_use]
pub fn is_current(cache: &Path) -> bool {
    std::fs::read_to_string(cache.join(VERSION_FILE)).is_ok_and(|version| version == VERSION)
}

/// Make `cache` ready for a bake to write into: emptied first when it is to
/// be made again or holds another version's files.
fn begin(cache: &Path, fresh: bool) -> io::Result<()> {
    if fresh || !is_current(cache) {
        remove(cache)?;
    }
    std::fs::create_dir_all(cache)?;
    std::fs::write(cache.join(VERSION_FILE), VERSION)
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

/// What a game's cache holds on disk, and what preparing it would write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskUse {
    /// Bytes the cache holds now; 0 when there is none.
    pub held: u64,
    /// Bytes a bake that goes on from what is there would still write; 0
    /// for a finished cache.
    pub to_prepare: u64,
}

impl DiskUse {
    #[must_use]
    pub fn of(cache: &Path) -> Self {
        let held = bytes_on_disk(cache);
        let to_prepare = if is_complete(cache) {
            0
        } else {
            room(cache, false).needed
        };
        Self { held, to_prepare }
    }
}

/// `bytes` in gigabytes, to one decimal place, for the player.
#[must_use]
pub fn gigabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

/// What a bake is told to have room for: a whole cache, rounded up.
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

/// The room a bake into `cache` needs and has. A bake that goes on from what
/// is there needs the rest; one that starts again (`fresh`, or over another
/// version's files) needs all of it and has what deleting them frees.
#[must_use]
pub fn room(cache: &Path, fresh: bool) -> Room {
    let held = bytes_on_disk(cache);
    let free = lycoris_platform::disk::free_bytes(cache);
    if fresh || !is_current(cache) {
        Room {
            needed: BAKE_BYTES,
            free: free.map(|free| free.saturating_add(held)),
        }
    } else {
        Room {
            needed: BAKE_BYTES.saturating_sub(held),
            free,
        }
    }
}

/// What upscaled pictures may hold on this machine, over what the disc's own
/// pictures are allowed. A picture that does not fit is drawn as the disc
/// has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budgets {
    /// Texels of scene textures, level 0 only.
    pub scene_pixels: usize,
    /// Bytes of 2-D overlay textures.
    pub overlay_bytes: usize,
    /// Bytes of prepared pictures in the loader's cache.
    pub loader_bytes: usize,
}

impl Budgets {
    const GIB: u64 = 1024 * 1024 * 1024;

    /// The budgets for a graphics device advised to hold `graphics` bytes
    /// and a machine with `system` bytes of memory. An eighth of the
    /// device's memory goes to scene textures and a thirty-second to the
    /// overlay's; an eighth of the machine's goes to the loader's cache.
    /// Before a window's device has been asked, the machine's memory alone
    /// sizes them, the same way.
    /// Each has a ceiling past which more memory buys nothing.
    #[must_use]
    pub fn for_machine(graphics: Option<u64>, system: Option<u64>) -> Self {
        let system = system.unwrap_or(4 * Self::GIB);
        // A device that does not say is taken to have half the machine's
        // memory, and never more than a small card's: a discrete card may
        // have far less than the machine.
        let graphics = graphics.unwrap_or((system / 2).min(2 * Self::GIB));
        // A scene texel is four bytes, and a third again for its mip chain.
        let scene = (graphics / 8 * 3 / 16).min(512 * 1024 * 1024);
        let overlay = (graphics / 32).min(448 * 1024 * 1024);
        let loader = (system / 8).min(4 * Self::GIB);
        let size = |bytes: u64| usize::try_from(bytes).unwrap_or(usize::MAX);
        Self {
            scene_pixels: size(scene),
            overlay_bytes: size(overlay),
            loader_bytes: size(loader),
        }
    }
}

static BUDGETS: RwLock<Option<Budgets>> = RwLock::new(None);

/// The budgets in force: those set for the window's device, or the
/// machine's memory alone before any were.
#[must_use]
pub fn budgets() -> Budgets {
    BUDGETS
        .read()
        .ok()
        .and_then(|budgets| *budgets)
        .unwrap_or_else(|| Budgets::for_machine(None, lycoris_platform::capacity::system_bytes()))
}

/// Size the budgets from the window's graphics device and the machine: as
/// the window is made, before a game it shows is loaded, and again whenever
/// a window is made on another device.
pub fn size_budgets(adapter: &wgpu::Adapter, device: &wgpu::Device) {
    let graphics = lycoris_platform::capacity::graphics_bytes(adapter, device);
    let sized = Budgets::for_machine(graphics, lycoris_platform::capacity::system_bytes());
    if let Ok(mut budgets) = BUDGETS.write() {
        *budgets = Some(sized);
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

/// A cache being deleted on a thread of its own: it is thousands of files.
pub struct Removal {
    thread: Option<std::thread::JoinHandle<io::Result<()>>>,
}

impl Removal {
    /// Start deleting `cache`, once `after`, a deletion still under way, has
    /// ended.
    pub fn start(cache: PathBuf, after: Option<Removal>) -> io::Result<Self> {
        let thread = std::thread::Builder::new()
            .name("upscaled texture removal".into())
            .spawn(move || {
                let earlier = after.map_or(Ok(()), Removal::wait);
                remove(&cache).and(earlier)
            })?;
        Ok(Self {
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }

    /// Start deleting every disc's cache under `root` that another version
    /// wrote: nothing reads it again, and it is gigabytes.
    pub fn stale(root: PathBuf) -> io::Result<Self> {
        let thread = std::thread::Builder::new()
            .name("upscaled texture removal".into())
            .spawn(move || {
                let mut result = Ok(());
                for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
                    let cache = entry.path();
                    if cache.is_dir() && !is_current(&cache) {
                        result = result.and(remove(&cache));
                    }
                }
                result
            })?;
        Ok(Self {
            thread: Some(thread),
        })
    }

    /// Wait for the deletion to end and say how it went.
    pub fn wait(mut self) -> io::Result<()> {
        match self.thread.take().map(std::thread::JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err(io::Error::other("the removal stopped unexpectedly")),
            None => Ok(()),
        }
    }
}

impl Bake {
    /// Start baking the disc at `disc` into `cache`: from nothing when
    /// `fresh`, and once `after`, a deletion still under way, has ended.
    pub fn start(
        adapter: &wgpu::Adapter,
        disc: PathBuf,
        cache: PathBuf,
        fresh: bool,
        after: Option<Removal>,
    ) -> io::Result<Self> {
        let progress = Arc::new(Mutex::new((BakeProgress::default(), BakeState::Running)));
        let cancel = Arc::new(AtomicBool::new(false));
        let (adapter, shared, stop) = (adapter.clone(), Arc::clone(&progress), Arc::clone(&cancel));
        let thread = std::thread::Builder::new()
            .name("upscaled texture bake".into())
            .spawn(move || {
                let run = || -> io::Result<BakeProgress> {
                    if let Some(removal) = after {
                        removal.wait()?;
                    }
                    begin(&cache, fresh)?;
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
                        std::fs::write(cache.join(STAMP_FILE), VERSION)?;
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
