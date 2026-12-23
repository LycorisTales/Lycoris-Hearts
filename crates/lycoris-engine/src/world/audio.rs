use crate::commands::DecodedCommand;
use std::{io, sync::Arc};

pub const ENGINE_TICK_RATE: u32 = 60;

pub const VOICE_BASE_MULTIPLIER: u32 = 1000;

pub const VOICE_KIND: u32 = 3;

pub const EVENT_SE_KIND: u32 = 5;

fn fold_sound_bank_request(word: &mut dyn FnMut(u32), request: SoundBankRequest) {
    word(request.slot as u32);
    word(request.alias);
    word(request.serial as u32);
    word((request.serial >> 32) as u32);
}

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

/// The four sound-effect play arguments the engine calls `p5`-`p8`.
///
/// In the sequencer track `p6` is the level, `p7` the pan (around `0x40`) and
/// `p8` the pitch offset. `p5` is carried because a report shows it; the
/// track has no field for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SeParams {
    pub p5: i32,
    pub p6: u8,
    pub p7: u8,
    pub p8: i16,
}

/// Packed stereo channel magnitudes, before the IOP track level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SpatialVolume {
    pub token: u64,
    pub left: i16,
    pub right: i16,
    /// The bound source's reverb send, including the sound driver's bit-7 lock.
    pub reverb: u8,
}

/// The three schedules a published request belongs to, for the per-family
/// counters a report prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AudioFamily {
    Se,
    /// `0x70`-`0x73`.
    Bgm,

    Voice,
    /// `0x74`: bank residency and the page-voice base, which change what a
    /// later request resolves to and sound by themselves.
    Residency,
}

impl AudioFamily {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Se => "se",
            Self::Bgm => "bgm",
            Self::Voice => "voice",
            Self::Residency => "residency",
        }
    }
}

/// One executed audio request, in the engine's own arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AudioRequestKind {
    SePlay {
        bank: i32,
        /// Word 1.
        id: u32,

        packed: u32,

        positional: bool,
        /// A sound of the game world rather than of its menus and windows.
        in_world: bool,
        spatial: Option<SpatialVolume>,
        params: SeParams,
    },

    SeStop {
        key: u32,
        mask: u32,
        fade: u32,
    },

    SeSpatial(SpatialVolume),
    /// Push/pop already-live SE except class 5, with a 12-frame ramp to 0.
    SeStack {
        pushed: bool,
        fade: u32,
    },
    Room {
        room: u8,
    },

    LoadBank {
        slot: i32,
        alias: u32,
    },

    VoiceBase {
        word: u32,
        base: u32,
    },

    BgmSet {
        bank: i32,
        music: u32,
        volume: i32,
        /// The BGM info's first field, `word1 & 0xFFFF`.
        field_08: u32,
        /// The BGM info's second field, `word1 >> 16`.
        field_0c: u32,
        /// Bit 0 from `argument & 0x40`, bit 1 from `argument & 0x80`.
        flags: u32,
    },

    BgmPlay {
        bank: i32,
    },

    BgmStop {
        bank: i32,
        fade: u32,
    },

    BgmPause {
        bank: i32,
        fade: u32,
    },

    BgmVolume {
        bank: i32,
        volume: i32,
        time: i32,
    },

    Voice {
        base_word: u32,

        page_voice: u32,
        /// `base_word * 1000 + page_voice`, the kind-3 alias.
        alias: u32,

        key: u32,
        params: SeParams,
        /// Dolby Surround only: the speaker's direction from the camera.
        /// Otherwise every page voice plays centred (no object, pan 0x40);
        /// `None` is that.
        spatial: Option<SpatialVolume>,
    },
}

impl AudioRequestKind {
    #[must_use]
    pub fn family(&self) -> AudioFamily {
        match self {
            Self::SePlay { .. }
            | Self::SeStop { .. }
            | Self::SeSpatial(_)
            | Self::SeStack { .. }
            | Self::Room { .. } => AudioFamily::Se,
            Self::LoadBank { .. } | Self::VoiceBase { .. } => AudioFamily::Residency,
            Self::BgmSet { .. }
            | Self::BgmPlay { .. }
            | Self::BgmStop { .. }
            | Self::BgmPause { .. }
            | Self::BgmVolume { .. } => AudioFamily::Bgm,
            Self::Voice { .. } => AudioFamily::Voice,
        }
    }

    #[must_use]
    pub fn opcode(&self) -> Option<u8> {
        Some(match self {
            Self::SePlay { .. } => 0x75,
            Self::SeSpatial(_) | Self::SeStack { .. } => return None,
            Self::SeStop { .. } => 0x76,
            Self::Room { .. } => 0x78,
            Self::LoadBank { .. } | Self::VoiceBase { .. } => 0x74,
            Self::BgmSet { .. } => 0x70,
            Self::BgmPlay { .. } => 0x71,
            Self::BgmStop { .. } | Self::BgmPause { .. } => 0x72,
            Self::BgmVolume { .. } => 0x73,
            Self::Voice { .. } => return None,
        })
    }
}

/// One published request with the tick and generation it belongs to.
///
/// A batch for tick *T* is also the statement
/// that no further request for *T* will arrive, and every batch carries the
/// session generation that produced it, because that is what invalidates
/// queued work after a seek.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AudioRequestRecord {
    pub tick: u64,
    pub generation: u64,

    pub order: usize,
    pub kind: AudioRequestKind,
}

/// Scene pause holds EE sound control, while IOP playback keeps running.
/// Pausing ducks the core-1 master volume to 0x17FF; the scene restores
/// 0x3FFF after the final pause bit clears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InGameAudioPause {
    pub scene_held: bool,
    pub master_volume: u16,
}

impl Default for InGameAudioPause {
    fn default() -> Self {
        Self {
            scene_held: false,
            master_volume: 0x3fff,
        }
    }
}

/// Everything one Run published, plus the logical state it left behind.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AudioPublication {
    pub tick: u64,
    pub generation: u64,
    pub sync: f32,
    pub requests: Vec<AudioRequestRecord>,
    /// Where the camp's top-menu confirm cue sits. The caller renders this
    /// request through its fade and Settings audio hold; it is never replayed
    /// by the child. This diagnostic annotation is outside the engine digest.
    pub camp_settings_opening_order: Option<usize>,
    pub pause: InGameAudioPause,
    pub state: AudioState,
    /// `NativeCommitted` carries committed logical DMA output. The physical adapter
    /// must not also dispatch these raw BGM request rows to its request decoder.
    pub bgm_dispatch: crate::bgm_service::BgmDispatch,
}

