//! The serde code for whole-session snapshots (`.lycostate`).
//!
//! Encoding a session reaches every serializable engine type, so the code
//! generated for it is large. Rust generates generic code in the crate that
//! asks for it, so the engine takes the encode and decode functions as a
//! [`SnapshotCodec`] and this crate supplies them. The workspace builds this
//! crate for size; the engine itself stays at full speed.
use lycoris_engine::{
    native_sound::NativeSoundWork,
    session::{SessionSnapshot, SnapshotCodec},
};
use std::{io, sync::Arc};

/// The codec for [`lycoris_engine::session::PlaybackSession::export_snapshot`]
/// and [`lycoris_engine::session::PlaybackSession::install_snapshot`].
pub const CODEC: SnapshotCodec = SnapshotCodec { encode, decode };

fn encode(snapshot: &SessionSnapshot) -> io::Result<Vec<u8>> {
    lycoris_engine::snapshot::encode(snapshot)
}

fn decode(bytes: &[u8], sound: Option<Arc<dyn NativeSoundWork>>) -> io::Result<SessionSnapshot> {
    lycoris_engine::snapshot::decode_session(bytes, sound)
}
