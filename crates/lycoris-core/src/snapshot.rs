//! Snapshot encoding and the serde helpers every snapshotted crate shares.
//!
//! A `.lycostate` stores the whole session state at its saved tick and loads
//! it without replaying input (see `lycoris_engine::snapshot`). The state is
//! MessagePack with named fields, so a field added later loads as its default
//! (`#[serde(default)]`) and a field removed later is ignored. The format's
//! own serializer and deserializer ([`msgpack`]) keep the code serde
//! generates for every snapshotted type small.
//!
//! # Shared buffers
//!
//! Engine state holds `Arc`s: disc-asset buffers shared between actors, and
//! identity tokens compared with `Arc::ptr_eq`. serde's own `Arc` support
//! would write each reference out in full and load them as unrelated copies,
//! so every `Arc` field goes through [`Shared`] (or [`SharedBytes`] for byte
//! buffers) instead. Within one [`encode`], the first reference to an
//! allocation writes its value and later ones write only its id; [`decode`]
//! hands every reference with that id the same new `Arc`. Sharing and pointer
//! identity inside the snapshot therefore survive a save and load.
//!
//! A byte buffer read from the disc is not stored at all: [`SharedBytes`]
//! writes the [`disc::DiscKey`] its reader recorded, and the load reads it
//! back from the same source ([`disc`]).
//!
//! Field annotations use `serde_with`:
//!
//! ```ignore
//! #[serde_with::serde_as]
//! #[derive(Clone, serde::Serialize, serde::Deserialize)]
//! struct Example {
//!     #[serde_as(as = "lycoris_core::snapshot::Shared")]
//!     model: Arc<Model>,
//!     #[serde_as(as = "Option<lycoris_core::snapshot::SharedBytes>")]
//!     file: Option<Arc<[u8]>>,
//!     #[serde_as(as = "Vec<lycoris_core::snapshot::Shared>")]
//!     pages: Vec<Arc<Page>>,
//!     #[serde_as(as = "[_; 256]")]
//!     table: [u32; 256],
//! }
//! ```
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, DeserializeOwned, SeqAccess, Visitor},
};
use serde_with::{DeserializeAs, SerializeAs};
use std::{
    any::Any,
    cell::RefCell,
    collections::{HashMap, HashSet},
    fmt, io,
    sync::{Arc, Mutex, OnceLock},
};

pub mod disc;
mod msgpack;

#[derive(Default)]
struct WriteScope {
    ids: HashMap<usize, u32>,
}

#[derive(Default)]
struct ReadScope {
    values: HashMap<u32, Box<dyn Any>>,
    /// Whatever the loading crate needs to rebuild values that are not plain
    /// data, such as the engine's cold native sound driver.
    context: Option<Arc<dyn Any + Send + Sync>>,
}

thread_local! {
    static WRITE: RefCell<Option<WriteScope>> = const { RefCell::new(None) };
    static READ: RefCell<Option<ReadScope>> = const { RefCell::new(None) };
}

/// Encode `value` as a snapshot: MessagePack, named fields, shared `Arc`s
/// written once.
///
/// Calls nest: an inner `encode` (a sound driver writing its own state into a
/// session snapshot) gets a scope of its own and gives the outer one back.
pub fn encode<T: Serialize + ?Sized>(value: &T) -> io::Result<Vec<u8>> {
    let outer = WRITE.with(|scope| scope.borrow_mut().replace(WriteScope::default()));
    let mut writer = msgpack::Writer::default();
    let result = value.serialize(&mut writer).map(|()| writer.out);
    WRITE.with(|scope| *scope.borrow_mut() = outer);
    result.map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))
}