impl AudioPublication {
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.requests.capacity() * std::mem::size_of::<AudioRequestRecord>()
            + self.state.spatial.retained_bytes()
            + self
                .state
                .native_bgm
                .as_ref()
                .map_or(0, |owner| owner.retained_bytes())
            + self.bgm_dispatch.retained_bytes()
    }

    /// Fold this publication into a snapshot digest, in declaration order.
    ///
    /// Floats enter as bit patterns, like every other field of the digest, and
    /// nothing is normalised.
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.tick as u32);
        word((self.tick >> 32) as u32);
        word(self.generation as u32);
        word(self.sync.to_bits());
        word(self.requests.len() as u32);
        for record in &self.requests {
            word(record.order as u32);
            word(u32::from(record.kind.opcode().unwrap_or(0xff)));
            match record.kind {
                AudioRequestKind::SePlay {
                    bank,
                    id,
                    packed,
                    positional,
                    spatial,
                    params,
                    in_world: _,
                } => {
                    word(0);
                    word(bank as u32);
                    word(id);
                    word(packed);
                    word(u32::from(positional));
                    if let Some(v) = spatial {
                        word(v.token as u32);
                        word((v.token >> 32) as u32);
                        word(v.left as u32);
                        word(v.right as u32);
                        if v.reverb != 0 {
                            word(0x5256_4552);
                            word(u32::from(v.reverb));
                        }
                    }
                    fold_params(word, params);
                }
                AudioRequestKind::SeSpatial(v) => {
                    word(v.token as u32);
                    word((v.token >> 32) as u32);
                    word(v.left as u32);
                    word(v.right as u32);
                    if v.reverb != 0 {
                        word(0x5256_4552);
                        word(u32::from(v.reverb));
                    }
                }
                AudioRequestKind::SeStack { pushed, fade } => {
                    word(11);
                    word(u32::from(pushed));
                    word(fade);
                }
                AudioRequestKind::Room { room } => {
                    word(12);
                    word(u32::from(room));
                }
                AudioRequestKind::SeStop { key, mask, fade } => {
                    word(1);
                    word(key);
                    word(mask);
                    word(fade);
                }
                AudioRequestKind::LoadBank { slot, alias } => {
                    word(2);
                    word(slot as u32);
                    word(alias);
                }
                AudioRequestKind::VoiceBase { word: raw, base } => {
                    word(3);
                    word(raw);
                    word(base);
                }
                AudioRequestKind::BgmSet {
                    bank,
                    music,
                    volume,
                    field_08,
                    field_0c,
                    flags,
                } => {
                    word(4);
                    word(bank as u32);
                    word(music);
                    word(volume as u32);
                    word(field_08);
                    word(field_0c);
                    word(flags);
                }
                AudioRequestKind::BgmPlay { bank } => {
                    word(5);
                    word(bank as u32);
                }
                AudioRequestKind::BgmStop { bank, fade } => {
                    word(6);
                    word(bank as u32);
                    word(fade);
                }
                AudioRequestKind::BgmPause { bank, fade } => {
                    word(7);
                    word(bank as u32);
                    word(fade);
                }
                AudioRequestKind::BgmVolume { bank, volume, time } => {
                    word(8);
                    word(bank as u32);
                    word(volume as u32);
                    word(time as u32);
                }
                AudioRequestKind::Voice {
                    base_word,
                    page_voice,
                    alias,
                    key,
                    params,
                    spatial,
                } => {
                    word(9);
                    word(base_word);
                    word(page_voice);
                    word(alias);
                    word(key);
                    fold_params(word, params);
                    if let Some(volume) = spatial {
                        word(0x5650_414e);
                        word(volume.left as u16 as u32);
                        word(volume.right as u16 as u32);
                    }
                }
            }
        }
        word(u32::from(self.pause.scene_held));
        word(u32::from(self.pause.master_volume));
        self.state.fold_digest(word);
    }
}

fn fold_params(word: &mut dyn FnMut(u32), params: SeParams) {
    word(params.p5 as u32);
    word(u32::from(params.p6));
    word(u32::from(params.p7));
    word(i32::from(params.p8) as u32);
}

