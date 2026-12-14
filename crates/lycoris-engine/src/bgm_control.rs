//! BGM control of the sound and sound-manager state. Music counts as ready only once the
//! sound service confirms it; neither an endpoint nor elapsed EE Runs can mark it ready.

use crate::bgm_source::{BgmBoundary, BgmBoundaryKind, BgmToken};
use crate::camera_runtime::r5900;
use std::{fmt, io, mem};

pub const MUSIC_COUNT: u32 = 134;
pub const MUSIC_DISK_BASE: u32 = 41;
pub const MUSIC_MASTER_VOLUME: i32 = 0x4000;
/// Playing an in-memory buffer stores 30000 as the manager music word and
/// queue entry. A push keeps it, and a pop's task 7 would index the music
/// list with it, so a pop of kept on-memory music stays refused.
pub const ON_MEMORY_MUSIC_WORD: u32 = 30000;
pub const PLAYBACK_RAMP_TARGET: i32 = 127;
pub const PLAYBACK_RAMP_DIVISOR: i32 = 128;
// One fade-out of all SE can publish sixty independent handle operations.
// Music and the query/room tail retain the same ordered producer queue.
pub const MAX_BGM_COMMANDS: usize = 128;
pub const MAX_BGM_EFFECTS: usize = 32;
pub const MAX_BGM_RETIRED: usize = 32;

pub fn music_disk_index(music: u32) -> Option<u32> {
    (1..=MUSIC_COUNT)
        .contains(&music)
        .then_some(MUSIC_DISK_BASE + music)
}

/// Last music number whose on-memory file id is read from the executable's
/// static data. From music 209 on the read reaches writable runtime globals.
pub const ON_MEMORY_PINNED_LAST: u32 = 208;
/// An on-memory music's file id is the halfword at its music-list row, read
/// with no range test. The music list (134 rows of 4 bytes) gives 41+music;
/// music 135..=208 read past it, into static data (zero words, the reverb
/// parameter table, float pools and strings), as the USA executable holds
/// them.
pub const ON_MEMORY_OVERRUN_FILES: [u16; 74] = [
    0, 0, 8191, 0, 126, 34464, 8191, 0, // 135..=142
    126, 20000, 8191, 0, 126, 20000, 12287, 0, // 143..=150
    126, 15000, 16383, 0, 126, 10000, 12287, 0, // 151..=158
    126, 20000, 20479, 0, 126, 10000, 16383, 0, // 159..=166
    126, 10000, 0, 0, 0, 0, 0, 0, // 167..=174
    0, 0, 16329, 0, 16457, 16424, 16424, 16388, // 175..=182
    16388, 16329, 16201, 16406, 16501, 16562, 49308, 49803, // 183..=190
    0, 0, 32918, 34712, 49859, 38045, 0, 0, // 191..=198
    0, 0, 32918, 34712, 56707, 148, 32918, 38301, // 199..=206
    35456, 0, // 207..=208
];

/// The file id loaded for an on-memory music, or None where the halfword
/// read is not static data.
pub fn on_memory_music_file(music: u32) -> Option<u16> {
    match music {
        1..=MUSIC_COUNT => Some((MUSIC_DISK_BASE + music) as u16),
        135..=ON_MEMORY_PINNED_LAST => Some(ON_MEMORY_OVERRUN_FILES[(music - 135) as usize]),
        _ => None,
    }
}

/// What the game's EE does with an on-memory music's file. The load takes
/// the length from the storage TOC copy: the low 24 bits of the file's
/// sector word, shifted left 11. The TOC is held as three 0x1200-word arrays
/// (LBA, sectors, logical id), so ids 0x1200..0x23FF read the logical-id
/// array and ids from 0x2400 read storage memory past the TOC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnMemoryFile {
    /// Files 42..=175 are the music streams: the file of music `music` is
    /// loaded and played from memory as that music.
    Stream { file: u16, music: u32 },
    /// File 0x1FFF: logical-id word 0xDFF gives 0x7A0CB800 bytes on both
    /// discs. No allocation that large succeeds, the load returns -1, and the
    /// run clears the pending music and takes the music-0 path in the same Run.
    LoadFails { file: u16 },
    /// File 0: the file system points it at the TOC sector 0x78D83 and the
    /// TOC gives 27 sectors (both discs), so the 0xD800-byte TOC loads and
    /// phase 6 plays it from memory. Those bytes are not a music stream; what
    /// the IOP sound driver does with them is outside the EE code.
    NotMusic { file: u16 },
    /// The file id or its length is runtime memory (music above 208, or an id
    /// from 0x2400): not fixed by the executable or the disc.
    Unpinned { file: Option<u16> },
}

impl OnMemoryFile {
    /// The `--playtest` note for an on-memory music whose file cannot be
    /// played as a stream; None for a stream or for a load that fails in the game.
    pub fn playtest_note(&self, music: u32) -> Option<String> {
        match self {
            Self::Stream { .. } | Self::LoadFails { .. } => None,
            Self::NotMusic { file } => Some(format!(
                "on-memory music {music} loads file {file}, which is not a music stream; \
                 the IOP's handling of it is unknown, so the music does not sound"
            )),
            Self::Unpinned { file: Some(file) } => Some(format!(
                "on-memory music {music} loads file {file}, whose length retail reads from \
                 runtime memory; the music does not sound"
            )),
            Self::Unpinned { file: None } => Some(format!(
                "on-memory music {music} reads its file id from runtime memory past \
                 RadiMusicList; the music does not sound"
            )),
        }
    }
}

pub fn on_memory_file(music: u32) -> OnMemoryFile {
    let Some(file) = on_memory_music_file(music) else {
        return OnMemoryFile::Unpinned { file: None };
    };
    match u32::from(file) {
        id @ 42..=175 => OnMemoryFile::Stream {
            file,
            music: id - MUSIC_DISK_BASE,
        },
        0 => OnMemoryFile::NotMusic { file },
        0x1fff => OnMemoryFile::LoadFails { file },
        _ => OnMemoryFile::Unpinned { file: Some(file) },
    }
}

/// The music whose stream the source prepares and plays for a pending
/// selector, or None when an on-memory file is not a stream.
fn pending_source(pending: &BgmPending) -> Option<u32> {
    if pending.flags & 1 == 0 {
        return Some(pending.music);
    }
    match on_memory_file(pending.music) {
        OnMemoryFile::Stream { music, .. } => Some(music),
        _ => None,
    }
}

pub fn music_volume_register(volume: i32, master: i32) -> i32 {
    let x = master.wrapping_mul(volume);
    let hi = (i64::from(0x8001_0003u32 as i32) * i64::from(x)) >> 32;
    let value = ((hi + i64::from(x)) >> 14) + i64::from((x as u32) >> 31);
    value.clamp(0, 0x7fff) as i32
}

/// The selected world clock counter is read as an unsigned word. The -1
/// result outside both strict windows is a sentinel: idle leaves the register
/// alone, while an accepted phase-6 play uses full volume. The sound state
/// keeps no sampled clock or factor; the world clock holds it.
pub fn music_world_clock_factor(selected_clock_word: u32) -> f32 {
    let minute = (selected_clock_word % crate::world::clock::DAY_TICKS as u32)
        / crate::world::clock::MINUTE_TICKS as u32;
    let delta = if minute > 390 && minute < 420 {
        minute - 390
    } else if minute > 1080 && minute < 1110 {
        minute - 1080
    } else {
        return -1.0;
    };
    // The soft-double comparisons/subtraction are exact for these integers;
    // separate EE mul.s/sub.s follow.
    r5900::sub(1.0, r5900::mul(f32::from_bits(0x3d08_8889), delta as f32)).max(0.0)
}

fn factor_volume(volume: i32, factor: f32) -> i32 {
    // Both consumers load the bank/pending volume with lhu, followed by
    // cvt.s.w, mul.s and truncating cvt.w.s. All results fit signed i32.
    r5900::mul(f32::from(volume as u16), factor) as i32
}