/// Decode a snapshot written by [`encode`]. `context` is available to custom
/// deserializers through [`read_context`] while this call runs. Calls nest
/// like [`encode`]'s.
pub fn decode<T: DeserializeOwned>(
    bytes: &[u8],
    context: Option<Arc<dyn Any + Send + Sync>>,
) -> io::Result<T> {
    let outer = READ.with(|scope| {
        scope.borrow_mut().replace(ReadScope {
            values: HashMap::new(),
            context,
        })
    });
    let mut reader = msgpack::Reader::new(bytes);
    let result = T::deserialize(&mut reader).and_then(|value| reader.finish().map(|()| value));
    READ.with(|scope| *scope.borrow_mut() = outer);
    result.map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))
}

/// The context passed to the [`decode`] running on this thread, if any.
pub fn read_context() -> Option<Arc<dyn Any + Send + Sync>> {
    READ.with(|scope| {
        scope
            .borrow()
            .as_ref()
            .and_then(|scope| scope.context.clone())
    })
}

/// Whether an [`encode`] is running on this thread.
pub fn writing() -> bool {
    WRITE.with(|scope| scope.borrow().is_some())
}

/// Id for an allocation in the current write scope: `(id, first)`. Outside a
/// scope every reference is written in full with id 0. For custom shared
/// helpers (the engine's sound driver); ordinary fields use [`Shared`].
pub fn write_id(address: usize) -> (u32, bool) {
    WRITE.with(|scope| {
        let mut scope = scope.borrow_mut();
        let Some(scope) = scope.as_mut() else {
            return (0, true);
        };
        let next = u32::try_from(scope.ids.len() + 1).unwrap_or(u32::MAX);
        match scope.ids.entry(address) {
            std::collections::hash_map::Entry::Occupied(entry) => (*entry.get(), false),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(next);
                (next, true)
            }
        }
    })
}

/// Register the value first read for `id`, so later references resolve to it.
pub fn remember<T: ?Sized + 'static>(id: u32, value: &Arc<T>) {
    if id == 0 {
        return;
    }
    READ.with(|scope| {
        if let Some(scope) = scope.borrow_mut().as_mut() {
            scope.values.insert(id, Box::new(Arc::clone(value)));
        }
    });
}

/// The value registered for `id` by an earlier [`remember`].
pub fn recall<T: ?Sized + 'static, E: de::Error>(id: u32) -> Result<Arc<T>, E> {
    READ.with(|scope| {
        scope
            .borrow()
            .as_ref()
            .and_then(|scope| scope.values.get(&id))
            .and_then(|value| value.downcast_ref::<Arc<T>>())
            .cloned()
            .ok_or_else(|| E::custom(format!("snapshot shared value {id} is unresolved")))
    })
}

/// The allocation identity [`write_id`] keys on.
pub fn address<T: ?Sized>(value: &Arc<T>) -> usize {
    Arc::as_ptr(value).cast::<()>() as usize
}

/// Write one shared reference: `[id, value]` the first time an allocation is
/// seen, `[id]` after that. The sequence length, not the value, says which,
/// so a unit value (an `Arc<()>` identity token encodes as nil) is never
/// mistaken for a repeat.
pub fn serialize_shared<S: Serializer, V: Serialize + ?Sized>(
    serializer: S,
    id: u32,
    value: Option<&V>,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let mut seq = serializer.serialize_seq(Some(if value.is_some() { 2 } else { 1 }))?;
    seq.serialize_element(&id)?;
    if let Some(value) = value {
        seq.serialize_element(value)?;
    }
    seq.end()
}

/// Read what [`serialize_shared`] wrote: the id and, the first time, the value.
pub fn deserialize_shared<'de, D: Deserializer<'de>, V: Deserialize<'de>>(
    deserializer: D,
) -> Result<(u32, Option<V>), D::Error> {
    struct SharedVisitor<V>(std::marker::PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for SharedVisitor<V> {
        type Value = (u32, Option<V>);
        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a shared snapshot reference")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let id = seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(0, &self))?;
            let value = seq.next_element()?;
            Ok((id, value))
        }
    }
    deserializer.deserialize_seq(SharedVisitor(std::marker::PhantomData))
}