/// What one audio-family command decoded to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Decoded {
    Requests(Vec<AudioRequestKind>),
    /// `0x78`/`0x79`/`0x7A`: decoded, and kept unapplied.
    Positional {
        opcode: u8,
    },

    /// The operand stream is shorter than the handler reads.
    Truncated {
        opcode: u8,
    },
    /// An opcode in the family whose layout is not implemented.
    Unowned {
        opcode: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ScriptIdentity {
    pub mode: u8,

    pub script: u32,
    /// A class-3 0x76 stop's character after abstract character resolution
    /// (from word 1, or the slot's default speaker); `None` for modes 0/3,
    /// which resolve nothing ([`stop_se_character_word`]).
    pub stop_character: Option<(u32, u32)>,
}

#[must_use]
pub fn play_se_packed(word0: u32, identity: ScriptIdentity) -> u32 {
    let top_byte = word0 >> 24;
    let class = (word0 >> 21) & 7;
    // The id is built with bits 8..27 zero. Only type 1 takes the script
    // identity; type 3 takes its character on the character path alone
    // (`bind_character_sound`).
    let script = if class == 1 {
        ((u32::from(identity.mode & 0xf) << 16) | (identity.script & 0xffff)) & 0xf_ffff
    } else {
        0
    };
    0x8000_0000 | (class << 28) | (script << 8) | top_byte
}

#[must_use]
pub fn stop_type_se(class: u32, fade: u32) -> AudioRequestKind {
    AudioRequestKind::SeStop {
        key: (class & 7) << 28,
        mask: 0x7000_0000,
        fade,
    }
}

pub const MAP_CHANGE_FADE_FRAMES: u32 = 45;

#[must_use]
pub fn map_change_stop_type_se() -> [AudioRequestKind; 2] {
    [
        stop_type_se(4, MAP_CHANGE_FADE_FRAMES),
        stop_type_se(3, MAP_CHANGE_FADE_FRAMES),
    ]
}

#[must_use]
pub fn map_swap_stop_type_se() -> [AudioRequestKind; 4] {
    [
        stop_type_se(0, 0),
        stop_type_se(1, 0),
        stop_type_se(4, 0),
        stop_type_se(3, 0),
    ]
}

/// The (number, variant) a class-3 0x76 stop resolves as an abstract
/// character: mode 1 reads word1, mode 2 the caller's slot defaults
/// (`defaults`); modes 0/3 and other classes resolve none.
#[must_use]
pub fn stop_se_character_word(
    argument: u8,
    word0: u32,
    word1: u32,
    defaults: (u16, u16),
) -> Option<(u32, u32)> {
    if argument >> 4 != 3 {
        return None;
    }
    match (word0 >> 24) & 3 {
        1 => Some((word1 & 0xffff, (word1 >> 16) & 0xff)),
        2 => Some((u32::from(defaults.0), u32::from(defaults.1))),
        _ => None,
    }
}

#[must_use]
pub fn stop_se_key(argument: u8, word0: u32, word1: u32, identity: ScriptIdentity) -> (u32, u32) {
    let class = u32::from(argument >> 4);
    let mut key = (word0 >> 16) & 0xff;
    let mut mask = 0x7000_0000 | if argument & 1 != 0 { 0xff } else { 0 };

    if class == 15 {
        return (0, 0);
    }
    let mode = (word0 >> 24) & 3;
    let identity_bits =
        ((u32::from(identity.mode & 0xf) << 16) | (identity.script & 0xffff)) & 0xf_ffff;
    match class {
        1 => {
            match mode {
                1 => {
                    // The key is reloaded from word1, so word0's low byte is
                    // dropped: the key is word1's 20 bits alone.
                    mask |= 0x0fff_ff00;
                    key = (word1 & 0xf_ffff) << 8;
                }
                2 => {
                    mask |= 0x0fff_ff00;
                    key |= identity_bits << 8;
                }
                _ => {}
            }
            key |= 1 << 28;
        }
        3 => {
            // Modes 1/2 always narrow to the resolved character; modes 0/3
            // add character (0, 0) and keep the class mask. The caller
            // resolves the abstract character.
            if let Some((number, variant)) = identity.stop_character {
                mask |= 0x0fff_ff00;
                key |= (((variant & 0x7f) << 13) | (number & 0x1fff)) << 8;
            }
            key |= 3 << 28;
        }
        4 => key |= 4 << 28,
        5 => key |= 5 << 28,

        _ => {}
    }
    (key, mask)
}

#[must_use]
pub fn decode(command: &DecodedCommand, identity: ScriptIdentity) -> Decoded {
    let argument = command.argument;
    let word = |index: usize| command.operands.get(index).copied();
    let bank = i32::from(argument & 3);
    match command.opcode {
        0x70 => {
            let Some(word0) = word(0) else {
                return Decoded::Truncated { opcode: 0x70 };
            };
            let word1 = word(1).unwrap_or(0);
            Decoded::Requests(vec![AudioRequestKind::BgmSet {
                bank,
                music: word0 & 0xffff,
                volume: ((word0 >> 16) & 0x7fff) as i32,
                field_08: word1 & 0xffff,
                field_0c: word1 >> 16,
                flags: u32::from(argument & 0x40 != 0) | (u32::from(argument & 0x80 != 0) << 1),
            }])
        }
        0x71 => Decoded::Requests(vec![AudioRequestKind::BgmPlay { bank }]),
        0x72 => {
            let Some(word0) = word(0) else {
                return Decoded::Truncated { opcode: 0x72 };
            };
            let fade = word0 & 0xffff;
            Decoded::Requests(vec![if argument & 0x80 != 0 {
                AudioRequestKind::BgmPause { bank, fade }
            } else {
                AudioRequestKind::BgmStop { bank, fade }
            }])
        }
        0x73 => {
            let Some(word0) = word(0) else {
                return Decoded::Truncated { opcode: 0x73 };
            };
            Decoded::Requests(vec![AudioRequestKind::BgmVolume {
                bank,
                volume: (word0 & 0xffff) as i32,
                time: (word0 >> 16) as i32,
            }])
        }
        0x74 => {
            let alias = word(0).unwrap_or(0);
            match argument & 0x1f {
                // Selectors 1..7 name resident banks 1..7. Bank 7 loads
                // sound-data kind 4; banks 1..6 kind 0.
                mode @ 1..=7 => Decoded::Requests(vec![AudioRequestKind::LoadBank {
                    slot: i32::from(mode),
                    alias,
                }]),
                9 => Decoded::Requests(vec![AudioRequestKind::LoadBank { slot: 9, alias }]),
                // A 32-bit shift/add product, so it wraps.
                31 => Decoded::Requests(vec![AudioRequestKind::VoiceBase {
                    word: alias,
                    base: alias.wrapping_mul(VOICE_BASE_MULTIPLIER),
                }]),
                // Mode 0 returns immediately. Other selectors fail the bounds
                // check, and the command ignores the failure.
                _ => Decoded::Requests(Vec::new()),
            }
        }
        0x75 => {
            let (Some(word0), Some(id)) = (word(0), word(1)) else {
                return Decoded::Truncated { opcode: 0x75 };
            };
            let third = word(2).unwrap_or(0);

            let five_bit = (word0 >> 16) & 0x1f;
            let bank = if five_bit < 0x10 {
                five_bit as i32
            } else {
                five_bit as i32 - 32
            };

            let p7 = if argument >> 6 == 0 {
                (word(3).unwrap_or(0x40) & 0xffff) as u16 as i16
            } else {
                0x40
            };
            Decoded::Requests(vec![AudioRequestKind::SePlay {
                bank,
                id,
                packed: play_se_packed(word0, identity),

                positional: matches!(argument >> 6, 1 | 2),
                in_world: false,
                spatial: None,
                params: SeParams {
                    p5: (third >> 16) as i32,
                    p6: (third & 0xff) as u8,
                    p7: p7.clamp(0, 0x7f) as u8,
                    p8: (word0 & 0xffff) as u16 as i16,
                },
            }])
        }
        0x76 => {
            let word0 = word(0).unwrap_or(0);
            let (key, mask) = stop_se_key(argument, word0, word(1).unwrap_or(0), identity);
            Decoded::Requests(vec![AudioRequestKind::SeStop {
                key,
                mask,
                fade: word0 & 0xffff,
            }])
        }
        0x78 => Decoded::Requests(vec![AudioRequestKind::Room {
            room: argument & 15,
        }]),
        0x7a => Decoded::Requests(vec![AudioRequestKind::SeStack {
            pushed: argument & 1 == 0,
            fade: 12,
        }]),
        0x79 => Decoded::Positional { opcode: 0x79 },
        opcode => Decoded::Unowned { opcode },
    }
}

// ---------------------------------------------------------------------------
// Logical state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BgmBankState {
    /// The music id the last `set_bgm` staged, and its script volume.
    pub staged_music: Option<u32>,
    pub staged_volume: i32,
    /// A `play_bgm` has committed this bank since its last stop.
    pub committed: bool,
    /// The last `0x73` ramp asked for, in the script's own units.
    pub volume: i32,
    pub volume_time: i32,
    /// The last `0x72` fade, in engine frames.
    pub fade: u32,
    pub paused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VoiceChannelState {
    /// The kind-3 alias the slot carries, when one is allocated.
    pub alias: Option<u32>,
    pub started_tick: u64,
    /// The body's length in Runs, `ceil(samples * 60 / sample_rate)`.
    pub ticks: u64,
    /// Runs the prepared slot remains allocated after its body ends.
    pub release_ticks: u64,
    /// Runs the clip is read for before its body plays.
    pub load_ticks: u64,
    /// The play request, held until the read ends.
    pub pending: Option<AudioRequestKind>,
    /// Runs since the request.
    pub elapsed: u64,
    /// The last Run [`Self::playing`] was asked and answered yes, so a hold is
    /// counted once per Run however many dwell records ask.
    pub counted_tick: Option<u64>,
    /// Lip animation time in frames. Audio completion counts output updates.
    pub lip_frames_bits: Option<u32>,
}

impl VoiceChannelState {
    /// Runs the record stays allocated: the read, the body and the tail.
    #[must_use]
    pub fn slot_ticks(&self) -> u64 {
        self.load_ticks
            .saturating_add(self.ticks)
            .saturating_add(self.release_ticks)
    }

    #[must_use]
    pub fn playing(&self) -> bool {
        self.alias.is_some() && self.elapsed < self.slot_ticks()
    }

    /// The clip is still being read: allocated, not yet sounding.
    #[must_use]
    pub fn loading(&self) -> bool {
        self.alias.is_some() && self.elapsed < self.load_ticks
    }

    #[must_use]
    pub fn is_playing_se(&self) -> u32 {
        use crate::message::talk::slot;
        if !self.playing() {
            return slot::FREE;
        }
        if self.loading() {
            return slot::LOADING;
        }
        slot::ALLOCATED
    }
    /// The body is being fed to the SPU2 this Run.
    #[must_use]
    pub fn audible(&self) -> bool {
        !self.loading() && self.alias.is_some() && self.body_position() < self.ticks
    }
    /// Older saves use the elapsed playback position for lip sync.
    #[must_use]
    pub fn lip_position(&self) -> f32 {
        self.lip_frames_bits
            .map_or_else(|| self.body_position() as f32, f32::from_bits)
    }

    fn advance_playback(&mut self, sync: f32) {
        if self.audible() {
            let frame = crate::camera_runtime::r5900::add(self.lip_position(), sync);
            self.lip_frames_bits = Some(frame.to_bits());
        }
        self.elapsed = self.elapsed.saturating_add(1);
    }

    /// Output runs since the clip finished loading.
    #[must_use]
    pub fn body_position(&self) -> u64 {
        self.elapsed.saturating_sub(self.load_ticks)
    }
    /// Runs the slot still holds the page for.
    #[must_use]
    pub fn remaining(&self) -> u64 {
        self.slot_ticks().saturating_sub(self.elapsed)
    }
}

/// One kind-3 voice body's length, as a provider reads it out of the sound
/// index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceLength {
    /// Decoded samples in the body the zone points at.
    pub samples: u64,
    /// The rate the zone's tuning plays them at (`48000 * pitch / 0x1000`).
    pub sample_rate: u32,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceLipEnvelope {
    #[serde_as(as = "crate::snapshot::Shared")]
    keys: Arc<[u16]>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    values: Arc<[u8]>,
}

impl VoiceLipEnvelope {
    pub fn new(keys: Arc<[u16]>, values: Arc<[u8]>) -> io::Result<Self> {
        if keys.len() != values.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "voice lip key/value counts differ",
            ));
        }
        Ok(Self { keys, values })
    }

    #[must_use]
    pub fn value_at(&self, position: f32, lead: f32) -> u8 {
        if self.keys.len() < 2 || !position.is_finite() || !lead.is_finite() {
            return 0;
        }
        use crate::camera_runtime::r5900::add;
        let t = add(add(position, lead), 3.0) as i32;
        for index in 1..self.keys.len() {
            if i32::from(self.keys[index]) >= t {
                return self.values[index - 1];
            }
        }
        0
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

impl VoiceLength {
    /// The body's length in engine Runs, rounded **up**: a body that ends
    /// part-way through a field still occupies that field.
    #[must_use]
    pub fn ticks(self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        self.samples
            .saturating_mul(u64::from(ENGINE_TICK_RATE))
            .div_ceil(u64::from(self.sample_rate))
    }
}

/// The logical audio position a checkpoint carries.
///
/// A checkpoint carries logical audio decoder/sequence positions and excludes
/// device queues; every field here is a request-side
/// or channel-side position, and none of them is a sample the device holds.
/// Checkpoints clone positional emitter bindings along with channel state.
/// One SE source request. The serial identifies this exact request;
/// completion of an older load cannot release a later wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SoundBankRequest {
    /// Resident banks1..7, map bank8, event SE selector9 (physical bank1).
    pub slot: i32,
    pub alias: u32,
    pub serial: u64,
}

