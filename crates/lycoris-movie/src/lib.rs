//! Bounded Lycoris Tales FMV catalog, decryption, and program-stream demux.
//!
//! This crate deliberately stops at timestamped MPEG-2 elementary packets and
//! typed movie-audio packets. A video decoder, audio decoder, playback clock,
//! renderer, and application UI belong to higher layers and do not leak their
//! backend types into this format boundary.

pub mod catalog;
pub mod cipher;
pub mod pss;

pub use catalog::{MovieDescriptor, MovieIdError, MovieSelection, resolve_movie};
pub use cipher::{
    CipherError, MOVIE_CIPHER_KEY, MovieCipher, MovieCipherKey, MovieDecryptor, MovieStream,
    is_plain_program_stream,
};
pub use pss::{
    AudioPacket, DemuxError, DemuxEvent, DemuxLimits, FrameRate, Mpeg2SequenceHeader, PacketTiming,
    PssDemuxer, Timestamp90Khz, VideoPacket,
};
