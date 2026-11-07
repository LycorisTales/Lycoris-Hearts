//! Emulator-style session snapshots.
//!
//! A `.lycostate` stores the whole session state at its saved tick and loads
//! it without replaying input. Encoding and the shared-`Arc` helpers live in
//! [`lycoris_core::snapshot`] (re-exported here) so the formats crate's decoder
//! state can use them too; this module adds what only the engine knows: the
//! native sound driver, which lives behind a trait object implemented by the
//! audio crate.
//!
//! Field annotations use `serde_with`:
//!
//! ```ignore
//! #[serde_with::serde_as]
//! #[derive(Clone, serde::Serialize, serde::Deserialize)]
//! struct Example {
//!     #[serde_as(as = "crate::snapshot::Shared")]
//!     model: Arc<Model>,
//!     #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
//!     file: Option<Arc<[u8]>>,
//!     #[serde_as(as = "Vec<crate::snapshot::Shared>")]
//!     pages: Vec<Arc<Page>>,
//!     #[serde_as(as = "[_; 256]")]
//!     table: [u32; 256],
//! }
//! ```
pub use lycoris_core::snapshot::{
    Shared, SharedBytes, StaticName, StaticStr, decode, encode, intern, read_context, writing,
};

/// Bumped only when a change cannot be absorbed by serde defaults.
pub const SNAPSHOT_VERSION: u32 = 1;

use crate::native_sound::NativeSoundWork;
use lycoris_core::snapshot::{
    ByteBuf, BytesRef, address, deserialize_shared, recall, remember, serialize_shared, write_id,
};
use serde::{Deserializer, Serializer};
use serde_with::{DeserializeAs, SerializeAs};
use std::{any::Any, io, sync::Arc};

/// What engine-specific deserializers need while a session snapshot loads.
pub struct EngineReadContext {
    /// The fresh session's cold native sound driver. A saved driver is rebuilt
    /// through [`NativeSoundWork::restore_snapshot`] on it, so its immutable
    /// profile is shared with the live service rather than stored.
    pub sound: Option<Arc<dyn NativeSoundWork>>,
}

/// [`decode`] with the engine's read context.
pub fn decode_session<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    sound: Option<Arc<dyn NativeSoundWork>>,
) -> io::Result<T> {
    let context: Arc<dyn Any + Send + Sync> = Arc::new(EngineReadContext { sound });
    decode(bytes, Some(context))
}

fn read_sound() -> Option<Arc<dyn NativeSoundWork>> {
    read_context()
        .and_then(|context| context.downcast::<EngineReadContext>().ok())
        .and_then(|context| context.sound.clone())
}

/// `Arc<dyn NativeSoundWork>` written once per allocation, as the driver's
/// own [`NativeSoundWork::snapshot`] bytes, and rebuilt on load from the
/// loading session's cold driver.
pub struct SharedSound;

impl SerializeAs<Arc<dyn NativeSoundWork>> for SharedSound {
    fn serialize_as<S: Serializer>(
        source: &Arc<dyn NativeSoundWork>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let (id, first) = write_id(address(source));
        let bytes = if first {
            Some(source.snapshot().map_err(serde::ser::Error::custom)?)
        } else {
            None
        };
        serialize_shared(serializer, id, bytes.as_deref().map(BytesRef).as_ref())
    }
}

impl<'de> DeserializeAs<'de, Arc<dyn NativeSoundWork>> for SharedSound {
    fn deserialize_as<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<dyn NativeSoundWork>, D::Error> {
        let (id, value): (u32, Option<ByteBuf>) = deserialize_shared(deserializer)?;
        match value {
            Some(ByteBuf(bytes)) => {
                let cold = read_sound().ok_or_else(|| {
                    serde::de::Error::custom(
                        "a saved native sound driver needs the loading session's driver",
                    )
                })?;
                let value = cold
                    .restore_snapshot(&bytes)
                    .map_err(serde::de::Error::custom)?;
                remember(id, &value);
                Ok(value)
            }
            None => recall(id),
        }
    }
}