impl SoundBankRequest {
    /// Battle voice loads select sound kind 4 for the seventh bank and kind 0
    /// for the others; event SE loads select kind 5.
    pub const fn kind(self) -> u8 {
        match self.slot {
            7 => 4,
            8 | 9 => EVENT_SE_KIND as u8,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SoundBankSource {
    pub request: SoundBankRequest,
    pub content_digest: [u8; 32],
    pub bytes: u64,
    pub sequence_count: Option<u32>,
}

/// The map's sound bank, member 9 of the map data. None from the provider means no
/// answer yet; Absent is a confirmed missing Kods member, never a decode
/// failure. Only immutable metadata crosses into World.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MapSoundBank {
    Absent,
    Bank {
        content_digest: [u8; 32],
        bytes: u64,
        sequence_count: u32,
    },
}

impl MapSoundBank {
    pub fn validate(self) -> io::Result<()> {
        if let Self::Bank {
            bytes,
            sequence_count,
            ..
        } = self
            && (bytes == 0
                || bytes > crate::native_sound::SOUND_BANK_LIMIT as u64
                || sequence_count > lycoris_formats::seqw::MAX_SEQUENCE_IDS as u32)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "map sound member9 exceeds its bounds",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AudioState {
    pub requests_seen: u64,
    pub unresolved_commands: u64,
    /// Tick of the most recent audio request.
    pub last_request_tick: Option<u64>,
    /// Requests this session executed and published.
    pub requests_published: u64,
    pub se_plays: u64,
    pub se_stops: u64,
    pub bgm_requests: u64,
    pub bank_loads: u64,
    pub voice_requests: u64,

    pub voice_base: Option<u32>,
    /// The word before the multiply, which is what a kind-3 alias is reported
    /// against.
    pub voice_base_word: Option<u32>,

    pub event_bank_alias: Option<u32>,
    pub battle_bank_aliases: [Option<u32>; 7],
    /// The sound owner's seven bank file rows, event SE in the first. These are source
    /// preparation waits, released only by an exact provider completion.
    pub pending_battle_banks: [Option<SoundBankRequest>; 7],
    pub pending_event_bank: Option<SoundBankRequest>,
    pub prepared_battle_banks: [Option<SoundBankSource>; 7],
    pub prepared_event_bank: Option<SoundBankSource>,
    /// Attaching map data arms a map bank load only when none is pending.
    /// Delivery of that exact source clears it; an absent later member preserves
    /// the currently loaded bank 8. The counter survives a sound reset.
    pub map_bank_serial: u64,
    pub pending_map_bank: Option<SoundBankSource>,
    pub prepared_map_bank: Option<SoundBankSource>,

    pub voice_key: u32,
    pub voice: VoiceChannelState,
    /// The **second** voice lane, used only by the dual-language recording
    /// mode (`PlaybackPolicy::dual_voice_wait`). Untouched — and therefore
    /// exactly `VoiceChannelState::default()` — when the mode is off, and
    /// deliberately **not** folded into [`Self::fold_digest`], so no digest
    /// can move because the field exists.
    pub voice_secondary: VoiceChannelState,

    pub voice_state: u8,
    /// Runs a dialogue page was held for its clip.
    pub voice_hold_runs: u64,
    pub voices_started: u64,
    pub voices_completed: u64,

    pub voices_cut: u64,
    /// Page voices whose body length the provider did not answer, so no hold
    /// could be stated.
    pub voice_lengths_unavailable: u64,

    pub bgm_playing_bank: Option<i32>,
    /// The save/load page's replay of the bank it paused, held while that
    /// bank's pause fade is still stopping it (a Play then is ignored).
    pub save_load_resume: Option<i32>,
    pub bgm: [BgmBankState; 3],
    /// None is the explicit path for providers that do not supply checked
    /// source data. Only this controller may answer wait13.
    pub native_bgm: Option<crate::bgm_control::BgmController>,
    /// Read-only title host input; never receives or executes commands.
    pub title_sound_observation: Option<TitleSoundObservation>,
    pub native_sound_error: Option<String>,
    pub spatial: super::spatial_audio::State,
    /// Mod clips (feature `kh2-combo`) requested this Run; the publication
    /// takes them, so a retained state never holds any.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kh2_sounds: Vec<Kh2Sound>,
    /// Motion owners' voice slots this Run; the publication takes them too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kh2_voices: Vec<Kh2Voices>,
    /// Each motion owner's clip starts last seen.
    #[serde(skip)]
    pub kh2_clip_starts: Kh2ClipStarts,
}

/// One mod sound clip to start, by the clip's key in the mod's sound bank.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Kh2Sound {
    pub clip: u32,
    /// Picks the clip's pitch inside its random pitch range.
    pub random: u32,
    /// Its left and right gains from where it sounds; `None` sounds flat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain: Option<[f32; 2]>,
    /// The motion owner whose voice slots hold it; `None` for a clip no
    /// motion holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<u32>,
}

/// Gains hold finite values only, so equality is total.
impl Eq for Kh2Sound {}

/// A motion owner's voice slots this Run: whether its motion started anew
/// (before this Run's clips start), then the gains where it is and
/// whether it is stopped (after they start).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Kh2Voices {
    pub owner: u32,
    pub restarted: bool,
    pub gain: [f32; 2],
    pub stopped: bool,
}

/// Gains hold finite values only, so equality is total.
impl Eq for Kh2Voices {}

/// Each motion owner's clip starts last seen. Bookkeeping for the sound
/// only, never part of the game state's equality.
#[derive(Debug, Clone, Default)]
pub struct Kh2ClipStarts(pub std::collections::BTreeMap<u32, u32>);

impl PartialEq for Kh2ClipStarts {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Kh2ClipStarts {}

/// Script-visible EE manager fields read from the title sound service, which
/// holds the real state. This is a per-Run reading and never issues commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TitleSoundObservation {
    pub sound_loading: bool,
    pub music_transition: bool,
    pub music_playing: bool,
}

impl TitleSoundObservation {
    pub fn from_control(control: &crate::bgm_control::BgmControlSnapshot) -> Option<Self> {
        let sound = control.sound.as_ref()?;
        let music_transition = control.phase != crate::bgm_control::BgmPhase::Idle;
        Some(Self {
            sound_loading: sound.pending_room != -1 || music_transition,
            music_transition,
            music_playing: control.active_bank >= 0,
        })
    }

    pub fn trigger_holds(self, flags: u16) -> bool {
        self.music_transition || (flags == 0 && self.music_playing)
    }

    pub fn words(self) -> [bool; 3] {
        [
            self.sound_loading,
            self.music_transition,
            self.music_playing,
        ]
    }
}

impl From<[bool; 3]> for TitleSoundObservation {
    fn from(words: [bool; 3]) -> Self {
        Self {
            sound_loading: words[0],
            music_transition: words[1],
            music_playing: words[2],
        }
    }
}

impl From<TitleSoundObservation> for [bool; 3] {
    fn from(value: TitleSoundObservation) -> Self {
        value.words()
    }
}

impl AudioState {
    /// This Run's state for its publication: the clips requested this Run
    /// leave the retained state.
    pub fn publish(&mut self) -> Self {
        let published = self.clone();
        self.kh2_sounds.clear();
        self.kh2_voices.clear();
        published
    }

    pub fn pending_sound_banks(&self) -> impl Iterator<Item = SoundBankRequest> + '_ {
        self.pending_battle_banks
            .iter()
            .copied()
            .flatten()
            .chain(self.pending_event_bank)
    }

    /// Supply the immutable SE bank after the provider has checked
    /// its disk-index source and sequence data outside the engine Run.
    pub fn admit_sound_bank(
        &mut self,
        request: SoundBankRequest,
        content_digest: [u8; 32],
        bytes: u64,
    ) -> bool {
        self.admit_sound_bank_with_count(request, content_digest, bytes, None)
    }

    pub fn admit_sound_bank_with_count(
        &mut self,
        request: SoundBankRequest,
        content_digest: [u8; 32],
        bytes: u64,
        sequence_count: Option<u32>,
    ) -> bool {
        let (pending, prepared) = match request.slot {
            1..=7 => (
                &mut self.pending_battle_banks[(request.slot - 1) as usize],
                &mut self.prepared_battle_banks[(request.slot - 1) as usize],
            ),
            9 => (&mut self.pending_event_bank, &mut self.prepared_event_bank),
            _ => return false,
        };
        if *pending != Some(request) {
            return false;
        }
        let source = Some(SoundBankSource {
            request,
            content_digest,
            bytes,
            sequence_count,
        });
        *prepared = source;
        *pending = None;
        if request.slot == 9
            && self
                .native_bgm
                .as_ref()
                .is_some_and(|owner| owner.has_native_sound())
        {
            // Event data owns the first of the same seven file rows.
            self.prepared_battle_banks[0] = source;
            self.battle_bank_aliases[0] = Some(request.alias);
        }
        true
    }

    /// End a request whose source answered nothing: an absent or zero-sized
    /// source answers -1 and the load returns before loading any bank. The
    /// slot holds no prepared bank and nothing waits on this load.
    pub fn abandon_sound_bank(&mut self, request: SoundBankRequest) -> bool {
        let pending = match request.slot {
            1..=7 => &mut self.pending_battle_banks[(request.slot - 1) as usize],
            9 => &mut self.pending_event_bank,
            _ => return false,
        };
        if *pending != Some(request) {
            return false;
        }
        self.unload_sound_bank(request.slot)
    }

    /// Release of a source also invalidates its outstanding completion.
    pub fn unload_sound_bank(&mut self, slot: i32) -> bool {
        if matches!(slot, 1 | 9)
            && self
                .native_bgm
                .as_ref()
                .is_some_and(|owner| owner.has_native_sound())
        {
            self.event_bank_alias = None;
            self.pending_event_bank = None;
            self.prepared_event_bank = None;
            self.battle_bank_aliases[0] = None;
            self.pending_battle_banks[0] = None;
            self.prepared_battle_banks[0] = None;
            return true;
        }
        match slot {
            1..=7 => {
                let index = (slot - 1) as usize;
                self.battle_bank_aliases[index] = None;
                self.pending_battle_banks[index] = None;
                self.prepared_battle_banks[index] = None;
            }
            9 => {
                self.event_bank_alias = None;
                self.pending_event_bank = None;
                self.prepared_event_bank = None;
            }
            _ => return false,
        }
        true
    }

    pub fn sound_bank_loading(&self) -> bool {
        self.pending_map_bank.is_some()
            || self.pending_event_bank.is_some()
            || self.pending_battle_banks.iter().any(Option::is_some)
    }

    pub fn queue_map_sound_bank(&mut self, map: u32, member: MapSoundBank) -> io::Result<bool> {
        member.validate()?;
        let MapSoundBank::Bank {
            content_digest,
            bytes,
            sequence_count,
        } = member
        else {
            return Ok(false);
        };
        if self.pending_map_bank.is_some() {
            return Ok(false); // A pending map bank keeps the prior owner.
        }
        let serial = self
            .map_bank_serial
            .checked_add(1)
            .ok_or_else(|| io::Error::other("map sound bank counter overflow"))?;
        self.map_bank_serial = serial;
        self.pending_map_bank = Some(SoundBankSource {
            request: SoundBankRequest {
                slot: 8,
                alias: map,
                serial,
            },
            content_digest,
            bytes,
            sequence_count: Some(sequence_count),
        });
        Ok(true)
    }

    pub fn complete_map_sound_bank(&mut self, load: crate::native_sound::NativeBankLoad) -> bool {
        let Some(source) = self.pending_map_bank else {
            return false;
        };
        if load.slot != 8
            || load.kind != source.request.kind()
            || load.alias != source.request.alias
            || load.request != source.request.serial
            || load.content_sha256 != source.content_digest
        {
            return false;
        }
        self.pending_map_bank = None;
        self.prepared_map_bank = Some(source);
        true
    }

    /// Fold the whole logical state into a snapshot digest.
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        if self.map_bank_serial != 0 {
            word(0x4D41_5042);
            word(self.map_bank_serial as u32);
            word((self.map_bank_serial >> 32) as u32);
            for source in [self.pending_map_bank, self.prepared_map_bank] {
                word(u32::from(source.is_some()));
                if let Some(source) = source {
                    fold_sound_bank_request(word, source.request);
                    word(source.bytes as u32);
                    word((source.bytes >> 32) as u32);
                    word(source.sequence_count.unwrap_or(u32::MAX));
                    for bytes in source.content_digest.as_chunks::<4>().0 {
                        word(u32::from_le_bytes(*bytes));
                    }
                }
            }
        }
        if let Some(error) = &self.native_sound_error {
            word(0x534e_4445);
            for part in lycoris_formats::sac::work::hash(error.as_bytes())
                .as_chunks::<4>()
                .0
            {
                word(u32::from_le_bytes(*part));
            }
        }
        for value in [
            self.requests_seen,
            self.unresolved_commands,
            self.last_request_tick.unwrap_or(u64::MAX),
            self.requests_published,
            self.se_plays,
            self.se_stops,
            self.bgm_requests,
            self.bank_loads,
            self.voice_requests,
            self.voice_hold_runs,
            self.voices_started,
            self.voices_completed,
            self.voices_cut,
            self.voice_lengths_unavailable,
            self.voice.started_tick,
            self.voice.ticks,
            self.voice.elapsed,
            self.voice.load_ticks,
            u64::from(self.voice.pending.is_some()),
        ] {
            word(value as u32);
            word((value >> 32) as u32);
        }
        if self.voice.audible() && self.voice.lip_position() != self.voice.body_position() as f32 {
            word(0x4c49_5046);
            word(self.voice.lip_position().to_bits());
        }
        self.spatial.fold_digest(word);
        if let Some(observation) = self.title_sound_observation {
            word(0x5453_4f42);
            for value in observation.words() {
                word(u32::from(value));
            }
        }
        if let Some(controller) = &self.native_bgm {
            word(0x4247_4d43);
            controller.fold_digest(word);
        }
        word(self.voice_base.unwrap_or(u32::MAX));
        word(self.voice_base_word.unwrap_or(u32::MAX));
        word(self.event_bank_alias.unwrap_or(u32::MAX));
        if self.battle_bank_aliases.iter().any(Option::is_some) {
            word(0x4241_4e4b);
            for alias in self.battle_bank_aliases {
                word(alias.unwrap_or(u32::MAX));
            }
        }
        // Leave the pre-existing idle audio digest unchanged. Once a bank
        // participates, its complete readiness and source state is hashed.
        if self.sound_bank_loading()
            || self.prepared_event_bank.is_some()
            || self.prepared_battle_banks.iter().any(Option::is_some)
        {
            word(0x5345_424B);
            for (pending, prepared) in self
                .pending_battle_banks
                .iter()
                .zip(&self.prepared_battle_banks)
                .chain(std::iter::once((
                    &self.pending_event_bank,
                    &self.prepared_event_bank,
                )))
            {
                word(u32::from(pending.is_some()));
                if let Some(request) = pending {
                    fold_sound_bank_request(word, *request);
                }
                word(u32::from(prepared.is_some()));
                if let Some(source) = prepared {
                    fold_sound_bank_request(word, source.request);
                    word(source.bytes as u32);
                    word((source.bytes >> 32) as u32);
                    word(source.sequence_count.unwrap_or(u32::MAX));
                    for bytes in source.content_digest.as_chunks::<4>().0 {
                        word(u32::from_le_bytes(*bytes));
                    }
                }
            }
        }
        word(self.voice_key);
        word(self.voice.alias.unwrap_or(u32::MAX));
        word(u32::from(self.voice_state));
        word(self.bgm_playing_bank.map_or(u32::MAX, |bank| bank as u32));
        word(self.save_load_resume.map_or(u32::MAX, |bank| bank as u32));
        for bank in &self.bgm {
            word(bank.staged_music.unwrap_or(u32::MAX));
            word(bank.staged_volume as u32);
            word(u32::from(bank.committed));
            word(bank.volume as u32);
            word(bank.volume_time as u32);
            word(bank.fade);
            word(u32::from(bank.paused));
        }
    }

