//! Audio codecs, timeline and bounded PCM transport, independent of devices.
#![forbid(unsafe_code)]

pub mod adpcm;
pub mod bank;
pub mod bgm_output;
pub mod bgm_schedule;
pub mod clock;
pub mod device;
mod embedded;
pub mod haptic_tap;
pub mod mixer;
pub mod movie_pcm;
pub mod native_sound;
mod native_sound_output;
pub mod playback_service;
pub mod recovery;
pub mod resample;
pub mod reverb;
pub mod sac_decoder;
pub mod sac_playback;
pub mod sac_source;
pub mod sac_tables;
pub mod se_schedule;
pub mod sequencer;
pub mod timeline;
pub mod transport;
pub mod voice;
pub mod voice_schedule;