/// `Arc<T>` written once per allocation; see the module documentation.
pub struct Shared;

impl<T: Serialize + ?Sized> SerializeAs<Arc<T>> for Shared {
    fn serialize_as<S: Serializer>(source: &Arc<T>, serializer: S) -> Result<S::Ok, S::Error> {
        let (id, first) = write_id(address(source));
        serialize_shared(serializer, id, first.then_some(&**source))
    }
}

impl<'de, T: ?Sized + 'static> DeserializeAs<'de, Arc<T>> for Shared
where
    Box<T>: Deserialize<'de>,
{
    fn deserialize_as<D: Deserializer<'de>>(deserializer: D) -> Result<Arc<T>, D::Error> {
        let (id, value): (u32, Option<Box<T>>) = deserialize_shared(deserializer)?;
        match value {
            Some(value) => {
                let value: Arc<T> = Arc::from(value);
                remember(id, &value);
                Ok(value)
            }
            None => recall(id),
        }
    }
}

/// Writes a byte slice as one binary blob.
pub struct BytesRef<'a>(pub &'a [u8]);

impl Serialize for BytesRef<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.0)
    }
}

/// A byte buffer written as one binary blob rather than a sequence of numbers.
pub struct ByteBuf(pub Vec<u8>);

impl<'de> Deserialize<'de> for ByteBuf {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BytesVisitor;
        impl<'de> Visitor<'de> for BytesVisitor {
            type Value = ByteBuf;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a byte buffer")
            }
            fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<ByteBuf, E> {
                Ok(ByteBuf(value.to_vec()))
            }
            fn visit_byte_buf<E: de::Error>(self, value: Vec<u8>) -> Result<ByteBuf, E> {
                Ok(ByteBuf(value))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<ByteBuf, A::Error> {
                let mut bytes = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(1 << 20));
                while let Some(byte) = seq.next_element()? {
                    bytes.push(byte);
                }
                Ok(ByteBuf(bytes))
            }
        }
        deserializer.deserialize_byte_buf(BytesVisitor)
    }
}

/// `Arc<[u8]>` or `Arc<Vec<u8>>` written once per allocation: `[id]` after
/// the first time, `[id, bytes]` for a buffer stored in the state, and
/// `[id, empty, key, length, hash]` for one the disc supplies ([`disc`]); the
/// trailing elements tell the two first forms apart. Use this rather than
/// [`Shared`] for every byte buffer.
pub struct SharedBytes;

fn serialize_bytes<S: Serializer>(
    serializer: S,
    id: u32,
    first: bool,
    bytes: &[u8],
    disc: Option<disc::DiscKey>,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let length = match (first, &disc) {
        (false, _) => 1,
        (true, None) => 2,
        (true, Some(_)) => 5,
    };
    let mut seq = serializer.serialize_seq(Some(length))?;
    seq.serialize_element(&id)?;
    if first {
        match disc {
            None => seq.serialize_element(&BytesRef(bytes))?,
            Some(key) => {
                seq.serialize_element(&BytesRef(&[]))?;
                seq.serialize_element(&key)?;
                seq.serialize_element(&(bytes.len() as u64))?;
                seq.serialize_element(&disc::content_hash(bytes))?;
            }
        }
    }
    seq.end()
}

enum BytesPayload {
    Stored(Vec<u8>),
    Disc(Arc<[u8]>),
}