    /// Drop the dialogue voice, whether it sounds or is still being read.
    pub(crate) fn cut_voices(&mut self) {
        self.voice.alias = None;
        self.voice.pending = None;
        self.voice_secondary.alias = None;
        self.voice_secondary.pending = None;
    }

    // The logical read releases the request. The driver's reply determines
    // when the first body update can run. Both recording lanes share it.
    pub(super) fn page_voice_ready(&self) -> Option<bool> {
        if !self.voice.playing() || self.voice.body_position() != 0 {
            return Some(true);
        }
        if self.voice.loading() || self.voice.pending.is_some() {
            return None;
        }
        let Some(owner) = self.native_bgm.as_ref().filter(|o| o.has_native_sound()) else {
            return Some(true);
        };
        let Some(row) = owner.page_voice_row(0x2000_0000 | self.voice_key) else {
            return Some(false);
        };
        if row.stop_pending {
            return Some(false);
        }
        row.handle.map(|handle| handle > 0)
    }

    /// One Run of the voice channel, stepped before the message phase asks
    /// whether it is still sounding. Returns the voice's play request on the
    /// Run its read ends, for the caller to publish.
    pub fn advance_voice(&mut self) -> Option<AudioRequestKind> {
        self.advance_voice_with_sync(1.)
    }

