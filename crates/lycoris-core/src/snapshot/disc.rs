//! Records which disc data each snapshot byte buffer came from.
//!
//! Most of a session's large byte buffers are disc data, and a restore always
//! reopens the same source, so a snapshot need not store them. The crate that
//! reads or derives a buffer records how with [`note`]; [`super::SharedBytes`]
//! then writes that [`DiscKey`] (with the buffer's length and content hash)
//! instead of the bytes, and a restore reads it back through the [`DiscBytes`]
//! the loading session installs with [`with_resolver`].
//!
//! The registry holds weak references, so it never keeps disc data alive; dead
//! entries are swept on the next [`note`]. Only buffers of [`MIN_BYTES`] or
//! more are recorded.
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::HashMap,
    io,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock, Weak},
};

/// Buffers smaller than this are stored, not named.
pub const MIN_BYTES: usize = 4096;

/// How to get a buffer back from the source the state names.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DiscKey {
    /// `length` bytes at `offset` of disc file `disk`.
    Range { disk: u32, offset: u64, length: u64 },
    /// `length` bytes at `start` of another buffer.
    Slice {
        parent: Box<DiscKey>,
        start: u64,
        length: u64,
    },
    /// Another buffer's first SLZ chain, decoded (a developed character file).
    Slz { parent: Box<DiscKey> },
    /// A VFS address read from the disc or, when `member` is given, from
    /// inside that already-read packing member.
    Vfs {
        address: String,
        member: Option<Box<DiscKey>>,
    },
    /// A model member: the engine's `model_resources::decoded` on another
    /// buffer from `offset`.
    Decoded { parent: Box<DiscKey>, offset: u64 },
    /// The same member decoded in steps (`model_development::split`).
    SplitDecoded { parent: Box<DiscKey>, offset: u64 },
    /// Attachment `attachment` of map `map`'s archive, decoded.
    MapAttachment { map: u32, attachment: u8 },
    /// Task overlay `number`, decoded.
    TaskArtifact { number: u8 },
    /// A VFS address read the way character data is (through the disc's
    /// data center).
    Character { address: String },
}

/// Reads a [`DiscKey`] back while a snapshot loads.
pub trait DiscBytes {
    fn read_disc(&self, key: &DiscKey) -> io::Result<Arc<[u8]>>;
}

struct Entry {
    bytes: Weak<[u8]>,
    key: DiscKey,
}

fn registry() -> std::sync::MutexGuard<'static, HashMap<usize, Entry>> {
    static REGISTRY: OnceLock<Mutex<HashMap<usize, Entry>>> = OnceLock::new();
    REGISTRY
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Record where `bytes` came from. A buffer already named keeps its first key.
pub fn note(bytes: &Arc<[u8]>, key: DiscKey) {
    if bytes.len() < MIN_BYTES {
        return;
    }
    let mut map = registry();
    map.retain(|_, entry| entry.bytes.strong_count() > 0);
    map.entry(super::address(bytes)).or_insert(Entry {
        bytes: Arc::downgrade(bytes),
        key,
    });
}

/// The key recorded for this allocation, if any.
#[must_use]
pub fn key_of(bytes: &Arc<[u8]>) -> Option<DiscKey> {
    let map = registry();
    let entry = map.get(&super::address(bytes))?;
    (entry.bytes.strong_count() > 0 && std::ptr::addr_eq(entry.bytes.as_ptr(), Arc::as_ptr(bytes)))
        .then(|| entry.key.clone())
}

/// The content check a disc reference carries.
#[must_use]
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut digest = crate::digest::Digest::new();
    digest.update(bytes);
    let out = digest.finish();
    let [a, b, c, d, e, f, g, h, ..] = out;
    u64::from_le_bytes([a, b, c, d, e, f, g, h])
}

thread_local! {
    static RESOLVER: RefCell<Option<Rc<dyn DiscBytes>>> = const { RefCell::new(None) };
}

/// Run `load` with `resolver` answering disc references, then restore the
/// previous one.
pub fn with_resolver<T>(resolver: Option<Rc<dyn DiscBytes>>, load: impl FnOnce() -> T) -> T {
    let outer = RESOLVER.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), resolver));
    let result = load();
    RESOLVER.with(|slot| *slot.borrow_mut() = outer);
    result
}

/// Read a disc reference back and check it is the buffer that was saved.
pub(super) fn resolve(key: &DiscKey, length: u64, hash: u64) -> io::Result<Arc<[u8]>> {
    let resolver = RESOLVER.with(|slot| slot.borrow().clone()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "the state names disc data but this load has no disc to read it from",
        )
    })?;
    let bytes = resolver.read_disc(key)?;
    if bytes.len() as u64 != length || content_hash(&bytes) != hash {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("disc data named by the state differs from the disc: {key:?}"),
        ));
    }
    note(&bytes, key.clone());
    Ok(bytes)
}