fn deserialize_bytes<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<(u32, Option<BytesPayload>), D::Error> {
    struct BytesSeq;
    impl<'de> Visitor<'de> for BytesSeq {
        type Value = (u32, Option<BytesPayload>);
        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a shared byte buffer")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let id = seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(0, &self))?;
            let Some(ByteBuf(bytes)) = seq.next_element()? else {
                return Ok((id, None));
            };
            let Some(key) = seq.next_element::<disc::DiscKey>()? else {
                return Ok((id, Some(BytesPayload::Stored(bytes))));
            };
            let missing = |at| de::Error::invalid_length(at, &"a complete disc reference");
            let length: u64 = seq.next_element()?.ok_or_else(|| missing(3))?;
            let hash: u64 = seq.next_element()?.ok_or_else(|| missing(4))?;
            let bytes = disc::resolve(&key, length, hash).map_err(de::Error::custom)?;
            Ok((id, Some(BytesPayload::Disc(bytes))))
        }
    }
    deserializer.deserialize_seq(BytesSeq)
}

impl SerializeAs<Arc<[u8]>> for SharedBytes {
    fn serialize_as<S: Serializer>(source: &Arc<[u8]>, serializer: S) -> Result<S::Ok, S::Error> {
        let (id, first) = write_id(address(source));
        let key = if first { disc::key_of(source) } else { None };
        serialize_bytes(serializer, id, first, source, key)
    }
}

impl<'de> DeserializeAs<'de, Arc<[u8]>> for SharedBytes {
    fn deserialize_as<D: Deserializer<'de>>(deserializer: D) -> Result<Arc<[u8]>, D::Error> {
        let (id, value) = deserialize_bytes(deserializer)?;
        match value {
            Some(BytesPayload::Stored(bytes)) => {
                let value: Arc<[u8]> = Arc::from(bytes);
                remember(id, &value);
                Ok(value)
            }
            Some(BytesPayload::Disc(value)) => {
                remember(id, &value);
                Ok(value)
            }
            None => recall(id),
        }
    }
}

impl SerializeAs<Arc<Vec<u8>>> for SharedBytes {
    fn serialize_as<S: Serializer>(
        source: &Arc<Vec<u8>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let (id, first) = write_id(address(source));
        serialize_bytes(serializer, id, first, source, None)
    }
}

impl<'de> DeserializeAs<'de, Arc<Vec<u8>>> for SharedBytes {
    fn deserialize_as<D: Deserializer<'de>>(deserializer: D) -> Result<Arc<Vec<u8>>, D::Error> {
        let (id, value) = deserialize_bytes(deserializer)?;
        match value {
            Some(BytesPayload::Stored(bytes)) => {
                let value = Arc::new(bytes);
                remember(id, &value);
                Ok(value)
            }
            Some(BytesPayload::Disc(bytes)) => {
                let value = Arc::new(bytes.to_vec());
                remember(id, &value);
                Ok(value)
            }
            None => recall(id),
        }
    }
}

/// `&'static str` spelled as a path, for fields annotated with [`StaticStr`].
/// serde's derive treats a literal `&'static str` field as borrowed from the
/// input, which makes every type containing it unloadable from owned bytes;
/// the alias avoids that while staying the same type.
pub type StaticName = &'static str;

/// `&'static str` (diagnostic names, finding codes). Loading interns each
/// distinct string once for the life of the process.
pub struct StaticStr;

impl SerializeAs<&'static str> for StaticStr {
    fn serialize_as<S: Serializer>(
        source: &&'static str,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(source)
    }
}

impl<'de> DeserializeAs<'de, &'static str> for StaticStr {
    fn deserialize_as<D: Deserializer<'de>>(deserializer: D) -> Result<&'static str, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(intern(text))
    }
}

/// One leaked copy per distinct string, so repeated loads do not grow memory.
pub fn intern(text: String) -> &'static str {
    static STRINGS: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let strings = STRINGS.get_or_init(|| Mutex::new(HashSet::new()));
    let Ok(mut strings) = strings.lock() else {
        return Box::leak(text.into_boxed_str());
    };
    if let Some(existing) = strings.get(text.as_str()) {
        return existing;
    }
    let leaked: &'static str = Box::leak(text.into_boxed_str());
    strings.insert(leaked);
    leaked
}

#[cfg(test)]
#[path = "../tests/unit/snapshot_tests.rs"]
mod tests;