    pub(super) fn advance_voice_with_sync(&mut self, sync: f32) -> Option<AudioRequestKind> {
        if !self.voice.loading() {
            match self.page_voice_ready() {
                None => return None,
                Some(false) => {
                    self.cut_voices();
                    return None;
                }
                Some(true) => {}
            }
        }
        // The second lane runs on the same Run clock as the first, so the two
        // clips are compared on one timebase. It is idle unless the
        // dual-language mode armed it.
        if self.voice_secondary.playing() {
            self.voice_secondary.advance_playback(sync);
        }
        if !self.voice.playing() {
            return None;
        }
        self.voice.advance_playback(sync);
        if !self.voice.playing() {
            self.voices_completed = self.voices_completed.saturating_add(1);
        }
        if self.voice.loading() {
            return None;
        }
        self.voice.pending.take()
    }

    /// The bank slot a `0x70`-`0x73` names, when it is one of the three.
    fn bank_mut(&mut self, bank: i32) -> Option<&mut BgmBankState> {
        usize::try_from(bank).ok().and_then(|index| {
            if index < 3 {
                self.bgm.get_mut(index)
            } else {
                None
            }
        })
    }

    /// Apply one executed request to the logical state.
    ///
    /// Returns `false` for a request the engine's own state machine refuses,
    /// which is reported rather than silently dropped.
    pub fn apply(&mut self, request: &AudioRequestKind) -> bool {
        self.requests_published = self.requests_published.saturating_add(1);
        if self.native_bgm.is_some() && request.family() == AudioFamily::Bgm {
            // World supplies producer tick and caller order to the game's
            // request owner. Its Sound phase publishes the bank mirrors.
            self.bgm_requests = self.bgm_requests.saturating_add(1);
            return true;
        }
        match *request {
            AudioRequestKind::SePlay { .. } => {
                self.se_plays = self.se_plays.saturating_add(1);
                true
            }
            AudioRequestKind::SeSpatial(_)
            | AudioRequestKind::SeStack { .. }
            | AudioRequestKind::Room { .. } => true,
            AudioRequestKind::SeStop { .. } => {
                self.se_stops = self.se_stops.saturating_add(1);
                true
            }
            AudioRequestKind::LoadBank { slot, alias } => {
                self.bank_loads = self.bank_loads.saturating_add(1);
                match slot {
                    1..=7 => {
                        let index = (slot - 1) as usize;
                        if self.battle_bank_aliases[index] == Some(alias) {
                            return true;
                        }
                        // A pending load is never replaced; an equal alias
                        // returns before this predicate.
                        if self.pending_battle_banks[index].is_some() {
                            return false;
                        }
                        self.battle_bank_aliases[index] = Some(alias);
                        self.prepared_battle_banks[index] = None;
                        self.pending_battle_banks[index] = Some(SoundBankRequest {
                            slot,
                            alias,
                            serial: self.bank_loads,
                        });
                        true
                    }
                    9 => {
                        if self.event_bank_alias == Some(alias) {
                            return true;
                        }
                        if self.pending_event_bank.is_some() {
                            return false;
                        }
                        self.event_bank_alias = Some(alias);
                        self.prepared_event_bank = None;
                        self.pending_event_bank = Some(SoundBankRequest {
                            slot,
                            alias,
                            serial: self.bank_loads,
                        });
                        true
                    }
                    _ => false,
                }
            }
            AudioRequestKind::VoiceBase { word, base } => {
                self.bank_loads = self.bank_loads.saturating_add(1);
                self.voice_base_word = Some(word);
                self.voice_base = Some(base);
                true
            }
            AudioRequestKind::BgmSet {
                bank,
                music,
                volume,
                ..
            } => {
                self.bgm_requests = self.bgm_requests.saturating_add(1);
                match self.bank_mut(bank) {
                    Some(slot) => {
                        slot.staged_music = Some(music);
                        slot.staged_volume = volume;
                        true
                    }

                    None => false,
                }
            }
            AudioRequestKind::BgmPlay { bank } => {
                self.bgm_requests = self.bgm_requests.saturating_add(1);
                if self.bank_mut(bank).is_none() {
                    return false;
                }

                match self.bgm_playing_bank {
                    Some(playing) if playing == bank => false,
                    Some(2) if bank != 2 => false,
                    _ => {
                        self.bgm_playing_bank = Some(bank);
                        if let Some(slot) = self.bank_mut(bank) {
                            slot.committed = true;
                            slot.paused = false;
                        }
                        true
                    }
                }
            }
            AudioRequestKind::BgmStop { bank, fade } => {
                self.bgm_requests = self.bgm_requests.saturating_add(1);
                let Some(slot) = self.bank_mut(bank) else {
                    return false;
                };
                slot.fade = fade;
                slot.committed = false;
                slot.staged_music = None;

                if self.bgm_playing_bank == Some(bank) {
                    self.bgm_playing_bank = None;
                }
                true
            }
            AudioRequestKind::BgmPause { bank, fade } => {
                self.bgm_requests = self.bgm_requests.saturating_add(1);
                let Some(slot) = self.bank_mut(bank) else {
                    return false;
                };
                slot.fade = fade;
                slot.paused = true;
                true
            }
            AudioRequestKind::BgmVolume { bank, volume, time } => {
                self.bgm_requests = self.bgm_requests.saturating_add(1);
                let Some(slot) = self.bank_mut(bank) else {
                    return false;
                };
                slot.volume = volume;
                slot.volume_time = time;
                true
            }
            AudioRequestKind::Voice { alias, .. } => {
                self.voice_requests = self.voice_requests.saturating_add(1);
                let _ = alias;
                true
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The voice channel the message runtime talks to
// ---------------------------------------------------------------------------

/// A behaviour the voice channel reports rather than inventing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AudioNote {
    VoiceBaseUnset {
        page_voice: u16,
    },
    /// `base * 1000 + page` does not fit a `u32`.
    VoiceAliasOverflow {
        base_word: u32,
        page_voice: u16,
    },
    /// The provider answered no body length for the alias, so the Run at which
    /// the channel-status callback would end the hold is unknown.
    VoiceLengthUnavailable {
        alias: u32,
    },
    /// The provider's read failed.
    VoiceLengthFailed {
        alias: u32,
    },
    /// The dual-language mode is armed but the second voice source does not
    /// resolve this alias, so the page waits on the first lane alone.
    SecondaryVoiceUnavailable {
        alias: u32,
    },
    /// The second voice source answered, and the page will hold for whichever
    /// of the two clips is longer.
    SecondaryVoiceArmed {
        alias: u32,
        ticks: u64,
    },
    /// `PlaybackPolicy::voice_timing` is clear, so the page is not held.
    VoiceTimingDisabled {
        alias: u32,
    },

    NonVoiceSound {
        bank: i32,
        id: u16,
    },
}

pub struct VoiceChannel<'a> {
    pub tick: u64,
    pub generation: u64,
    /// `PlaybackPolicy::voice_timing`.
    pub voice_timing: bool,
    /// `PlaybackPolicy::dual_voice_wait`: arm the second (Japanese) voice lane
    /// and hold each voiced page until **both** clips have ended. Off by
    /// default; it deliberately departs from the game's own timing.
    pub dual_voice_wait: bool,
    /// `PlaybackPolicy::voice_slot_release_runs`: the post-body record tail.
    pub voice_slot_release: u64,
    /// `PlaybackPolicy::voice_load_runs`: the read before a file sound plays.
    /// A page voice is held here for it; any other file sound is held by its
    /// native row.
    pub voice_load: u64,
    pub state: &'a mut AudioState,
    pub assets: &'a mut dyn super::EventAssets,
    pub requests: &'a mut Vec<AudioRequestRecord>,
    pub notes: &'a mut Vec<AudioNote>,
    /// Per speaker row, the direction a positional page voice plays from
    /// (`World::voice_speaker_pans`); empty keeps every voice centred.
    pub speaker_pans: &'a [Option<SpatialVolume>],
}

impl VoiceChannel<'_> {
    fn publish(&mut self, kind: AudioRequestKind) {
        let order = self.requests.len();
        if let AudioRequestKind::SeStop { key, mask, fade } = kind {
            self.state.spatial.stop(key, mask, fade, self.tick);
        }
        // Every dialogue request reaches the game's sound owner, exactly as
        // `World::push_audio_request` routes script requests. In particular
        // the type-2 stop (fade 6) at a new sentence or the message's end
        // must cut the previous page's voice row; the record alone does not.
        if let Some(owner) = self.state.native_bgm.as_mut() {
            let result = u32::try_from(order)
                .ok()
                .filter(|order| *order < u32::MAX)
                .and_then(|order| {
                    self.tick
                        .checked_mul(1u64 << 32)
                        .and_then(|tick| tick.checked_add(u64::from(order) + 1))
                        .map(|serial| (order, serial))
                })
                .ok_or_else(|| "native voice producer identity overflow".to_owned())
                .and_then(|(order, serial)| {
                    owner
                        .request_audio(
                            &kind,
                            crate::bgm_control::BgmOrigin {
                                session: 1,
                                tick: self.tick,
                                order,
                                serial,
                            },
                            self.voice_load,
                        )
                        .map_err(|error| error.to_string())
                });
            if let Err(error) = result {
                self.state.native_sound_error = Some(error);
            }
        }
        self.state.apply(&kind);
        self.state.requests_seen = self.state.requests_seen.saturating_add(1);
        self.state.last_request_tick = Some(self.tick);
        self.requests.push(AudioRequestRecord {
            tick: self.tick,
            generation: self.generation,
            order,
            kind,
        });
    }
    fn note(&mut self, note: AudioNote) {
        if self.notes.len() < 64 {
            self.notes.push(note);
        }
    }
}

/// Spatial tokens for Surround page voices, disjoint from footsteps (bit 63)
/// and script request serials: bit 62, the speaker row in bits 32..48 and
/// the kind-3 alias below, so the world can follow that speaker.
const VOICE_PAN_TOKEN: u64 = 1 << 62;

pub(super) fn voice_pan_token(row: usize, alias: u32) -> u64 {
    VOICE_PAN_TOKEN | ((row as u64 & 0xFFFF) << 32) | u64::from(alias)
}

pub(super) fn voice_pan_row(token: u64) -> Option<usize> {
    (token & VOICE_PAN_TOKEN != 0 && token >> 63 == 0).then_some(((token >> 32) & 0xFFFF) as usize)
}

impl crate::message::talk::VoiceSink for VoiceChannel<'_> {
    fn play_voice(&mut self, page_voice: u16, speaker: Option<usize>) -> bool {
        let Some(base_word) = self.state.voice_base_word else {
            self.note(AudioNote::VoiceBaseUnset { page_voice });
            return false;
        };
        let Some(alias) = base_word
            .checked_mul(VOICE_BASE_MULTIPLIER)
            .and_then(|base| base.checked_add(u32::from(page_voice)))
        else {
            self.note(AudioNote::VoiceAliasOverflow {
                base_word,
                page_voice,
            });
            return false;
        };
        self.state.voice_key = self.state.voice_key.wrapping_add(1) & 0xff;
        let key = 0x2000_0000 | self.state.voice_key;
        let request = AudioRequestKind::Voice {
            base_word,
            page_voice: u32::from(page_voice),
            alias,
            key,

            params: SeParams {
                p5: 0,
                p6: 0x70,
                p7: 0x40,
                p8: 0,
            },
            spatial: speaker.and_then(|row| {
                let volume = self.speaker_pans.get(row).copied().flatten()?;
                Some(SpatialVolume {
                    token: voice_pan_token(row, alias),
                    ..volume
                })
            }),
        };
        self.state.voices_started = self.state.voices_started.saturating_add(1);
        if !self.voice_timing {
            self.publish(request);
            self.note(AudioNote::VoiceTimingDisabled { alias });
            return false;
        }
        let length = match self.assets.voice_length(alias) {
            Ok(length) => length,
            Err(_) => {
                self.note(AudioNote::VoiceLengthFailed { alias });
                None
            }
        };
        // The second (Japanese) lane, when the dual-language recording mode is
        // armed. The EVD scripts are byte-identical between the two releases,
        // so the page's voice number — and therefore this kind-3 alias — is the
        // same on both discs; only the body behind it differs. A line voiced in
        // one language only resolves on one side, and the page then waits for
        // whichever clip exists.
        let secondary = if self.dual_voice_wait {
            match self.assets.voice_length_secondary(alias) {
                Ok(length) => length,
                Err(_) => {
                    self.note(AudioNote::VoiceLengthFailed { alias });
                    None
                }
            }
        } else {
            None
        };
        if self.dual_voice_wait {
            match secondary {
                Some(length) => self.note(AudioNote::SecondaryVoiceArmed {
                    alias,
                    ticks: length.ticks(),
                }),
                None => self.note(AudioNote::SecondaryVoiceUnavailable { alias }),
            }
        }
        self.state.voice_secondary = match secondary {
            Some(length) => VoiceChannelState {
                alias: Some(alias),
                started_tick: self.tick,
                ticks: length.ticks(),
                release_ticks: self.voice_slot_release,
                load_ticks: self.voice_load,
                pending: None,
                elapsed: 0,
                counted_tick: None,
                lip_frames_bits: Some(0),
            },
            None => VoiceChannelState::default(),
        };
        let Some(length) = length else {
            // Without its length the clip has no timeline to wait on.
            self.publish(request);
            self.state.voice_lengths_unavailable =
                self.state.voice_lengths_unavailable.saturating_add(1);
            self.note(AudioNote::VoiceLengthUnavailable { alias });

            return self.state.voice_secondary.playing();
        };
        // The clip plays once its read ends (`AudioState::advance_voice`).
        let pending = if self.voice_load == 0 {
            self.publish(request);
            None
        } else {
            Some(request)
        };
        self.state.voice = VoiceChannelState {
            alias: Some(alias),
            started_tick: self.tick,
            ticks: length.ticks(),
            release_ticks: self.voice_slot_release,
            load_ticks: self.voice_load,
            pending,
            elapsed: 0,
            counted_tick: None,
            lip_frames_bits: Some(0),
        };
        true
    }