pub fn stream_header_gain(register: i32, ramp: i32) -> i16 {
    let product = i64::from(register) * i64::from(ramp);
    (product / i64::from(PLAYBACK_RAMP_DIVISOR.max(1)))
        .clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BgmInfo {
    pub bank: i32,
    pub music: u32,
    pub volume: i32,
    pub field_08: u32,
    /// The play's fade-in duration, forwarded in the IOP play request.
    pub field_0c: u32,
    pub flags: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BgmRequest {
    Set(BgmInfo),
    Play { bank: i32 },
    Stop { bank: i32, fade: u32 },
    Pause { bank: i32, fade: u32 },
    Volume { bank: i32, volume: i32, time: i32 },
}

impl BgmRequest {
    pub fn decode(opcode: u8, argument: u8, operands: &[i64]) -> Option<Self> {
        let bank = i32::from(argument & 3);
        let word = |index: usize| operands.get(index).map(|value| *value as u32);
        match opcode {
            0x70 => {
                let word0 = word(0)?;
                let word1 = word(1).unwrap_or(0);
                Some(Self::Set(BgmInfo {
                    bank,
                    music: word0 & 0xffff,
                    volume: ((word0 >> 16) & 0x7fff) as i32,
                    field_08: word1 & 0xffff,
                    field_0c: word1 >> 16,
                    flags: u32::from(argument & 0x40 != 0) | (u32::from(argument & 0x80 != 0) << 1),
                }))
            }
            0x71 => Some(Self::Play { bank }),
            0x72 => {
                let fade = word(0)? & 0xffff;
                Some(if argument & 0x80 != 0 {
                    Self::Pause { bank, fade }
                } else {
                    Self::Stop { bank, fade }
                })
            }
            0x73 => {
                let word0 = word(0)?;
                Some(Self::Volume {
                    bank,
                    volume: (word0 & 0xffff) as i32,
                    time: (word0 >> 16) as i32,
                })
            }
            _ => None,
        }
    }

    pub fn opcode(&self) -> u8 {
        match self {
            Self::Set(_) => 0x70,
            Self::Play { .. } => 0x71,
            Self::Stop { .. } | Self::Pause { .. } => 0x72,
            Self::Volume { .. } => 0x73,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BgmBank {
    pub flags: u32,
    pub music: u32,
    pub volume: i32,
    pub field_08: u32,
    pub field_0c: u32,
    pub paused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmPending {
    pub bank: i32,
    pub music: u32,
    pub volume: i32,
    pub field_08: u32,
    pub field_0c: u32,
    pub flags: u32,
    /// The song counts as played to its end: it takes the bank and nothing
    /// sounds.
    #[serde(default)]
    pub played_out: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VolumeRamp {
    pub elapsed: f32,
    pub duration: f32,
    pub from: f32,
    pub to: f32,
    pub from_register: bool,
}

impl Default for VolumeRamp {
    fn default() -> Self {
        Self {
            elapsed: -1.0,
            duration: 0.0,
            from: 0.0,
            to: 0.0,
            from_register: false,
        }
    }
}
impl VolumeRamp {
    pub fn running(&self) -> bool {
        self.elapsed >= 0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VolumeRampBits {
    pub elapsed: u32,
    pub duration: u32,
    pub from: u32,
    pub to: u32,
    pub from_register: bool,
}
impl From<VolumeRamp> for VolumeRampBits {
    fn from(ramp: VolumeRamp) -> Self {
        Self {
            elapsed: ramp.elapsed.to_bits(),
            duration: ramp.duration.to_bits(),
            from: ramp.from.to_bits(),
            to: ramp.to.to_bits(),
            from_register: ramp.from_register,
        }
    }
}
impl From<VolumeRampBits> for VolumeRamp {
    fn from(ramp: VolumeRampBits) -> Self {
        Self {
            elapsed: f32::from_bits(ramp.elapsed),
            duration: f32::from_bits(ramp.duration),
            from: f32::from_bits(ramp.from),
            to: f32::from_bits(ramp.to),
            from_register: ramp.from_register,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BgmPhase {
    Idle = 0,
    FadeOld = 1,
    WaitRampAndStop = 2,
    ReleaseOld = 3,
    PreparePending = 4,
    AwaitFile = 5,
    AdmitPending = 6,
    AwaitPlayedPublication = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QualifiedBgmInit {
    pub version: u32,
    pub manager_disabled: bool,
    pub ring_bytes: u32,
    pub prepared_capacity: u8,
}
impl QualifiedBgmInit {
    /// Shape of the USA build's sound-manager init payload. Whether the music source
    /// and catalog are supported is checked separately, not implied here.
    pub fn usa_small_ring(manager_disabled: bool) -> Self {
        Self {
            version: 1,
            manager_disabled,
            ring_bytes: 0x18000,
            prepared_capacity: 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BgmOrigin {
    pub session: u64,
    pub tick: u64,
    pub order: u32,
    pub serial: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BgmSourceCommand {
    Sound(crate::native_sound::NativeSoundCommand),
    EnsurePrepared {
        token: BgmToken,
        music: u32,
    },
    Play {
        token: BgmToken,
        music: u32,
        /// The play request's fade-in duration despite its name, not a byte seek.
        start_offset: u32,
        resume: bool,
        /// Fade duration to target 127: zero reaches full level on the
        /// first IOP wake; producer Pop uses sixty wakes from level0. This is
        /// a duration, never the requested/current volume register or gain.
        ramp: u16,
        /// The in-memory play: its input is already resident, so no disc
        /// read comes before the producer.
        on_memory: bool,
    },
    Stop {
        token: BgmToken,
        handle: i32,
        fade: u16,
    },
    Push {
        token: BgmToken,
        handle: i32,
    },
    SetRegister {
        register: i32,
    },
    QueryPlayed {
        token: BgmToken,
        handle: i32,
    },
    RequestLiveness {
        token: BgmToken,
        handle: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StampedBgmSourceCommand {
    pub serial: u64,
    pub origin: BgmOrigin,
    pub boundary: BgmBoundary,
    pub command: BgmSourceCommand,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BgmReceiptKind {
    Sound(crate::native_sound::NativeSoundReceipt),
    Prepared { music: u32 },
    RequestAdmission { accepted: bool },
    PlayReply { handle: i32 },
    Liveness { playing: bool },
    QuerySample { value: u32 },
    QueryComplete,
    SourceRetired,
    Unsupported { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmReceipt {
    pub serial: u64,
    pub token: BgmToken,
    pub command_serial: Option<u64>,
    pub boundary: BgmBoundary,
    pub kind: BgmReceiptKind,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BgmEffect {
    Register { register: i32 },
    Push { handle: i32 },
    PlayAccepted { bank: i32, music: u32, resume: bool },
    StopAccepted { selector: i32, fade: u16 },
    ReleaseBank { bank: i32 },
    Reset { previous_reset: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StampedBgmEffect {
    pub effect_serial: u64,
    pub origin: BgmOrigin,
    pub boundary: BgmBoundary,
    pub token: Option<BgmToken>,
    pub effect: BgmEffect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BgmCommandOutcome {
    Accepted,
    Ignored,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmUnsupported {
    pub reason: String,
}
impl fmt::Display for BgmUnsupported {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.reason.fmt(formatter)
    }
}
impl std::error::Error for BgmUnsupported {}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmReceiptError {
    pub reason: String,
}
impl fmt::Display for BgmReceiptError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.reason.fmt(formatter)
    }
}
impl std::error::Error for BgmReceiptError {}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmManagerSlot {
    pub music: u32,
    pub token: BgmToken,
    pub origin: BgmOrigin,
    pub handle: Option<i32>,
    pub request_admitted: bool,
    pub play_command: Option<u64>,
    pub liveness: Option<bool>,
    pub liveness_command: Option<u64>,
    pub source_retired: bool,
    /// The manager's per-slot music word, which a stop matches its selector
    /// against: the music a play stores, 30000 for an in-memory play, and the
    /// pushed word for a pop.
    #[serde(default)]
    pub word: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmPlayedQuery {
    pub token: BgmToken,
    pub command_serial: u64,
    pub admitted: bool,
    pub sampled: Option<u32>,
    pub completed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmRetainedSelection {
    /// The manager's pushed music word, copied from its music word by a push.
    pub music: u32,
    pub token: BgmToken,
    /// The pushed slot's source music (the file its producer streams). It
    /// differs from `music` only for an on-memory play (word 30000). A pop
    /// replays the pushed word; the source resumes this producer.
    #[serde(default)]
    pub source: u32,
}

/// Completion of preparing a music source; it does not mean the IOP is playing it.
/// A superseded pending selector still waits for this exact callback.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmPreparationCallback {
    pub token: BgmToken,
    pub music: u32,
    pub command_serial: u64,
    pub origin: BgmOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmEeManagerSnapshot {
    pub slots: Vec<BgmManagerSlot>,
    pub pending_count: u32,
    pub admitted_count: u32,
    pub selected_slot: i32,
    pub task: u8,
    pub busy: bool,
    pub disabled: bool,
    pub music: u32,
    pub start_offset: u32,
    pub last_handle: i32,
    pub retained: Option<BgmRetainedSelection>,
    pub query: Option<BgmPlayedQuery>,
    pub returned_played: u32,
    pub published_played: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmControlSnapshot {
    pub profile: QualifiedBgmInit,
    pub banks: [BgmBank; 3],
    pub pending: Option<BgmPending>,
    pub active_bank: i32,
    pub phase: BgmPhase,
    pub bank2_owns: bool,
    pub ramp: VolumeRampBits,
    pub register: i32,
    pub master: i32,
    pub reset_id: u64,
    pub manager: BgmEeManagerSnapshot,
    /// The same sound-manager task/busy bytes arbitrate music and room work.
    /// None keeps providers without the IOP witnesses explicitly separate.
    pub sound: Option<crate::native_sound::NativeSoundControl>,
    pub bank_tokens: [Option<BgmToken>; 3],
    pub pending_token: Option<BgmToken>,
    pub pending_origin: BgmOrigin,
    pub ramp_origin: BgmOrigin,
    pub prepared: Vec<(BgmToken, u32)>,
    pub preparation_callbacks: Vec<BgmPreparationCallback>,
    pub retired: Vec<BgmToken>,
    pub commands: Vec<StampedBgmSourceCommand>,
    pub effects: Vec<StampedBgmEffect>,
    pub next_serial: u64,
    pub next_incarnation: u64,
    pub last_receipt: u64,
    pub last_boundary: BgmBoundary,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmControlStep {
    pub commands: Vec<StampedBgmSourceCommand>,
    pub effects: Vec<StampedBgmEffect>,
    pub snapshot: BgmControlSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmController {
    state: BgmControlSnapshot,
}

fn unsupported(reason: impl Into<String>) -> BgmUnsupported {
    BgmUnsupported {
        reason: reason.into(),
    }
}
fn receipt_error(reason: impl Into<String>) -> BgmReceiptError {
    BgmReceiptError {
        reason: reason.into(),
    }
}

impl BgmController {
    pub fn new(profile: QualifiedBgmInit) -> Result<Self, BgmUnsupported> {
        if profile.version != 1 || profile.ring_bytes != 0x18000 || profile.prepared_capacity != 3 {
            return Err(unsupported("music init profile unsupported"));
        }
        Ok(Self {
            state: BgmControlSnapshot {
                profile,
                banks: [BgmBank::default(); 3],
                pending: None,
                active_bank: -1,
                phase: BgmPhase::Idle,
                bank2_owns: false,
                ramp: VolumeRamp::default().into(),
                register: 0,
                master: MUSIC_MASTER_VOLUME,
                reset_id: 1,
                manager: BgmEeManagerSnapshot {
                    slots: Vec::new(),
                    pending_count: 0,
                    admitted_count: 0,
                    selected_slot: -1,
                    task: 0,
                    busy: false,
                    disabled: profile.manager_disabled,
                    music: 0,
                    start_offset: 0,
                    last_handle: 0,
                    retained: None,
                    query: None,
                    returned_played: 0,
                    published_played: 0,
                },
                sound: None,
                bank_tokens: [None; 3],
                pending_token: None,
                pending_origin: BgmOrigin::default(),
                ramp_origin: BgmOrigin::default(),
                prepared: Vec::new(),
                preparation_callbacks: Vec::new(),
                retired: Vec::new(),
                commands: Vec::new(),
                effects: Vec::new(),
                next_serial: 1,
                next_incarnation: 1,
                last_receipt: 0,
                last_boundary: BgmBoundary::default(),
            },
        })
    }
    pub fn snapshot(&self) -> BgmControlSnapshot {
        self.state.clone()
    }
    pub fn restore(&mut self, saved: &BgmControlSnapshot) -> Result<(), BgmReceiptError> {
        saved.validate()?;
        if saved.profile != self.state.profile {
            return Err(receipt_error("music restore profile differs"));
        }
        self.state = saved.clone();
        Ok(())
    }
    pub fn playing(&self) -> i32 {
        self.state.active_bank
    }
    pub fn active_bank(&self) -> i32 {
        self.playing()
    }
    pub fn phase(&self) -> BgmPhase {
        self.state.phase
    }
    pub fn bank(&self, bank: i32) -> Option<&BgmBank> {
        self.state.bank(bank)
    }
    pub fn current_music(&self) -> Option<u32> {
        self.state.current_music()
    }
    pub fn bank2_owns(&self) -> bool {
        self.state.bank2_owns
    }
    pub fn register(&self) -> i32 {
        self.state.register
    }
    pub fn ramp(&self) -> VolumeRamp {
        self.state.ramp.into()
    }
    pub fn pending(&self) -> Option<BgmPending> {
        self.state.pending
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        self.state.fold_digest(word);
    }
    pub fn retained_bytes(&self) -> usize {
        self.state.retained_bytes()
    }
    pub fn trigger_holds(&self, flags: u16) -> Result<bool, BgmUnsupported> {
        Ok(self.state.phase != BgmPhase::Idle || (flags == 0 && self.state.active_bank >= 0))
    }
    pub fn take_step(&mut self) -> BgmControlStep {
        let commands = mem::take(&mut self.state.commands);
        let effects = mem::take(&mut self.state.effects);
        BgmControlStep {
            commands,
            effects,
            snapshot: self.snapshot(),
        }
    }
    /// The represented Camp Stack route saves/restores SE only. Pausing the
    /// BGM owns the distinct music push; duplicating it here rewinds music.
    pub fn stack(
        &mut self,
        pushed: bool,
        fade: u32,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        if self.state.sound.is_none() {
            return Ok(BgmCommandOutcome::Ignored);
        }
        self.sound_request(origin, |sound, _, _| {
            Ok((true, sound.stack(pushed, fade as u16)))
        })
    }

    pub fn install_sound(
        &mut self,
        profile: crate::native_sound::NativeSoundProfile,
    ) -> Result<(), BgmUnsupported> {
        if self.state.sound.is_some() || self.state.last_boundary.iop_frame != 0 {
            return Err(unsupported("sound install twice or after IOP frame 0"));
        }
        self.state.sound = Some(crate::native_sound::NativeSoundControl::new(profile));
        Ok(())
    }
    pub fn has_native_sound(&self) -> bool {
        self.state.sound.is_some()
    }

    /// Resolve the most recent allocation for the page's packed play key.
    /// A replay of the same clip can still have an older fading instance.
    pub(crate) fn page_voice_row(&self, key: u32) -> Option<&crate::native_sound::SeAdminRow> {
        self.state
            .sound
            .as_ref()?
            .rows
            .iter()
            .flatten()
            .filter(|row| row.bank == -1 && row.packed == (key | 0x8000_0000))
            .max_by_key(|row| row.admin)
    }
    pub(crate) fn file_sound_pending(&self, tick: u64) -> bool {
        self.state.sound.as_ref().is_some_and(|sound| {
            sound
                .rows
                .iter()
                .flatten()
                .any(|row| row.read.is_some_and(|read| tick < read.ready_tick))
        })
    }

    pub(crate) fn room_pending(&self) -> bool {
        self.state
            .sound
            .as_ref()
            .is_some_and(|sound| sound.pending_room != -1)
    }

    /// The loading check reads the sound owner's pending room and phase, not
    /// the separate sound-manager task. No native sound owner is unknown.
    pub fn sound_loading(&self) -> Option<bool> {
        self.state
            .sound
            .as_ref()
            .map(|sound| sound.pending_room != -1 || self.state.phase != BgmPhase::Idle)
    }
    pub fn stage_sound_bank_load(
        &mut self,
        source: crate::native_sound::NativeBankLoad,
    ) -> Result<bool, BgmUnsupported> {
        self.state
            .sound
            .as_mut()
            .ok_or_else(|| unsupported("sound bank load without sound driver"))?
            .stage_bank_load(source)
            .map_err(|error| unsupported(error.to_string()))
    }
    pub fn take_completed_sound_bank_load(
        &mut self,
    ) -> Option<crate::native_sound::NativeBankLoad> {
        self.state.sound.as_mut()?.take_completed_bank_load()
    }
    pub fn has_sound_source(&self, token: u64) -> bool {
        self.state.sound.as_ref().is_some_and(|sound| {
            sound
                .rows
                .iter()
                .flatten()
                .any(|row| row.spatial_token == Some(token))
        })
    }
    pub fn sound_distance_curve(&self) -> Option<[i16; 4]> {
        self.state.sound.as_ref().map(|sound| sound.distance_curve)
    }
    pub fn set_sound_play_gate(&mut self, value: u8) {
        if let Some(sound) = &mut self.state.sound {
            sound.play_gate = value;
        }
    }
    pub fn sound_bound_reverb(&self) -> Option<u8> {
        self.state.sound.as_ref().map(|sound| sound.bound_reverb)
    }
    pub fn set_sound_bound_reverb(&mut self, value: u8) {
        if let Some(sound) = &mut self.state.sound {
            sound.bound_reverb = value;
        }
    }
    pub fn request_room(
        &mut self,
        room: u8,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        self.sound_request(origin, |sound, _, _| {
            sound.request_room(room);
            Ok((true, Vec::new()))
        })
    }
    pub fn set_sound_output(
        &mut self,
        mode: u8,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        if self
            .state
            .sound
            .as_ref()
            .is_some_and(|sound| sound.speaker_mode == mode)
        {
            return Ok(BgmCommandOutcome::Ignored);
        }
        self.sound_request(origin, |sound, _, _| {
            Ok((true, sound.set_speaker_mode(mode)))
        })
    }
    pub fn request_se(
        &mut self,
        request: crate::native_sound::NativeSePlay,
        origin: BgmOrigin,
        file_read_runs: u64,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        self.sound_request(origin, |sound, task, disabled| {
            sound.play(request, task, disabled, origin.tick, file_read_runs)
        })
    }
    pub fn stop_se(
        &mut self,
        key: u32,
        mask: u32,
        fade: u32,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        self.sound_request(origin, |sound, _, disabled| {
            Ok((
                true,
                if disabled {
                    Vec::new()
                } else {
                    sound.stop(key, mask, fade as u16)
                },
            ))
        })
    }
    pub fn spatial_se(
        &mut self,
        value: crate::world::audio::SpatialVolume,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        self.sound_request(origin, |_, _, disabled| {
            Ok((
                true,
                if disabled {
                    Vec::new()
                } else {
                    vec![crate::native_sound::NativeSoundCommand::Spatial(value)]
                },
            ))
        })
    }
    pub fn stop_se_bank(
        &mut self,
        bank: i32,
        fade: u32,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        self.sound_request(origin, |sound, _, disabled| {
            Ok((
                true,
                if disabled {
                    Vec::new()
                } else {
                    sound.stop_bank(bank, fade as u16)
                },
            ))
        })
    }
    fn sound_request(
        &mut self,
        origin: BgmOrigin,
        request: impl FnOnce(
            &mut crate::native_sound::NativeSoundControl,
            u8,
            bool,
        )
            -> io::Result<(bool, Vec<crate::native_sound::NativeSoundCommand>)>,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        let mut candidate = self.clone();
        candidate.state.last_boundary = candidate.state.last_boundary.with_ee_tick(origin.tick);
        candidate.state.last_boundary.kind = BgmBoundaryKind::Command;
        let sound = candidate
            .state
            .sound
            .as_mut()
            .ok_or_else(|| unsupported("room/SE request without sound driver"))?;
        let (accepted, commands) = request(
            sound,
            candidate.state.manager.task,
            candidate.state.manager.disabled,
        )
        .map_err(|error| unsupported(error.to_string()))?;
        for command in commands {
            candidate.command(origin, BgmSourceCommand::Sound(command))?;
        }
        *self = candidate;
        Ok(if accepted {
            BgmCommandOutcome::Accepted
        } else {
            BgmCommandOutcome::Refused
        })
    }

    pub fn request(
        &mut self,
        request: BgmRequest,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        let mut candidate = self.clone();
        candidate.state.last_boundary = candidate.state.last_boundary.with_ee_tick(origin.tick);
        candidate.state.last_boundary.kind = BgmBoundaryKind::Command;
        let outcome = candidate.request_inner(request, origin)?;
        *self = candidate;
        Ok(outcome)
    }
    fn request_inner(
        &mut self,
        request: BgmRequest,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        match request {
            BgmRequest::Set(info) => {
                let Some(index) = bank_index(info.bank) else {
                    return Ok(BgmCommandOutcome::Ignored);
                };
                if self.playing() != info.bank {
                    // A new track on a bank that is not playing clears its
                    // pause, so a later play starts it instead of resuming.
                    let record = self.state.banks[index];
                    self.state.banks[index] = BgmBank {
                        flags: info.flags,
                        music: info.music,
                        volume: info.volume,
                        field_08: info.field_08,
                        field_0c: info.field_0c,
                        paused: record.paused && record.music == info.music,
                    };
                } else {
                    let pending_bank = self.state.pending.map_or(-1, |pending| pending.bank);
                    if pending_bank != -1 && pending_bank != info.bank {
                        self.state.banks[index].music = info.music;
                        self.state.banks[index].field_08 = info.field_08;
                        self.state.banks[index].field_0c = info.field_0c;
                        self.state.banks[index].flags = info.flags;
                        if self.state.banks[index].volume != info.volume {
                            self.volume(info.bank, info.volume, info.field_08 as i32, origin)?;
                        }
                    } else if self.state.banks[index].music != info.music {
                        self.set_pending(
                            BgmPending {
                                bank: info.bank,
                                music: info.music,
                                volume: info.volume,
                                field_08: info.field_08,
                                field_0c: info.field_0c,
                                flags: info.flags,
                                played_out: false,
                            },
                            origin,
                        )?;
                        self.state.bank2_owns = info.bank == 2;
                        self.state.banks[index].music = info.music;
                        self.state.banks[index].volume = info.volume;
                    } else {
                        if self.state.banks[index].volume != info.volume {
                            self.volume(info.bank, info.volume, info.field_08 as i32, origin)?;
                        }
                        self.state.banks[index].field_08 = info.field_08;
                        self.state.banks[index].field_0c = info.field_0c;
                        self.state.banks[index].flags = info.flags;
                    }
                }
            }
            BgmRequest::Play { bank } => {
                let Some(index) = bank_index(bank) else {
                    return Ok(BgmCommandOutcome::Ignored);
                };
                if self.playing() == bank || (bank != 2 && self.state.bank2_owns) {
                    return Ok(BgmCommandOutcome::Ignored);
                }
                let record = self.state.banks[index];
                self.set_pending(
                    BgmPending {
                        bank,
                        music: record.music,
                        volume: record.volume,
                        field_08: record.field_08,
                        field_0c: record.field_0c,
                        flags: record.flags,
                        played_out: false,
                    },
                    origin,
                )?;
                self.state.bank2_owns = bank == 2;
            }
            BgmRequest::Stop { bank, fade } => {
                return self.stop_bank(bank, fade, origin);
            }
            BgmRequest::Pause { bank, fade } => {
                let bank = if bank < 0 { self.playing() } else { bank };
                let Some(index) = bank_index(bank) else {
                    return Ok(BgmCommandOutcome::Ignored);
                };
                if bank != self.playing() {
                    return Ok(BgmCommandOutcome::Ignored);
                }
                for other in 0..3 {
                    if other != index && self.state.banks[other].paused {
                        self.stop_bank(other as i32, fade, origin)?;
                    }
                }
                // The music push returns early when no stream is queued or
                // none is selected, leaving the pushed word alone. Pausing
                // still marks the bank paused and stops it.
                if !self.state.manager.disabled
                    && let Some(slot) = self.selected_slot().cloned()
                {
                    // The push request carries no handle and is sent whether
                    // or not the Play reply has arrived; the pushed word takes
                    // the music word unconditionally. The source snapshots the
                    // slot's live owner by token.
                    let handle = slot.handle.unwrap_or(0);
                    self.command(
                        origin,
                        BgmSourceCommand::Push {
                            token: slot.token,
                            handle,
                        },
                    )?;
                    self.effect(origin, Some(slot.token), BgmEffect::Push { handle })?;
                    self.state.manager.retained = Some(BgmRetainedSelection {
                        music: self.state.manager.music,
                        token: slot.token,
                        source: slot.music,
                    });
                }
                self.state.banks[index].paused = true;
                return self.stop_bank(bank, fade, origin);
            }
            BgmRequest::Volume { bank, volume, time } => {
                return self.volume(bank, volume, time, origin);
            }
        }
        Ok(BgmCommandOutcome::Accepted)
    }
    /// The pending start of `music` on `bank` counts as played to its end.
    pub fn pending_played_out(&mut self, bank: i32, music: u32) {
        if let Some(pending) = &mut self.state.pending
            && pending.bank == bank
            && pending.music == music
            && music != 0
        {
            pending.played_out = true;
        }
    }
    fn set_pending(
        &mut self,
        pending: BgmPending,
        origin: BgmOrigin,
    ) -> Result<(), BgmUnsupported> {
        // The game repeatedly writes the one pending record before phase 6 can
        // accept it. Volume/fade/flag2 updates do not replace its source bytes.
        // Recreating this token on each equivalent Play loses the actual
        // preparation callback before Sound can use it, so the music never starts.
        let same_source = self.state.pending.is_some_and(|current| {
            current.bank == pending.bank
                && current.music == pending.music
                && current.flags & 1 == pending.flags & 1
        });
        if !same_source {
            self.discard_pending_preparation();
        }
        self.state.pending = Some(pending);
        self.state.pending_origin = origin;
        Ok(())
    }
    fn discard_pending_preparation(&mut self) {
        if let Some(token) = self.state.pending_token.take() {
            self.state.prepared.retain(|(owner, _)| *owner != token);
            // EnsurePrepared never creates an IOP owner. Completed preparation
            // is now forgotten; an outstanding exact callback remains in the
            // debt list until Prepared, not an impossible SourceRetired reply.
        }
    }
    fn stop_bank(
        &mut self,
        bank: i32,
        fade: u32,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        let bank = if bank < 0 { self.playing() } else { bank };
        let Some(index) = bank_index(bank) else {
            return Ok(BgmCommandOutcome::Ignored);
        };
        if bank == self.playing() {
            self.set_pending(
                BgmPending {
                    bank,
                    music: 0,
                    volume: 0,
                    field_08: fade,
                    field_0c: 0,
                    flags: 0,
                    played_out: false,
                },
                origin,
            )?;
        } else {
            self.state.banks[index] = BgmBank::default();
        }
        if bank == 2 {
            self.state.bank2_owns = false;
        }
        Ok(BgmCommandOutcome::Accepted)
    }
    fn volume(
        &mut self,
        bank: i32,
        volume: i32,
        time: i32,
        origin: BgmOrigin,
    ) -> Result<BgmCommandOutcome, BgmUnsupported> {
        let bank = if bank < 0 { self.playing() } else { bank };
        let Some(index) = bank_index(bank) else {
            return Ok(BgmCommandOutcome::Ignored);
        };
        let volume = volume & 0x7fff;
        if bank == self.playing() && !self.ramp().running() {
            if time == 0 {
                self.set_register(music_volume_register(volume, self.state.master), origin)?;
            } else {
                self.state.ramp = VolumeRamp {
                    elapsed: 0.0,
                    duration: time.unsigned_abs() as f32,
                    from: self.state.banks[index].volume as f32,
                    to: volume as f32,
                    from_register: false,
                }
                .into();
                self.state.ramp_origin = origin;
            }
        }
        self.state.banks[index].volume = volume;
        Ok(BgmCommandOutcome::Accepted)
    }

    pub fn run_sound(
        &mut self,
        sync_count: f32,
        boundary: BgmBoundary,
    ) -> Result<BgmControlStep, BgmUnsupported> {
        self.run_sound_inner(sync_count, boundary, None)
    }
    /// Sample the actual selected WorldClock after this Run's clock/script
    /// stages. The input is per-call; source-less calls cannot reuse it later.
    pub fn run_sound_with_clock(
        &mut self,
        sync_count: f32,
        boundary: BgmBoundary,
        selected_clock_word: u32,
    ) -> Result<BgmControlStep, BgmUnsupported> {
        self.run_sound_inner(sync_count, boundary, Some(selected_clock_word))
    }
    fn run_sound_inner(
        &mut self,
        sync_count: f32,
        boundary: BgmBoundary,
        selected_clock_word: Option<u32>,
    ) -> Result<BgmControlStep, BgmUnsupported> {
        if !sync_count.is_finite() || sync_count < 0.0 {
            return Err(unsupported("music Sync count is invalid"));
        }
        let mut candidate = self.clone();
        candidate.state.last_boundary = boundary;
        candidate.ramp_step(sync_count)?;
        candidate.run_phase(selected_clock_word)?;
        if let Some(sound) = candidate.state.sound.as_mut() {
            let commands = sound.sync_bank_load(&mut candidate.state.manager.task);
            let origin = BgmOrigin {
                session: 1,
                tick: boundary.ee_tick,
                order: u32::MAX,
                serial: 0,
            };
            for command in commands {
                candidate.command(origin, BgmSourceCommand::Sound(command))?;
            }
        }
        if let Some(sound) = candidate.state.sound.as_mut() {
            let commands = sound
                .run_room(
                    &mut candidate.state.manager.task,
                    candidate.state.manager.busy,
                    candidate.state.manager.disabled,
                    boundary.ee_tick,
                )
                .map_err(|error| unsupported(error.to_string()))?;
            let origin = BgmOrigin {
                session: 1,
                tick: boundary.ee_tick,
                order: u32::MAX,
                serial: 0,
            };
            for command in commands {
                candidate.command(origin, BgmSourceCommand::Sound(command))?;
            }
        }
        *self = candidate;
        Ok(self.take_step())
    }
    fn ramp_step(&mut self, sync_count: f32) -> Result<(), BgmUnsupported> {
        let mut ramp = self.ramp();
        if !ramp.running() {
            return Ok(());
        }
        // Keep the existing ramp arithmetic; the endpoint at the
        // old elapsed value is emitted before its negative retirement marker.
        let value = if ramp.duration == 0.0 {
            ramp.to
        } else {
            ramp.from + ramp.elapsed * (ramp.to - ramp.from) / ramp.duration
        };
        if !value.is_finite() {
            return Err(unsupported("music ramp arithmetic is not finite"));
        }
        if ramp.elapsed == ramp.duration {
            ramp.elapsed = -1.0;
        } else {
            let next = ramp.elapsed + sync_count;
            ramp.elapsed = if next > ramp.duration {
                ramp.duration
            } else {
                next
            };
        }
        self.state.ramp = ramp.into();
        self.set_register(
            music_volume_register(value as i32, self.state.master),
            self.state.ramp_origin,
        )
    }
    fn run_phase(&mut self, selected_clock_word: Option<u32>) -> Result<(), BgmUnsupported> {
        match self.state.phase {
            BgmPhase::Idle => {
                if self.state.pending.is_some() {
                    self.state.phase = BgmPhase::FadeOld;
                    self.fade_old()?;
                } else if self.playing() >= 0 && !self.is_playing()? {
                    self.state.active_bank = -1;
                } else if self.playing() >= 0
                    && self
                        .bank(self.playing())
                        .is_some_and(|bank| bank.flags & 2 != 0)
                {
                    let factor =
                        music_world_clock_factor(selected_clock_word.ok_or_else(|| {
                            unsupported("music flag2 volume factor has no WorldClock value")
                        })?);
                    if factor >= 0.0 {
                        let volume = self.bank(self.playing()).unwrap().volume;
                        self.set_register(
                            music_volume_register(factor_volume(volume, factor), self.state.master),
                            self.state.pending_origin,
                        )?;
                    }
                }
            }
            BgmPhase::FadeOld => self.fade_old()?,
            BgmPhase::WaitRampAndStop => {
                if self.ramp().elapsed < 0.0 {
                    if !self.is_playing()? || self.manager_stop(-1, 0, self.state.pending_origin)? {
                        self.state.phase = BgmPhase::ReleaseOld;
                    }
                }
            }
            BgmPhase::ReleaseOld => {
                if !self.is_playing()? {
                    let bank = self.playing();
                    self.effect(
                        self.state.pending_origin,
                        bank_index(bank).and_then(|index| self.state.bank_tokens[index]),
                        BgmEffect::ReleaseBank { bank },
                    )?;
                    self.state.phase = BgmPhase::PreparePending;
                }
            }
            BgmPhase::PreparePending => {
                let pending = self
                    .state
                    .pending
                    .ok_or_else(|| unsupported("music phase4 lacks pending payload"))?;
                // A file load below zero stores 0 to the pending music and
                // falls into the music-0 path this Run.
                let load_fails = pending.flags & 1 != 0
                    && matches!(
                        on_memory_file(pending.music),
                        OnMemoryFile::LoadFails { .. }
                    );
                if pending.music == 0 || load_fails {
                    if let Some(index) = bank_index(pending.bank) {
                        if !self.state.banks[index].paused {
                            self.state.banks[index].music = 0;
                            self.state.banks[index].volume = 0;
                        }
                    }
                    self.state.pending = None;
                    self.state.pending_token = None;
                    self.state.active_bank = -1;
                    self.state.phase = BgmPhase::Idle;
                } else if pending.played_out {
                    if let Some(index) = bank_index(pending.bank) {
                        self.state.banks[index].music = pending.music;
                        self.state.banks[index].volume = pending.volume;
                        self.state.banks[index].flags = pending.flags;
                        self.state.banks[index].paused = false;
                    }
                    self.state.pending = None;
                    self.state.pending_token = None;
                    self.state.active_bank = -1;
                    self.state.phase = BgmPhase::Idle;
                } else if pending.flags & 1 != 0 {
                    // An on-memory pending replaces the bank's file object
                    // and loads the music's file id (41+music within the music
                    // list; past it, on_memory_file). For a stream the
                    // source's prepared confirmation is that load's completion.
                    self.ensure_pending()?;
                    self.state.phase = BgmPhase::AwaitFile;
                } else {
                    self.ensure_pending()?;
                    self.state.phase = BgmPhase::AdmitPending;
                }
            }
            BgmPhase::AwaitFile => {
                // Load status bit 4 admits phase 6 next Run.
                let pending = self
                    .state
                    .pending
                    .ok_or_else(|| unsupported("music phase5 lacks pending payload"))?;
                let token = self.ensure_pending()?;
                // A file that is not a stream has no source preparation: its
                // CD load completes on its own (load status bit 4 comes from
                // the storage queue, not the IOP sound driver).
                if self.state.manager.disabled
                    || pending_source(&pending)
                        .is_none_or(|source| self.state.prepared.contains(&(token, source)))
                {
                    self.state.phase = BgmPhase::AdmitPending;
                }
            }
            BgmPhase::AdmitPending => {
                let pending = self
                    .state
                    .pending
                    .ok_or_else(|| unsupported("music phase6 lacks pending payload"))?;
                let token = self.ensure_pending()?;
                let source = pending_source(&pending);
                if !self.state.manager.disabled
                    && source.is_some_and(|source| !self.state.prepared.contains(&(token, source)))
                {
                    return Ok(());
                }
                // A paused bank pops first; otherwise flag 1 plays the loaded
                // buffer instead of the stream.
                let resume = self.bank(pending.bank).is_some_and(|bank| bank.paused);
                if self.manager_play(pending, token, resume, pending.flags & 1 != 0, source)? {
                    let volume = if pending.flags & 2 != 0 {
                        let factor =
                            music_world_clock_factor(selected_clock_word.ok_or_else(|| {
                                unsupported("music flag2 volume factor has no WorldClock value")
                            })?);
                        if factor >= 0.0 {
                            factor_volume(pending.volume, factor)
                        } else {
                            pending.volume
                        }
                    } else {
                        pending.volume
                    };
                    self.set_register(
                        music_volume_register(volume, self.state.master),
                        self.state.pending_origin,
                    )?;
                    let index = bank_index(pending.bank)
                        .ok_or_else(|| unsupported("music bank is invalid"))?;
                    self.state.active_bank = pending.bank;
                    self.state.banks[index].music = pending.music;
                    self.state.banks[index].volume = pending.volume;
                    self.state.banks[index].flags = pending.flags;
                    self.state.banks[index].paused = false;
                    self.state.bank_tokens[index] = Some(token);
                    self.effect(
                        self.state.pending_origin,
                        Some(token),
                        BgmEffect::PlayAccepted {
                            bank: pending.bank,
                            music: pending.music,
                            resume,
                        },
                    )?;
                    self.state.pending = None;
                    self.state.pending_token = None;
                    self.state.phase = BgmPhase::AwaitPlayedPublication;
                }
            }
            BgmPhase::AwaitPlayedPublication => {
                if !self.is_playing()?
                    || self.state.manager.disabled
                    || (self.state.manager.selected_slot >= 0
                        && self.state.manager.published_played > 0)
                {
                    self.state.phase = BgmPhase::Idle;
                }
            }
        }
        Ok(())
    }
    fn fade_old(&mut self) -> Result<(), BgmUnsupported> {
        if self.playing() < 0 {
            self.state.phase = BgmPhase::PreparePending;
            return Ok(());
        }
        if !self.is_playing()? {
            self.state.phase = BgmPhase::ReleaseOld;
            return Ok(());
        }
        let pending = self
            .state
            .pending
            .ok_or_else(|| unsupported("music fade lacks pending payload"))?;
        let mut ramp = self.ramp();
        ramp.elapsed = 0.0;
        ramp.duration = pending.field_08 as f32;
        if pending.field_08 != 0 {
            ramp.from = self.state.register as f32;
            ramp.to = 0.0;
            ramp.from_register = true;
        }
        self.state.ramp = ramp.into();
        self.state.ramp_origin = self.state.pending_origin;
        self.state.phase = BgmPhase::WaitRampAndStop;
        Ok(())
    }
    fn ensure_pending(&mut self) -> Result<BgmToken, BgmUnsupported> {
        if let Some(token) = self.state.pending_token {
            return Ok(token);
        }
        let pending = self
            .state
            .pending
            .ok_or_else(|| unsupported("music preparation lacks pending payload"))?;
        let incarnation = self.state.next_incarnation;
        self.state.next_incarnation = incarnation
            .checked_add(1)
            .ok_or_else(|| unsupported("music token counter overflow"))?;
        let token = BgmToken {
            reset_id: self.state.reset_id,
            source_incarnation: incarnation,
            slot_incarnation: incarnation,
            request_serial: self.state.pending_origin.serial,
        };
        self.state.pending_token = Some(token);
        if !self.state.manager.disabled
            && let Some(source) = pending_source(&pending)
            && (1..=MUSIC_COUNT).contains(&source)
        {
            if self.state.preparation_callbacks.len() + self.state.retired.len() == MAX_BGM_RETIRED
            {
                return Err(unsupported("music callback capacity reached"));
            }
            let command_serial = self.command(
                self.state.pending_origin,
                BgmSourceCommand::EnsurePrepared {
                    token,
                    music: source,
                },
            )?;
            self.state
                .preparation_callbacks
                .push(BgmPreparationCallback {
                    token,
                    music: source,
                    command_serial,
                    origin: self.state.pending_origin,
                });
        }
        Ok(token)
    }
    fn selected_slot(&self) -> Option<&BgmManagerSlot> {
        usize::try_from(self.state.manager.selected_slot)
            .ok()
            .and_then(|index| self.state.manager.slots.get(index))
    }
    /// `on_memory` is the in-memory buffer play: it has no busy, music range
    /// or unanswered-play guard, queues task 8 (the in-memory play) under
    /// music word 30000, and leaves the played/query words untouched.
    fn manager_play(
        &mut self,
        pending: BgmPending,
        token: BgmToken,
        resume: bool,
        on_memory: bool,
        source: Option<u32>,
    ) -> Result<bool, BgmUnsupported> {
        if self.state.manager.disabled {
            return Ok(true);
        }
        // A pop with no pushed word returns 0.
        let saved = if resume {
            let Some(saved) = self.state.manager.retained else {
                return Ok(false);
            };
            Some(saved)
        } else {
            None
        };
        let buffer = on_memory && !resume;
        if resume {
            // A busy pop returns 0; unmatched counts run Main(0) and return
            // 0. No music range test: a pop replays the pushed word, not the
            // bank's music.
            if self.state.manager.busy {
                return Ok(false);
            }
            if self.state.manager.pending_count != self.state.manager.admitted_count {
                self.main()?;
                return Ok(false);
            }
        } else if !buffer {
            if pending.music == 0 || pending.music > MUSIC_COUNT || self.state.manager.busy {
                return Ok(false);
            }
            if self.state.manager.pending_count != self.state.manager.admitted_count {
                self.main()?;
                return Ok(false);
            }
        }
        // Both an outer replacing play and a pop synchronously clear all
        // matched EE slots before the task-busy/capacity checks. A refusal here
        // can therefore have a committed stop/compaction side effect.
        if !self.state.manager.slots.is_empty() {
            self.manager_stop(-1, 0, self.state.pending_origin)?;
        }
        if self.state.manager.task != 0 || self.state.manager.slots.len() == 3 {
            return Ok(false);
        }
        // A pop plays the pushed word whatever music the paused bank holds
        // (the sound run pops a paused bank without looking at its music; a
        // new track set on the stopped bank has already cleared its pause):
        // the music and slot words become the pushed word, task 7, fade 60,
        // and the pushed word clears. The source resumes the pushed slot's
        // producer.
        let Some(source_music) = saved.map(|saved| saved.source).or(source) else {
            // An on-memory buffer that is not a music stream (on_memory_file).
            // The in-memory play stores word 30000; what the IOP does with
            // the bytes is outside the EE code, so no producer is queued: the
            // EE sees no stream and the music does not sound (the sound run's
            // phase 7 finds nothing playing and goes idle).
            self.state.manager.music = ON_MEMORY_MUSIC_WORD;
            return Ok(true);
        };
        self.state.manager.music = if let Some(saved) = saved {
            saved.music
        } else if buffer {
            ON_MEMORY_MUSIC_WORD
        } else {
            pending.music
        };
        // The pending record's word reaches the IOP play request as the
        // sound driver's fade-in duration. Checkpoints and journals keep the
        // field's start_offset name and word.
        self.state.manager.start_offset = if resume { 60 } else { pending.field_0c };
        self.state.manager.task = if resume {
            7
        } else if buffer {
            8
        } else {
            3
        };
        self.state.manager.selected_slot = self.state.manager.slots.len() as i32;
        // The slot keeps the source music: the loaded buffer is that file.
        self.state.manager.slots.push(BgmManagerSlot {
            music: source_music,
            token,
            origin: self.state.pending_origin,
            handle: None,
            request_admitted: false,
            play_command: None,
            liveness: None,
            liveness_command: None,
            source_retired: false,
            // Every play stores the same word as the manager music word.
            word: self.state.manager.music,
        });
        self.state.manager.pending_count += 1;
        if resume {
            self.state.manager.retained = None;
        } else if !buffer {
            self.state.manager.published_played = 0;
            self.state.manager.query = None;
        }
        Ok(true)
    }
    fn is_playing(&mut self) -> Result<bool, BgmUnsupported> {
        if self.state.manager.disabled {
            return Ok(true);
        }
        if self.state.manager.pending_count == 0 {
            return Ok(false);
        }
        self.main()?;
        Ok(true) // The initial count is sampled; no recheck after Main.
    }
    fn main(&mut self) -> Result<(), BgmUnsupported> {
        // Task 3 is a stream play, 7 its pop resume and 8 the in-memory play;
        // each clears when its Play is accepted.
        if matches!(self.state.manager.task, 3 | 7 | 8) {
            let slot = self
                .selected_slot()
                .cloned()
                .ok_or_else(|| unsupported("music task has no selected slot"))?;
            if slot.request_admitted {
                self.state.manager.task = 0;
            } else if slot.play_command.is_none() {
                let resume = self.state.manager.task == 7;
                let serial = self.command(
                    slot.origin,
                    BgmSourceCommand::Play {
                        token: slot.token,
                        music: slot.music,
                        start_offset: if resume {
                            0
                        } else {
                            self.state.manager.start_offset
                        },
                        resume,
                        ramp: if resume { 60 } else { 0 },
                        on_memory: self.state.manager.task == 8,
                    },
                )?;
                let index = self.state.manager.selected_slot as usize;
                self.state.manager.slots[index].play_command = Some(serial);
            }
            return Ok(()); // Task dispatch exits before the query tail.
        } else if matches!(self.state.manager.task, 4 | 9) && self.state.sound.is_some() {
            return Ok(());
        } else if self.state.manager.task != 0 {
            return Err(unsupported("music manager task unsupported"));
        }
        let Some(slot) = self.selected_slot().cloned() else {
            return Ok(());
        };
        // Matched counts gate selected-stream housekeeping, not Main's global
        // played-time query tail. A queued play can query counter 0.
        if self.state.manager.pending_count == self.state.manager.admitted_count {
            match slot.liveness {
                Some(false) => {
                    self.clear_slot(self.state.manager.selected_slot as usize)?;
                    return Ok(());
                }
                None => {
                    if slot.liveness_command.is_none() {
                        let serial = self.command(
                            slot.origin,
                            BgmSourceCommand::RequestLiveness {
                                token: slot.token,
                                handle: slot.handle.unwrap_or(0),
                            },
                        )?;
                        self.state.manager.slots[self.state.manager.selected_slot as usize]
                            .liveness_command = Some(serial);
                    }
                }
                Some(true) => {}
            }
        }
        if let Some(query) = self.state.manager.query.as_ref() {
            if query.completed {
                query
                    .sampled
                    .ok_or_else(|| unsupported("music query completed without sample"))?;
                self.state.manager.published_played = self.state.manager.returned_played;
                self.state.manager.query = None;
            }
        } else {
            let serial = self.command(
                slot.origin,
                BgmSourceCommand::QueryPlayed {
                    token: slot.token,
                    handle: slot.handle.unwrap_or(0),
                },
            )?;
            self.state.manager.query = Some(BgmPlayedQuery {
                token: slot.token,
                command_serial: serial,
                admitted: false,
                sampled: None,
                completed: false,
            });
        }
        Ok(())
    }
    fn manager_stop(
        &mut self,
        selector: i32,
        fade: u16,
        origin: BgmOrigin,
    ) -> Result<bool, BgmUnsupported> {
        if self.state.manager.disabled {
            return Ok(true);
        }
        if self.state.manager.pending_count == 0 {
            return Ok(false);
        }
        if self.state.manager.pending_count != self.state.manager.admitted_count {
            self.main()?;
            return Ok(false);
        }
        if selector != -1 {
            // The first slot whose music word equals the selector is stopped
            // alone and the call returns 1; no match returns 0. No shipped
            // caller reaches it: the sound run and the sound reset both pass
            // -1.
            let Some(index) = self
                .state
                .manager
                .slots
                .iter()
                .position(|slot| slot.word == selector as u32)
            else {
                return Ok(false);
            };
            let slot = self.state.manager.slots[index].clone();
            self.command(
                origin,
                BgmSourceCommand::Stop {
                    token: slot.token,
                    handle: slot.handle.unwrap_or(0),
                    fade,
                },
            )?;
            self.clear_slot(index)?;
            self.effect(origin, None, BgmEffect::StopAccepted { selector, fade })?;
            return Ok(true);
        }
        while let Some(slot) = self.state.manager.slots.first().cloned() {
            self.command(
                origin,
                BgmSourceCommand::Stop {
                    token: slot.token,
                    handle: slot.handle.unwrap_or(0),
                    fade,
                },
            )?;
            self.clear_slot(0)?;
        }
        self.effect(origin, None, BgmEffect::StopAccepted { selector, fade })?;
        Ok(true)
    }
    fn clear_slot(&mut self, index: usize) -> Result<(), BgmUnsupported> {
        let slot = self.state.manager.slots.remove(index);
        if !slot.source_retired {
            self.retire_token(slot.token)?;
        }
        self.state.manager.pending_count -= 1;
        if slot.handle.is_some() {
            self.state.manager.admitted_count -= 1;
        }
        if self.state.manager.selected_slot >= index as i32 {
            self.state.manager.selected_slot -= 1;
        }
        Ok(())
    }
    fn retire_token(&mut self, token: BgmToken) -> Result<(), BgmUnsupported> {
        if !self.state.retired.contains(&token) {
            if self.state.retired.len() + self.state.preparation_callbacks.len() == MAX_BGM_RETIRED
            {
                return Err(unsupported("music stop callback capacity reached"));
            }
            self.state.retired.push(token);
        }
        Ok(())
    }
    fn serial(&mut self) -> Result<u64, BgmUnsupported> {
        let serial = self.state.next_serial;
        self.state.next_serial = serial
            .checked_add(1)
            .ok_or_else(|| unsupported("music operation serial overflow"))?;
        Ok(serial)
    }
    fn command(
        &mut self,
        origin: BgmOrigin,
        command: BgmSourceCommand,
    ) -> Result<u64, BgmUnsupported> {
        self.command_at_boundary(origin, command, self.state.last_boundary)
    }
    fn command_at_boundary(
        &mut self,
        origin: BgmOrigin,
        command: BgmSourceCommand,
        boundary: BgmBoundary,
    ) -> Result<u64, BgmUnsupported> {
        if self.state.commands.len() == MAX_BGM_COMMANDS {
            return Err(unsupported("music command capacity reached"));
        }
        let serial = self.serial()?;
        self.state.commands.push(StampedBgmSourceCommand {
            serial,
            origin,
            boundary,
            command,
        });
        Ok(serial)
    }
    fn effect(
        &mut self,
        origin: BgmOrigin,
        token: Option<BgmToken>,
        effect: BgmEffect,
    ) -> Result<(), BgmUnsupported> {
        if self.state.effects.len() == MAX_BGM_EFFECTS {
            return Err(unsupported("music effect capacity reached"));
        }
        let effect_serial = self.serial()?;
        self.state.effects.push(StampedBgmEffect {
            effect_serial,
            origin,
            boundary: self.state.last_boundary,
            token,
            effect,
        });
        Ok(())
    }
    fn set_register(&mut self, register: i32, origin: BgmOrigin) -> Result<(), BgmUnsupported> {
        self.state.register = register;
        self.command(origin, BgmSourceCommand::SetRegister { register })?;
        self.effect(origin, None, BgmEffect::Register { register })
    }
    pub fn reset(&mut self, origin: BgmOrigin) -> Result<BgmControlStep, BgmUnsupported> {
        let mut candidate = self.clone();
        candidate.state.last_boundary = candidate.state.last_boundary.with_ee_tick(origin.tick);
        candidate.state.last_boundary.kind = BgmBoundaryKind::Command;
        // The sound reset ignores the stop's result. With a queued play the
        // IOP has not answered yet (unmatched counts) the stop only runs Main(0) and
        // returns 0: the slot survives and the reset goes on. The next
        // replacing play or pop stops it (manager_play).
        candidate.manager_stop(-1, 0, origin)?;
        let previous_reset = candidate.state.reset_id;
        candidate.state.reset_id = previous_reset
            .checked_add(1)
            .ok_or_else(|| unsupported("music reset counter overflow"))?;
        candidate.discard_pending_preparation();
        for bank in 0..3 {
            candidate.effect(
                origin,
                candidate.state.bank_tokens[bank],
                BgmEffect::ReleaseBank { bank: bank as i32 },
            )?;
        }
        candidate.state.banks = [BgmBank::default(); 3];
        candidate.state.bank_tokens = [None; 3];
        candidate.state.pending = None;
        candidate.state.active_bank = -1;
        candidate.state.phase = BgmPhase::Idle;
        candidate.state.bank2_owns = false;
        if let Some(sound) = &mut candidate.state.sound {
            sound.reset_radi_sound();
        }
        let mut ramp = candidate.ramp();
        ramp.elapsed = -1.0;
        candidate.state.ramp = ramp.into();
        candidate.effect(origin, None, BgmEffect::Reset { previous_reset })?;
        *self = candidate;
        Ok(self.take_step())
    }
}

fn bank_index(bank: i32) -> Option<usize> {
    usize::try_from(bank).ok().filter(|index| *index < 3)
}

impl BgmController {
    pub fn observe(&mut self, receipts: &[BgmReceipt]) -> Result<(), BgmReceiptError> {
        self.observe_with_scope(receipts, None)
    }
    /// Read sound confirmations for this Run's frame, which the service has finished.
    /// The confirmations keep their origin; only commands newly emitted by an EE
    /// callback (such as a pending Stop after Play) belong to this frame.
    pub(crate) fn observe_in_run(
        &mut self,
        receipts: &[BgmReceipt],
        consumer: BgmBoundary,
    ) -> Result<(), BgmReceiptError> {
        if consumer.kind != BgmBoundaryKind::Sound
            || consumer.ee_tick < self.state.last_boundary.ee_tick
            || consumer.iop_frame < self.state.last_boundary.iop_frame
            || consumer.service_serial < self.state.last_boundary.service_serial
        {
            return Err(receipt_error("music confirmations read from a stale frame"));
        }
        self.observe_with_scope(receipts, Some(consumer))
    }
    fn observe_with_scope(
        &mut self,
        receipts: &[BgmReceipt],
        consumer: Option<BgmBoundary>,
    ) -> Result<(), BgmReceiptError> {
        if receipts.len() > 128 {
            return Err(receipt_error("music confirmation batch too large"));
        }
        let mut candidate = self.clone();
        for receipt in receipts {
            if let Some(consumer) = consumer
                && (receipt.boundary.ee_tick > consumer.ee_tick
                    || receipt.boundary.iop_frame > consumer.iop_frame
                    || receipt.boundary.service_serial > consumer.service_serial
                    || receipt.boundary.iop_frame < candidate.state.last_boundary.iop_frame)
            {
                return Err(receipt_error(
                    "music confirmation outside the current frame",
                ));
            }
            candidate.observe_one(receipt, consumer)?;
        }
        // Do not move the EE cursor before consuming the batch: several held
        // callbacks can share the earlier EE tick and ordered source credits.
        if let Some(consumer) = consumer {
            candidate.state.last_boundary = consumer;
        }
        candidate.state.validate()?;
        *self = candidate;
        Ok(())
    }
    fn observe_one(
        &mut self,
        receipt: &BgmReceipt,
        consumer: Option<BgmBoundary>,
    ) -> Result<(), BgmReceiptError> {
        if receipt.serial <= self.state.last_receipt {
            return Err(receipt_error(
                "music confirmation duplicate or out of order",
            ));
        }
        if let BgmReceiptKind::Sound(sound_receipt) = &receipt.kind {
            if receipt.boundary.ee_tick < self.state.last_boundary.ee_tick
                || receipt.boundary.service_serial < self.state.last_boundary.service_serial
                || (receipt.command_serial.is_none()
                    && !matches!(
                        sound_receipt,
                        crate::native_sound::NativeSoundReceipt::Unsupported { .. }
                    ))
            {
                return Err(receipt_error("sound callback stale or without command"));
            }
            let sound = self
                .state
                .sound
                .as_mut()
                .ok_or_else(|| receipt_error("sound callback: no sound state"))?;
            let commands = sound
                .observe(sound_receipt)
                .map_err(|error| receipt_error(error.to_string()))?;
            self.state.last_boundary = receipt.boundary;
            self.state.last_receipt = receipt.serial;
            let boundary = match consumer {
                Some(consumer) => BgmBoundary {
                    kind: BgmBoundaryKind::Command,
                    ..consumer
                },
                None => receipt.boundary,
            };
            let origin = BgmOrigin {
                session: 1,
                tick: boundary.ee_tick,
                order: u32::MAX,
                serial: 0,
            };
            for command in commands {
                self.command_at_boundary(origin, BgmSourceCommand::Sound(command), boundary)
                    .map_err(|error| receipt_error(error.to_string()))?;
            }
            return Ok(());
        }
        let slot_index = self
            .state
            .manager
            .slots
            .iter()
            .position(|slot| slot.token == receipt.token);
        let known = slot_index.is_some()
            || self.state.pending_token == Some(receipt.token)
            || self.state.bank_tokens.contains(&Some(receipt.token))
            || self.state.retired.contains(&receipt.token)
            || self
                .state
                .preparation_callbacks
                .iter()
                .any(|request| request.token == receipt.token)
            || self
                .state
                .manager
                .retained
                .is_some_and(|saved| saved.token == receipt.token)
            || self
                .state
                .manager
                .query
                .as_ref()
                .is_some_and(|query| query.token == receipt.token);
        if !known {
            return Err(receipt_error("music confirmation token unknown"));
        }
        if receipt.boundary.ee_tick < self.state.last_boundary.ee_tick
            || receipt.boundary.service_serial < self.state.last_boundary.service_serial
        {
            return Err(receipt_error(
                "music confirmation older than controller state",
            ));
        }
        if self
            .state
            .preparation_callbacks
            .iter()
            .any(|request| request.token == receipt.token)
            && !matches!(&receipt.kind, BgmReceiptKind::Prepared { .. })
        {
            return Err(receipt_error(
                "music preparation got unexpected source callback",
            ));
        }
        match &receipt.kind {
            BgmReceiptKind::Sound(_) => unreachable!("sound callback handled above"),
            BgmReceiptKind::Prepared { music } => {
                let index = self
                    .state
                    .preparation_callbacks
                    .iter()
                    .position(|request| request.token == receipt.token)
                    .ok_or_else(|| {
                        receipt_error("music preparation completion has no matching request")
                    })?;
                let request = &self.state.preparation_callbacks[index];
                if request.music != *music || receipt.command_serial != Some(request.command_serial)
                {
                    return Err(receipt_error(
                        "music preparation completion differs from request",
                    ));
                }
                let expected = self
                    .state
                    .pending
                    .filter(|_| self.state.pending_token == Some(receipt.token))
                    .and_then(|pending| pending_source(&pending))
                    .or_else(|| slot_index.map(|index| self.state.manager.slots[index].music));
                if let Some(expected) = expected {
                    if expected != *music || *music == 0 || *music > MUSIC_COUNT {
                        return Err(receipt_error("prepared music differs from requested music"));
                    }
                    if !self.state.prepared.contains(&(receipt.token, *music)) {
                        self.state.prepared.retain(|(token, _)| {
                            self.state.bank_tokens.contains(&Some(*token))
                                || self
                                    .state
                                    .manager
                                    .slots
                                    .iter()
                                    .any(|slot| slot.token == *token)
                        });
                        if self.state.prepared.len() == 3 {
                            return Err(receipt_error("prepared music capacity reached"));
                        }
                        self.state.prepared.push((receipt.token, *music));
                    }
                } // A displaced preparation cannot qualify its replacement.
                self.state.preparation_callbacks.remove(index);
            }
            BgmReceiptKind::RequestAdmission { accepted } => {
                let serial = receipt
                    .command_serial
                    .ok_or_else(|| receipt_error("music request reply lacks command serial"))?;
                if let Some(index) = slot_index
                    .filter(|index| self.state.manager.slots[*index].play_command == Some(serial))
                {
                    let slot = &mut self.state.manager.slots[index];
                    if slot.request_admitted {
                        return Err(receipt_error("music play acceptance already seen"));
                    }
                    slot.request_admitted = *accepted;
                    if *accepted {
                        self.state.manager.task = 0;
                    } else {
                        slot.play_command = None;
                    }
                } else if self.state.manager.query.as_ref().is_some_and(|query| {
                    query.command_serial == serial && query.token == receipt.token
                }) {
                    let query = self.state.manager.query.as_mut().unwrap();
                    if query.admitted {
                        return Err(receipt_error("music query acceptance already seen"));
                    }
                    if *accepted {
                        query.admitted = true;
                    } else {
                        self.state.manager.query = None;
                    }
                } // Stop/Push attempts cannot undo an accepted EE buffer clear.
            }
            BgmReceiptKind::PlayReply { handle } => {
                let Some(index) = slot_index else {
                    self.state.last_receipt = receipt.serial;
                    return Ok(());
                };
                let slot = &mut self.state.manager.slots[index];
                if receipt.command_serial != slot.play_command
                    || !slot.request_admitted
                    || slot.handle.is_some()
                {
                    return Err(receipt_error(
                        "music play callback matches no accepted request",
                    ));
                }
                slot.handle = Some(*handle);
                self.state.manager.last_handle = *handle;
                self.state.manager.admitted_count += 1;
                // `admitted_count` counts the IOP's play replies, even a
                // nonpositive one. Whether the music plays still needs its own reply.
            }
            BgmReceiptKind::Liveness { playing } => {
                if let Some(index) = slot_index {
                    let slot = &mut self.state.manager.slots[index];
                    if receipt.command_serial.is_some()
                        && receipt.command_serial != slot.liveness_command
                    {
                        return Err(receipt_error(
                            "music liveness reply has no matching request",
                        ));
                    }
                    slot.liveness = Some(*playing);
                    slot.liveness_command = None;
                }
            }
            BgmReceiptKind::QuerySample { value } => {
                let serial = receipt
                    .command_serial
                    .ok_or_else(|| receipt_error("music query sample has no request serial"))?;
                self.state.manager.returned_played = *value;
                if let Some(query) =
                    self.state.manager.query.as_mut().filter(|query| {
                        query.token == receipt.token && query.command_serial == serial
                    })
                {
                    if !query.admitted || query.sampled.is_some() {
                        return Err(receipt_error(
                            "music query sample without fresh accepted request",
                        ));
                    }
                    query.sampled = Some(*value);
                } else if !self.state.retired.contains(&receipt.token) {
                    return Err(receipt_error("music query sample has no matching request"));
                }
            }
            BgmReceiptKind::QueryComplete => {
                let serial = receipt
                    .command_serial
                    .ok_or_else(|| receipt_error("music query completion has no request serial"))?;
                if let Some(query) =
                    self.state.manager.query.as_mut().filter(|query| {
                        query.token == receipt.token && query.command_serial == serial
                    })
                {
                    if !query.admitted || query.sampled.is_none() || query.completed {
                        return Err(receipt_error(
                            "music query completion before sample or duplicated",
                        ));
                    }
                    query.completed = true;
                } else if !self.state.retired.contains(&receipt.token) {
                    return Err(receipt_error(
                        "music query completion has no matching request",
                    ));
                }
            }
            BgmReceiptKind::SourceRetired => {
                if self
                    .state
                    .preparation_callbacks
                    .iter()
                    .any(|request| request.token == receipt.token)
                {
                    return Err(receipt_error("music source stopped during preparation"));
                }
                if let Some(index) = slot_index {
                    // The IOP reports the stream stopped, but the EE buffer clear
                    // still belongs to a subsequent Main. Remember retirement
                    // across that cut.
                    self.state.manager.slots[index].liveness = Some(false);
                    self.state.manager.slots[index].source_retired = true;
                }
                self.state.retired.retain(|token| *token != receipt.token);
                self.state
                    .prepared
                    .retain(|(token, _)| *token != receipt.token);
            }
            BgmReceiptKind::Unsupported { reason } => {
                return Err(receipt_error(format!("music source: {reason}")));
            }
        }
        self.state.last_receipt = receipt.serial;
        Ok(())
    }
}

impl BgmControlSnapshot {
    pub fn bank(&self, bank: i32) -> Option<&BgmBank> {
        bank_index(bank).map(|index| &self.banks[index])
    }
    pub fn playing(&self) -> i32 {
        self.active_bank
    }
    pub fn active_bank(&self) -> i32 {
        self.active_bank
    }
    pub fn current_music(&self) -> Option<u32> {
        self.bank(self.active_bank)
            .map(|bank| bank.music)
            .filter(|music| *music != 0)
    }
    pub fn register(&self) -> i32 {
        self.register
    }
    pub fn retained_bytes(&self) -> usize {
        mem::size_of::<Self>()
            + self.manager.slots.capacity() * mem::size_of::<BgmManagerSlot>()
            + self.prepared.capacity() * mem::size_of::<(BgmToken, u32)>()
            + self.preparation_callbacks.capacity() * mem::size_of::<BgmPreparationCallback>()
            + self.retired.capacity() * mem::size_of::<BgmToken>()
            + self.commands.capacity() * mem::size_of::<StampedBgmSourceCommand>()
            + self.effects.capacity() * mem::size_of::<StampedBgmEffect>()
            + self.sound.as_ref().map_or(0, |sound| {
                sound
                    .retained_bytes()
                    .saturating_sub(mem::size_of_val(sound))
            })
            + self
                .commands
                .iter()
                .map(|command| match &command.command {
                    BgmSourceCommand::Sound(sound) => sound.retained_bytes(),
                    _ => 0,
                })
                .sum::<usize>()
    }
    pub fn validate(&self) -> Result<(), BgmReceiptError> {
        if self.profile.version != 1
            || self.profile.ring_bytes != 0x18000
            || self.profile.prepared_capacity != 3
            || self.profile.manager_disabled != self.manager.disabled
        {
            return Err(receipt_error("music snapshot profile is invalid"));
        }
        if !(-1..3).contains(&self.active_bank)
            || self
                .pending
                .is_some_and(|pending| bank_index(pending.bank).is_none())
        {
            return Err(receipt_error("music snapshot bank is invalid"));
        }
        if matches!(
            self.phase,
            BgmPhase::FadeOld
                | BgmPhase::WaitRampAndStop
                | BgmPhase::ReleaseOld
                | BgmPhase::PreparePending
                | BgmPhase::AwaitFile
                | BgmPhase::AdmitPending
        ) && self.pending.is_none()
        {
            return Err(receipt_error(
                "music snapshot transition lacks pending payload",
            ));
        }
        let ramp: VolumeRamp = self.ramp.into();
        if ![ramp.elapsed, ramp.duration, ramp.from, ramp.to]
            .iter()
            .all(|value| value.is_finite())
            || ramp.duration < 0.0
            || !(0..=0x7fff).contains(&self.register)
        {
            return Err(receipt_error("music snapshot ramp/register is invalid"));
        }
        if self.manager.slots.len() > 3
            || self.manager.pending_count as usize != self.manager.slots.len()
            || self.manager.admitted_count as usize
                != self
                    .manager
                    .slots
                    .iter()
                    .filter(|slot| slot.handle.is_some())
                    .count()
            || (self.manager.slots.is_empty() && self.manager.selected_slot != -1)
            || (!self.manager.slots.is_empty()
                && !(0..self.manager.slots.len() as i32).contains(&self.manager.selected_slot))
            || !(matches!(self.manager.task, 0 | 3 | 7 | 8)
                || matches!(self.manager.task, 4 | 9) && self.sound.is_some())
        {
            return Err(receipt_error(
                "music snapshot manager slots/counts/task are invalid",
            ));
        }
        if self.prepared.len() > 3
            || self.retired.len() + self.preparation_callbacks.len() > MAX_BGM_RETIRED
            || self.commands.len() > MAX_BGM_COMMANDS
            || self.effects.len() > MAX_BGM_EFFECTS
        {
            return Err(receipt_error("music snapshot capacity is invalid"));
        }
        if self.reset_id == 0 || self.next_serial == 0 || self.next_incarnation == 0 {
            return Err(receipt_error("music snapshot counters are invalid"));
        }
        if self.pending_token.is_some() && self.pending.is_none() {
            return Err(receipt_error(
                "music snapshot pending token has no selector",
            ));
        }
        for (index, request) in self.preparation_callbacks.iter().enumerate() {
            if self.manager.disabled
                || !(1..=MUSIC_COUNT).contains(&request.music)
                || request.command_serial == 0
                || request.command_serial >= self.next_serial
                || request.origin.session == 0
                || request.origin.serial == 0
                || request.origin.tick > self.last_boundary.ee_tick
                || request.token.request_serial != request.origin.serial
                || request.token.reset_id == 0
                || request.token.reset_id > self.reset_id
                || request.token.source_incarnation == 0
                || request.token.source_incarnation >= self.next_incarnation
                || request.token.slot_incarnation != request.token.source_incarnation
                || self.retired.contains(&request.token)
                || self
                    .prepared
                    .iter()
                    .any(|(token, _)| *token == request.token)
                || self.bank_tokens.contains(&Some(request.token))
                || self
                    .manager
                    .slots
                    .iter()
                    .any(|slot| slot.token == request.token)
                || self
                    .manager
                    .retained
                    .is_some_and(|owner| owner.token == request.token)
                || self
                    .manager
                    .query
                    .as_ref()
                    .is_some_and(|query| query.token == request.token)
                || (self.pending_token == Some(request.token)
                    && self
                        .pending
                        .is_none_or(|pending| pending_source(&pending) != Some(request.music)))
                || self.preparation_callbacks[..index].iter().any(|other| {
                    other.token == request.token || other.command_serial == request.command_serial
                })
                || self.commands.iter().any(|command| {
                    command.serial == request.command_serial
                        && (command.origin != request.origin
                            || command.command
                                != (BgmSourceCommand::EnsurePrepared {
                                    token: request.token,
                                    music: request.music,
                                }))
                })
            {
                return Err(receipt_error(
                    "music snapshot preparation callbacks are invalid",
                ));
            }
        }
        for (index, slot) in self.manager.slots.iter().enumerate() {
            if slot.music == 0
                || slot.music > MUSIC_COUNT
                || slot.token.source_incarnation == 0
                || slot.token.slot_incarnation == 0
                || slot.token.reset_id == 0
                || slot.handle.is_some() && !slot.request_admitted
                || slot.request_admitted && slot.play_command.is_none()
                || slot.source_retired && slot.liveness != Some(false)
                || self.manager.slots[..index]
                    .iter()
                    .any(|other| other.token == slot.token)
            {
                return Err(receipt_error("music snapshot slot invalid"));
            }
        }
        if let Some(sound) = &self.sound {
            sound
                .validate()
                .map_err(|error| receipt_error(error.to_string()))?;
        }
        if !matches!(self.manager.task, 0 | 4 | 9) && self.manager.slots.is_empty() {
            return Err(receipt_error("music snapshot task has no slot"));
        }
        if self.manager.task == 4
            && self.sound.as_ref().is_none_or(|sound| {
                sound
                    .bank_transfer
                    .is_none_or(|transfer| !matches!(transfer.stage, 2 | 3))
            })
        {
            return Err(receipt_error("sound task4 has no ReadyData transfer"));
        }
        if let Some(query) = &self.manager.query {
            if query.command_serial == 0
                || query.command_serial >= self.next_serial
                || query.completed && (!query.admitted || query.sampled.is_none())
                || query.sampled.is_some() && !query.admitted
            {
                return Err(receipt_error("music snapshot query stages are invalid"));
            }
        }
        let mut previous = 0;
        for command in &self.commands {
            if command.serial <= previous || command.serial >= self.next_serial {
                return Err(receipt_error("music snapshot command order is invalid"));
            }
            previous = command.serial;
        }
        previous = 0;
        for effect in &self.effects {
            if effect.effect_serial <= previous || effect.effect_serial >= self.next_serial {
                return Err(receipt_error("music snapshot effect order is invalid"));
            }
            previous = effect.effect_serial;
        }
        if self.commands.iter().any(|command| {
            self.effects
                .iter()
                .any(|effect| command.serial == effect.effect_serial)
        }) {
            return Err(receipt_error(
                "music snapshot command/effect serial duplicated",
            ));
        }
        Ok(())
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(0x4247_4d43);
        word(1);
        if let Some(sound) = &self.sound {
            word(0x534E_4443);
            sound.fold_digest(word);
        }
        word(self.profile.version);
        word(u32::from(self.profile.manager_disabled));
        word(self.profile.ring_bytes);
        word(u32::from(self.profile.prepared_capacity));
        for bank in self.banks {
            for value in [
                bank.flags,
                bank.music,
                bank.volume as u32,
                bank.field_08,
                bank.field_0c,
                u32::from(bank.paused),
            ] {
                word(value);
            }
        }
        word(u32::from(self.pending.is_some()));
        if let Some(pending) = self.pending {
            for value in [
                pending.bank as u32,
                pending.music,
                pending.volume as u32,
                pending.field_08,
                pending.field_0c,
                pending.flags,
            ] {
                word(value);
            }
        }
        for value in [
            self.active_bank as u32,
            self.phase as u32,
            u32::from(self.bank2_owns),
            self.ramp.elapsed,
            self.ramp.duration,
            self.ramp.from,
            self.ramp.to,
            u32::from(self.ramp.from_register),
            self.register as u32,
            self.master as u32,
        ] {
            word(value);
        }
        fold64(self.reset_id, word);
        let manager = &self.manager;
        for value in [
            manager.slots.len() as u32,
            manager.pending_count,
            manager.admitted_count,
            manager.selected_slot as u32,
            u32::from(manager.task),
            u32::from(manager.busy),
            u32::from(manager.disabled),
            manager.music,
            manager.start_offset,
            manager.last_handle as u32,
            manager.returned_played,
            manager.published_played,
        ] {
            word(value);
        }
        for slot in &manager.slots {
            word(slot.music);
            slot.token.fold_digest(word);
            fold_origin(slot.origin, word);
            fold_option_i32(slot.handle, word);
            word(u32::from(slot.request_admitted));
            fold_option64(slot.play_command, word);
            word(u32::from(slot.liveness.is_some()));
            if let Some(playing) = slot.liveness {
                word(u32::from(playing));
            }
            fold_option64(slot.liveness_command, word);
            word(u32::from(slot.source_retired));
        }
        word(u32::from(manager.retained.is_some()));
        if let Some(saved) = manager.retained {
            word(saved.music);
            saved.token.fold_digest(word);
        }
        word(u32::from(manager.query.is_some()));
        if let Some(query) = &manager.query {
            query.token.fold_digest(word);
            fold64(query.command_serial, word);
            word(u32::from(query.admitted));
            word(u32::from(query.sampled.is_some()));
            if let Some(value) = query.sampled {
                word(value);
            }
            word(u32::from(query.completed));
        }
        for token in self.bank_tokens {
            fold_token(token, word);
        }
        fold_token(self.pending_token, word);
        fold_origin(self.pending_origin, word);
        fold_origin(self.ramp_origin, word);
        word(self.prepared.len() as u32);
        for (token, music) in &self.prepared {
            token.fold_digest(word);
            word(*music);
        }
        word(self.preparation_callbacks.len() as u32);
        for request in &self.preparation_callbacks {
            request.token.fold_digest(word);
            word(request.music);
            fold64(request.command_serial, word);
            fold_origin(request.origin, word);
        }
        word(self.retired.len() as u32);
        for token in &self.retired {
            token.fold_digest(word);
        }
        word(self.commands.len() as u32);
        for command in &self.commands {
            fold64(command.serial, word);
            fold_origin(command.origin, word);
            command.boundary.fold_digest(word);
            command.command.fold_digest(word);
        }
        word(self.effects.len() as u32);
        for effect in &self.effects {
            fold64(effect.effect_serial, word);
            fold_origin(effect.origin, word);
            effect.boundary.fold_digest(word);
            fold_token(effect.token, word);
            effect.effect.fold_digest(word);
        }
        for value in [self.next_serial, self.next_incarnation, self.last_receipt] {
            fold64(value, word);
        }
        self.last_boundary.fold_digest(word);
    }
}

impl BgmSourceCommand {
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        match self {
            Self::Sound(sound) => {
                word(7);
                sound.fold_digest(word);
            }
            Self::EnsurePrepared { token, music } => {
                word(0);
                token.fold_digest(word);
                word(*music);
            }
            Self::Play {
                token,
                music,
                start_offset,
                resume,
                ramp,
                on_memory,
            } => {
                word(1);
                token.fold_digest(word);
                word(*music);
                word(*start_offset);
                word(u32::from(*resume));
                word(u32::from(*ramp));
                word(u32::from(*on_memory));
            }
            Self::Stop {
                token,
                handle,
                fade,
            } => {
                word(2);
                token.fold_digest(word);
                word(*handle as u32);
                word(u32::from(*fade));
            }
            Self::Push { token, handle } => {
                word(3);
                token.fold_digest(word);
                word(*handle as u32);
            }
            Self::SetRegister { register } => {
                word(4);
                word(*register as u32);
            }
            Self::QueryPlayed { token, handle } => {
                word(5);
                token.fold_digest(word);
                word(*handle as u32);
            }
            Self::RequestLiveness { token, handle } => {
                word(6);
                token.fold_digest(word);
                word(*handle as u32);
            }
        }
    }
    pub fn token(&self) -> Option<BgmToken> {
        match self {
            Self::EnsurePrepared { token, .. }
            | Self::Play { token, .. }
            | Self::Stop { token, .. }
            | Self::Push { token, .. }
            | Self::QueryPlayed { token, .. }
            | Self::RequestLiveness { token, .. } => Some(*token),
            Self::SetRegister { .. } | Self::Sound(_) => None,
        }
    }
}
impl BgmEffect {
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        match self {
            Self::Register { register } => {
                word(0);
                word(*register as u32);
            }
            Self::Push { handle } => {
                word(1);
                word(*handle as u32);
            }
            Self::PlayAccepted {
                bank,
                music,
                resume,
            } => {
                word(2);
                word(*bank as u32);
                word(*music);
                word(u32::from(*resume));
            }
            Self::StopAccepted { selector, fade } => {
                word(3);
                word(*selector as u32);
                word(u32::from(*fade));
            }
            Self::ReleaseBank { bank } => {
                word(4);
                word(*bank as u32);
            }
            Self::Reset { previous_reset } => {
                word(5);
                fold64(*previous_reset, word);
            }
        }
    }
}
fn fold64(value: u64, word: &mut dyn FnMut(u32)) {
    word(value as u32);
    word((value >> 32) as u32);
}
fn fold_origin(origin: BgmOrigin, word: &mut dyn FnMut(u32)) {
    fold64(origin.session, word);
    fold64(origin.tick, word);
    word(origin.order);
    fold64(origin.serial, word);
}
fn fold_option64(value: Option<u64>, word: &mut dyn FnMut(u32)) {
    word(u32::from(value.is_some()));
    if let Some(value) = value {
        fold64(value, word);
    }
}
fn fold_option_i32(value: Option<i32>, word: &mut dyn FnMut(u32)) {
    word(u32::from(value.is_some()));
    if let Some(value) = value {
        word(value as u32);
    }
}
fn fold_token(value: Option<BgmToken>, word: &mut dyn FnMut(u32)) {
    word(u32::from(value.is_some()));
    if let Some(value) = value {
        value.fold_digest(word);
    }
}

#[cfg(test)]
#[path = "../tests/unit/bgm_control/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/bgm_control/observation_scope_tests.rs"]
mod observation_scope_tests;