    fn is_playing_se(&mut self) -> u32 {
        let answer = self.state.voice.is_playing_se();
        if answer != crate::message::talk::slot::FREE
            && self.state.voice.counted_tick != Some(self.tick)
        {
            self.state.voice.counted_tick = Some(self.tick);
            self.state.voice_hold_runs = self.state.voice_hold_runs.saturating_add(1);
        }
        answer
    }

    fn is_playing_se_secondary(&mut self) -> Option<u32> {
        if !self.dual_voice_wait {
            return None;
        }
        let answer = self.state.voice_secondary.is_playing_se();
        // A page whose second lane has already been released — or was never
        // armed, because this line is voiced in English only — must not be
        // held by it. Reporting `FREE` is that: the fold in
        // `talk::dual_lane_answer` then leaves the first lane's answer alone.
        if answer != crate::message::talk::slot::FREE
            && self.state.voice_secondary.counted_tick != Some(self.tick)
        {
            self.state.voice_secondary.counted_tick = Some(self.tick);
            // A Run the *second* lane held on its own is a hold this page
            // would not otherwise have had, and is counted like the first's.
            if !self.state.voice.playing() {
                self.state.voice_hold_runs = self.state.voice_hold_runs.saturating_add(1);
            }
        }
        Some(answer)
    }

    fn stop_voice(&mut self) {
        // Stopping the dialogue voice always stops type 2 with fade 6, even
        // after logical body timing has ended. A physical sequence may still
        // tail.
        self.publish(stop_type_se(2, 6));
        if self.state.voice.playing() || self.state.voice_secondary.playing() {
            self.state.voices_cut = self.state.voices_cut.saturating_add(1);
        }
        self.state.cut_voices();
    }

    fn play_sound(&mut self, bank: i32, id: u16) {
        self.publish(AudioRequestKind::SePlay {
            bank,
            id: u32::from(id),

            packed: 0x1000_0000,
            positional: false,
            in_world: false,
            spatial: None,
            params: SeParams {
                p5: 0,
                p6: 0x70,
                p7: 0x40,
                p8: 0,
            },
        });
        self.note(AudioNote::NonVoiceSound { bank, id });
    }
}

/// The `EventAssets` answer a page voice needs, kept beside the world so a
/// provider can hand it over without linking `lycoris-audio`.
pub type VoiceLengthResult = io::Result<Option<VoiceLength>>;

#[cfg(test)]
#[path = "../../tests/unit/world/audio/lip_tests.rs"]
mod lip_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/audio/bank_readiness_tests.rs"]
mod bank_readiness_tests;
