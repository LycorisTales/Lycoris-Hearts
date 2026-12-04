//! EE sound administration and the source-owned IOP sound-work boundary.
//!
//! The sound manager's sync checks sixty EE administration rows, independently
//! of the sequence driver's forty-eight sequence slots. Completion comes from
//! an admitted IOP query, never from a length estimate or an EE frame counter.
use crate::{
    bgm_service::BgmClockCredit,
    world::audio::{SeParams, SpatialVolume},
};
use lycoris_core::digest::Digest;
use std::{fmt, io, sync::Arc};

pub const SE_ADMIN_ROWS: usize = 60;
pub const SE_QUERY_ROWS: usize = 15;
pub const SOUND_BANK_LIMIT: usize = 64 * 1024 * 1024;
pub const SOUND_WORK_LIMIT: usize = 128 * 1024 * 1024;
/// Recording tracks rendered after the main one, each a complete mix with its
/// own dialogue voice bytes.
pub const RECORDING_LANES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoomParameters {
    pub mode: i16,
    pub depth: i16,
    pub delay: i16,
    pub feedback: i16,
    /// Loaded as signed halfwords (LH), then converted with CVT.S.W.
    pub distance_curve: [i16; 4],
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeSoundProfile {
    pub rooms: [RoomParameters; 8],
}

impl NativeSoundProfile {
    /// The constant driver profile (the USA and Japanese executables share
    /// the same room table). Only the built-in room table is checked.
    pub fn retail(room_table: &[u8]) -> io::Result<Self> {
        if room_table.len() != 128 {
            return Err(invalid(
                "native sound requires the qualified 128-byte room table",
            ));
        }
        let expected = [
            [5, 0x1fff, 0, 0, 1, 126, 5000, -31072],
            [1, 0x1fff, 0, 0, 1, 126, 1000, 20000],
            [2, 0x1fff, 0, 0, 1, 126, 1000, 20000],
            [3, 0x2fff, 0, 0, 1, 126, 1000, 15000],
            [4, 0x3fff, 0, 0, 1, 126, 500, 10000],
            [5, 0x2fff, 0, 0, 40, 126, 1, 20000],
            [5, 0x4fff, 0, 0, 60, 126, 1, 10000],
            [6, 0x3fff, 0, 0, 50, 126, 1, 10000],
        ];
        let mut rooms = [RoomParameters {
            mode: 0,
            depth: 0,
            delay: 0,
            feedback: 0,
            distance_curve: [0; 4],
        }; 8];
        for (index, row) in room_table.as_chunks::<16>().0.iter().enumerate() {
            let fields: [i16; 8] =
                std::array::from_fn(|i| i16::from_le_bytes([row[i * 2], row[i * 2 + 1]]));
            if fields != expected[index] {
                return Err(invalid("sound-room table differs from the built-in rows"));
            }
            rooms[index] = RoomParameters {
                mode: fields[0],
                depth: fields[1],
                delay: fields[2],
                feedback: fields[3],
                distance_curve: [fields[4], fields[5], fields[6], fields[7]],
            };
        }
        Ok(Self { rooms })
    }

    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for room in self.rooms {
            for field in [room.mode, room.depth, room.delay, room.feedback]
                .into_iter()
                .chain(room.distance_curve)
            {
                word(field as u32);
            }
        }
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NativeSoundBankAdmission {
    pub slot: i32,
    pub kind: u8,
    pub alias: u32,
    pub content_sha256: [u8; 32],
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub bytes: Arc<Vec<u8>>,
    pub vocal: Option<NativeVocalBank>,
    /// What each recording lane plays for this bank: empty `programs` is a
    /// whole spoken container replacing `bytes`, otherwise vocal programs
    /// replacing those programs in `bytes`.
    pub alternates: [Option<NativeVocalBank>; RECORDING_LANES],
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NativeVocalBank {
    pub content_sha256: [u8; 32],
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub bytes: Arc<Vec<u8>>,
    /// Empty selects a complete dialogue container; otherwise only the
    /// classified primary vocal programs replace the original bank's zones.
    #[serde_as(as = "crate::snapshot::Shared")]
    pub programs: Arc<[u16]>,
}

// Admission metadata is public and must be checked on every use. Only the
// actual SHA of one immutable allocation is reusable. A strong Arc pins both
// its identity and bytes; Arc::make_mut must detach before changing them.
// This process-local cache is not sound work and never enters a checkpoint.
const BANK_HASH_CACHE_ENTRIES: usize = 64 * (2 + RECORDING_LANES);

struct BankContentHash {
    bytes: Arc<Vec<u8>>,
    sha256: [u8; 32],
}

struct BankContentHashes {
    entries: std::collections::VecDeque<BankContentHash>,
    retained_capacity: usize,
}

impl BankContentHashes {
    fn get(&mut self, bytes: &Arc<Vec<u8>>) -> Option<[u8; 32]> {
        let index = self
            .entries
            .iter()
            .position(|entry| Arc::ptr_eq(&entry.bytes, bytes))?;
        let entry = self.entries.remove(index)?;
        let sha256 = entry.sha256;
        self.entries.push_back(entry);
        Some(sha256)
    }

    fn insert(
        &mut self,
        bytes: &Arc<Vec<u8>>,
        sha256: [u8; 32],
        entry_limit: usize,
        capacity_limit: usize,
    ) {
        // Another validating thread may have computed the same immutable
        // allocation while this thread hashed outside the cache lock.
        if self.get(bytes).is_some() || entry_limit == 0 || bytes.capacity() > capacity_limit {
            return;
        }
        while self.entries.len() >= entry_limit
            || self.retained_capacity.saturating_add(bytes.capacity()) > capacity_limit
        {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.retained_capacity -= old.bytes.capacity();
        }
        self.retained_capacity += bytes.capacity();
        self.entries.push_back(BankContentHash {
            bytes: bytes.clone(),
            sha256,
        });
    }
}

struct BankContentHashCache {
    hashes: std::sync::Mutex<BankContentHashes>,
    #[cfg(test)]
    computed: std::sync::atomic::AtomicUsize,
}

impl BankContentHashCache {
    const fn new() -> Self {
        Self {
            hashes: std::sync::Mutex::new(BankContentHashes {
                entries: std::collections::VecDeque::new(),
                retained_capacity: 0,
            }),
            #[cfg(test)]
            computed: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn hash(&self, bytes: &Arc<Vec<u8>>) -> [u8; 32] {
        if let Ok(mut hashes) = self.hashes.lock()
            && let Some(sha256) = hashes.get(bytes)
        {
            return sha256;
        }
        // A miss always reads the actual bytes, never the caller's claimed
        // identity. Keep large first-admission hashing outside the mutex.
        let sha256 = lycoris_formats::sac::work::hash(bytes);
        #[cfg(test)]
        self.computed
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut hashes) = self.hashes.lock() {
            hashes.insert(bytes, sha256, BANK_HASH_CACHE_ENTRIES, SOUND_WORK_LIMIT);
        }
        sha256
    }
}

static BANK_CONTENT_HASHES: BankContentHashCache = BankContentHashCache::new();

/// Actual content SHA for one immutable bank allocation. This does not
/// validate an admission's claimed identity, metadata, source or profile.
pub fn bank_content_sha256(bytes: &Arc<Vec<u8>>) -> [u8; 32] {
    BANK_CONTENT_HASHES.hash(bytes)
}

impl NativeSoundBankAdmission {
    /// A file source (SE banks -1/-2/-3) whose datacenter entry has no body.
    /// The sound-data lookup fails both when no slot has the alias and when
    /// the slot's size is zero, and the SE play then returns -1 before any
    /// sound-manager call: no driver RPC, no handle, nothing sounds. The
    /// admission carries that answer so the queued Play can retire silently.
    pub fn absent(slot: i32, kind: u8, alias: u32) -> Self {
        let bytes: Arc<Vec<u8>> = Arc::new(Vec::new());
        Self {
            slot,
            kind,
            alias,
            content_sha256: lycoris_formats::sac::work::hash(&bytes),
            bytes,
            vocal: None,
            alternates: Default::default(),
        }
    }

    /// The source answered "no body" (see [`Self::absent`]).
    pub fn is_absent(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn validate(&self) -> io::Result<()> {
        self.validate_with_hashes(&BANK_CONTENT_HASHES)
    }

    fn validate_with_hashes(&self, hashes: &BankContentHashCache) -> io::Result<()> {
        // Only a file source can be absent; a resident, map or keep bank
        // with no body has no bank-readiness equivalent in the game.
        let absent_outside_file = self.bytes.is_empty()
            && (!matches!(self.slot, -3..=-1)
                || self.vocal.is_some()
                || self.alternates.iter().any(Option::is_some));
        if absent_outside_file
            || self.bytes.len() > SOUND_BANK_LIMIT
            || !matches!(self.slot, -3..=9)
        {
            return Err(invalid(
                "native sound-bank admission exceeds its source domain",
            ));
        }
        if hashes.hash(&self.bytes) != self.content_sha256 {
            return Err(invalid("native sound-bank content identity mismatch"));
        }
        for vocal in self.vocal.iter().chain(self.alternates.iter().flatten()) {
            if vocal.bytes.is_empty()
                || vocal.bytes.len() > SOUND_BANK_LIMIT
                || vocal.programs.len() > 4
                || hashes.hash(&vocal.bytes) != vocal.content_sha256
            {
                return Err(invalid(
                    "native vocal substitution exceeds its source identity or bound",
                ));
            }
        }
        // Each recording lane replaces whole spoken containers (battle voice
        // kinds 0/4, file vocals 1/2, dialogue 3) or only the classified
        // vocal programs of an event bank (kind 5). Ordinary SE never moves.
        for alternate in self.alternates.iter().flatten() {
            let spoken = if alternate.programs.is_empty() {
                self.kind <= 4
            } else {
                self.kind == 5
            };
            if !spoken {
                return Err(invalid("secondary sound source selects spoken audio only"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeSePlay {
    pub bank: i32,
    pub id: u32,
    pub packed: u32,
    pub positional: bool,
    pub spatial: Option<SpatialVolume>,
    pub params: SeParams,
    /// A sound of the game world rather than of its menus and windows.
    pub in_world: bool,
    /// Play RPC word 7: bit 7 locks the spatial send, the low 7 bits are the
    /// sound driver's split.
    pub reverb: u8,
}

/// Exact immutable source for a sound-data load. Preparation alone does not
/// retire the bank-readiness queue; an admitted source credit must select it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeBankLoad {
    pub request: u64,
    pub slot: i32,
    pub kind: u8,
    pub alias: u32,
    pub content_sha256: [u8; 32],
}

impl NativeBankLoad {
    pub fn validate(self) -> io::Result<()> {
        if self.request == 0 || !(1..=8).contains(&self.slot) || self.kind > 5 {
            return Err(invalid("native bank load identity is invalid"));
        }
        Ok(())
    }
    fn fold_digest(self, word: &mut dyn FnMut(u32)) {
        fold64(self.request, word);
        word(self.slot as u32);
        word(u32::from(self.kind));
        word(self.alias);
        for bytes in self.content_sha256.as_chunks::<4>().0 {
            word(u32::from_le_bytes(*bytes));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeBankTransfer {
    pub source: NativeBankLoad,
    /// 1 waiting for manager idle; 2 queued; 3 actual source completion;
    /// 4 the manager's sync retired task 4, awaiting the sound object's
    /// count/DC publication.
    pub stage: u8,
}

/// Writes actually made to SPU2 by the sound driver and libsd, at an admitted
/// IOP wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NativeReverbWrite {
    SetEffectAttr {
        mode: u32,
        depth: [i16; 2],
        delay: u32,
        feedback: u32,
    },
    OutputLevel([i16; 2]),
    Enable(bool),
    ClearWorkArea {
        mode: u8,
    },
    ClearWorkRange {
        offset: u32,
        halfwords: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StampedNativeReverbWrite {
    pub iop_frame: u64,
    pub service_serial: u64,
    /// Exact cut within this 800-frame sound credit, including a DMA callback.
    pub sample_offset: u16,
    pub core: u8,
    pub write: NativeReverbWrite,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NativeSoundCommand {
    Play {
        admin: u64,
        request: NativeSePlay,
    },
    Stop {
        handle: i32,
        fade: u16,
    },
    Stack {
        handle: i32,
        pushed: bool,
        fade: u16,
    },
    Spatial(SpatialVolume),
    /// Source playing-state request: at most fifteen actual admitted rows.
    Query {
        request: u64,
        rows: Vec<(u64, i32)>,
    },
    SetReverb {
        request: u64,
        parameters: RoomParameters,
    },
    QueryReverb {
        request: u64,
    },
    /// Sound-driver command F000 writes the complete low byte to its
    /// speaker-mode field.
    Speaker {
        mode: u8,
    },
    LoadBank {
        request: u64,
        slot: i32,
        kind: u8,
        alias: u32,
        content_sha256: [u8; 32],
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NativeSoundReceipt {
    Play {
        admin: u64,
        handle: Option<i32>,
    },
    Query {
        request: u64,
        rows: Vec<(u64, bool)>,
    },
    SetReverb {
        request: u64,
        accepted: bool,
    },
    QueryReverb {
        request: u64,
        ready: bool,
    },
    /// Qualified body/selection completion, not an elapsed SIF DMA estimate.
    LoadBank {
        request: u64,
        slot: i32,
        kind: u8,
        alias: u32,
        content_sha256: [u8; 32],
    },
    Unsupported {
        finding: String,
        detail: String,
    },
}

/// Genuine SPU2 output from one accepted sound credit. Silence and
/// reverb tails still own all 800 hardware frames; they are not a missing DMA.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeSoundPcm {
    pub ee_tick: u64,
    pub iop_frame: u64,
    pub service_serial: u64,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub pcm: Arc<[[i16; 2]]>,
    /// Each recording lane's complete sound bus for this span.
    #[serde_as(as = "[Option<crate::snapshot::Shared>; RECORDING_LANES]")]
    pub alternate_pcm: [Option<Arc<[[i16; 2]]>>; RECORDING_LANES],
    /// The dry share of `pcm` that speech voices contributed, for the
    /// listener's Voices gain; `None` when no speech sounded. Derived from the
    /// same voices as `pcm`, so it is outside the digest and identity.
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub speech_pcm: Option<Arc<[[i16; 2]]>>,
    /// The dry share of `pcm` that world sounds contributed, for HD haptics;
    /// `None` when none sounded. Outside the digest and identity too.
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    #[serde(default)]
    pub felt_pcm: Option<Arc<[[i16; 2]]>>,
    pub sounding_se: u8,
    pub sounding_voice: u8,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub writes: Arc<[StampedNativeReverbWrite]>,
}

impl NativeSoundPcm {
    pub fn validate(&self) -> io::Result<()> {
        if self.service_serial == 0
            || self.iop_frame == 0
            || self.pcm.len() != 800
            || self.sounding_se.saturating_add(self.sounding_voice) > 48
            || self.writes.len() > 512
            || self.speech_pcm.as_ref().is_some_and(|pcm| pcm.len() != 800)
            || self.felt_pcm.as_ref().is_some_and(|pcm| pcm.len() != 800)
        {
            return Err(invalid(
                "native sound output exceeds its exact source credit",
            ));
        }
        if self
            .alternate_pcm
            .iter()
            .flatten()
            .any(|pcm| pcm.len() != 800)
        {
            return Err(invalid(
                "native alternate sound output lost its credited PCM identity",
            ));
        }
        let mut cut = 0;
        for write in self.writes.iter() {
            if write.iop_frame != self.iop_frame
                || write.service_serial != self.service_serial
                || write.core > 1
                || write.sample_offset > 800
                || write.sample_offset < cut
            {
                return Err(invalid(
                    "native reverb write is outside its ordered source credit",
                ));
            }
            cut = write.sample_offset;
        }
        Ok(())
    }
    pub fn retained_bytes(&self) -> usize {
        self.pcm.len() * 4
            + self
                .alternate_pcm
                .iter()
                .flatten()
                .map(|pcm| pcm.len() * 4)
                .sum::<usize>()
            + self.speech_pcm.as_ref().map_or(0, |pcm| pcm.len() * 4)
            + self.felt_pcm.as_ref().map_or(0, |pcm| pcm.len() * 4)
            + self.writes.len() * std::mem::size_of::<StampedNativeReverbWrite>()
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for value in [self.ee_tick, self.iop_frame, self.service_serial] {
            fold64(value, word);
        }
        crate::bgm_source::fold_pcm(&self.pcm, word);
        word(u32::from(self.sounding_se));
        // One bit per lane carrying a bus, then each bus in lane order.
        let lanes = self
            .alternate_pcm
            .iter()
            .enumerate()
            .filter(|(_, pcm)| pcm.is_some())
            .fold(0u32, |mask, (lane, _)| mask | (1 << lane));
        word(lanes);
        for pcm in self.alternate_pcm.iter().flatten() {
            crate::bgm_source::fold_pcm(pcm, word);
        }
        word(u32::from(self.sounding_voice));
        word(self.writes.len() as u32);
        for write in self.writes.iter() {
            write.fold_digest(word);
        }
    }
}

pub struct NativeSoundStep {
    pub next: Arc<dyn NativeSoundWork>,
    pub receipts: Vec<(u64, NativeSoundReceipt)>,
    pub output: NativeSoundPcm,
}

/// An explicitly repaired preparation transaction. No clock or RPC has been
/// advanced; the caller must publish the original error and this action.
pub struct NativeSoundBankRecovery {
    pub next: Arc<dyn NativeSoundWork>,
    pub action: &'static str,
}

/// Immutable checkpoint of the audio crate's sequence, sound and voice driver.
/// Advancing clones its numeric state and consumes an existing clock credit;
/// mutable provider caches and devices cannot influence this result.
/// Folded words must never change after construction: the BGM service names a
/// sealed owner by its Arc and does not re-hash it.
pub trait NativeSoundWork: fmt::Debug + Send + Sync {
    fn profile(&self) -> &NativeSoundProfile;
    fn iop_frame(&self) -> u64;
    fn bank_prepared(&self, request: NativeSePlay) -> bool;
    /// Bank-readiness commands can arrive on held credits before immutable bank
    /// preparation. Their original identity remains a joined source demand.
    fn pending_bank_load_demands(&self) -> Vec<NativeBankLoad> {
        Vec::new()
    }
    /// Retained Play RPCs whose immutable source bank has not been admitted.
    /// Preparing a bank does not advance a voice, callback, or IOP clock.
    fn pending_bank_demands(&self) -> Vec<NativeSePlay> {
        Vec::new()
    }
    fn bind_bank(
        &self,
        admission: &NativeSoundBankAdmission,
    ) -> io::Result<Arc<dyn NativeSoundWork>>;
    /// Whether [`Self::bind_bank`] would return this driver unchanged. The
    /// default never claims so.
    fn binds_unchanged(&self, _admission: &NativeSoundBankAdmission) -> bool {
        false
    }
    fn recover_bank_preparation(
        &self,
        _admission: &NativeSoundBankAdmission,
    ) -> io::Result<Option<NativeSoundBankRecovery>> {
        Ok(None)
    }
    fn advance(
        &self,
        credit: &BgmClockCredit,
        commands: &[(u64, NativeSoundCommand)],
    ) -> io::Result<NativeSoundStep>;
    fn fold_digest(&self, word: &mut dyn FnMut(u32));
    fn retained_bytes(&self) -> usize;
    fn validate(&self) -> io::Result<()>;
    /// The driver's whole state for a session snapshot. Immutable data the
    /// cold driver of the same profile already holds may be left out.
    fn snapshot(&self) -> io::Result<Vec<u8>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this native sound driver cannot be saved in a snapshot",
        ))
    }
    /// Rebuild a driver saved by [`Self::snapshot`]. Called on the loading
    /// session's cold driver, whose profile the saved one shares.
    fn restore_snapshot(&self, _bytes: &[u8]) -> io::Result<Arc<dyn NativeSoundWork>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this native sound driver cannot load a snapshot",
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SeAdminRow {
    pub admin: u64,
    pub native_index: u32,
    /// Actual physical bank byte the SE info returns, distinct from packed identity.
    pub bank: i32,
    /// Retained binding identity until the actual completion query retires this row.
    pub spatial_token: Option<u64>,
    pub packed: u32,
    pub handle: Option<i32>,
    /// Stop requested before the asynchronous Play callback.
    pub stop_pending: bool,
    pub stop_fade: u16,
    /// The administration row's push flag; Push/Pop are per started
    /// incarnation.
    pub pushed: bool,
    /// The clip is still being read; nothing has been sent to the sound
    /// driver.
    pub read: Option<FileSoundRead>,
}

/// A file sound whose clip is still being read; its Play waits for the read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileSoundRead {
    pub request: NativeSePlay,
    /// The first Sync tick at which the read has ended.
    pub ready_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SeQuery {
    pub request: u64,
    pub rows: Vec<(u64, i32)>,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeSoundControl {
    pub profile: NativeSoundProfile,
    /// The requested room: -1 idle, 0x100 accepted/waiting, otherwise the room.
    pub pending_room: i32,
    /// The manager's current room, FF when constructed.
    pub room: u8,
    pub room_stage: u8,
    pub distance_curve: [i16; 4],
    #[serde_as(as = "[_; SE_ADMIN_ROWS]")]
    pub rows: [Option<SeAdminRow>; SE_ADMIN_ROWS],
    /// The bound reverb lives outside the manager and survives hidden-source
    /// plays.
    pub bound_reverb: u8,
    /// The new-play gate suppresses only new Play, not existing voices or DSP.
    pub play_gate: u8,
    /// Selected speaker byte, mirrored into the sound driver by an ordered
    /// source command.
    pub speaker_mode: u8,
    pub allocation_cursor: u8,
    pub query_cursor: u8,
    pub next_native_index: u32,
    pub next_identity: u64,
    pub pending_query: Option<SeQuery>,
    pub reverb_request: Option<u64>,
    pub reverb_admitted: bool,
    pub reverb_reply: Option<bool>,
    pub bank_transfer: Option<NativeBankTransfer>,
}

impl NativeSoundControl {
    pub fn new(profile: NativeSoundProfile) -> Self {
        Self {
            profile,
            pending_room: -1,
            room: 0xff,
            room_stage: 0,
            // The constructed values, before a room changes these floats.
            distance_curve: [1, 126, 100, 2500],
            bound_reverb: 0,
            play_gate: 0,
            // The sound driver's init clears its state, the speaker included.
            speaker_mode: 0,
            rows: [None; SE_ADMIN_ROWS],
            allocation_cursor: 0,
            query_cursor: 0,
            next_native_index: 0,
            next_identity: 1,
            pending_query: None,
            reverb_request: None,
            reverb_admitted: false,
            reverb_reply: None,
            bank_transfer: None,
        }
    }
    pub fn request_room(&mut self, argument: u8) {
        self.pending_room = i32::from(argument & 15);
    }
    /// The sound-system reset resets the sound object's request and new-play
    /// gate. The separate sound-manager administration and current reverb
    /// operation survive, as do the source driver's voices and effect RAM.
    /// The count is cleared and the DC buffer freed before bank readiness.
    pub fn reset_radi_sound(&mut self) {
        self.pending_room = 0;
        self.play_gate = 0;
        if self
            .bank_transfer
            .is_some_and(|transfer| transfer.stage == 1)
        {
            self.bank_transfer = None;
        }
    }
    pub fn set_speaker_mode(&mut self, mode: u8) -> Vec<NativeSoundCommand> {
        if self.speaker_mode == mode {
            return Vec::new();
        }
        self.speaker_mode = mode;
        vec![NativeSoundCommand::Speaker { mode }]
    }
    pub fn stage_bank_load(&mut self, source: NativeBankLoad) -> io::Result<bool> {
        source.validate()?;
        if let Some(transfer) = self.bank_transfer {
            return Ok(transfer.source == source);
        }
        self.bank_transfer = Some(NativeBankTransfer { source, stage: 1 });
        Ok(true)
    }
    /// Task 4 clears only after the exact bank-readiness source retires.
    /// The portable source service supplies that completion at a credited
    /// binding boundary; this does not claim physical SIF transfer timing.
    pub fn sync_bank_load(&mut self, manager_task: &mut u8) -> Vec<NativeSoundCommand> {
        let Some(transfer) = self.bank_transfer.as_mut() else {
            return Vec::new();
        };
        if transfer.stage == 1 && *manager_task == 0 {
            *manager_task = 4;
            transfer.stage = 2;
            let source = transfer.source;
            return vec![NativeSoundCommand::LoadBank {
                request: source.request,
                slot: source.slot,
                kind: source.kind,
                alias: source.alias,
                content_sha256: source.content_sha256,
            }];
        }
        if transfer.stage == 3 && *manager_task == 4 {
            *manager_task = 0;
            // The run publishes count/DC before room admission. Keep that
            // completion even if the following room set starts task 9.
            transfer.stage = 4;
        }
        Vec::new()
    }
    pub fn take_completed_bank_load(&mut self) -> Option<NativeBankLoad> {
        let transfer = self.bank_transfer?;
        if transfer.stage != 4 {
            return None;
        }
        self.bank_transfer = None;
        Some(transfer.source)
    }
    fn identity(&mut self) -> io::Result<u64> {
        let value = self.next_identity;
        self.next_identity = value
            .checked_add(1)
            .ok_or_else(|| invalid("native sound identity overflow"))?;
        Ok(value)
    }
    /// `tick` is the request's Run; a file sound (bank below 0) with
    /// `file_read_runs` set is read for that many Runs before its Play.
    pub fn play(
        &mut self,
        request: NativeSePlay,
        manager_task: u8,
        disabled: bool,
        tick: u64,
        file_read_runs: u64,
    ) -> io::Result<(bool, Vec<NativeSoundCommand>)> {
        if disabled {
            return Ok((true, Vec::new()));
        }
        if manager_task == 9 || self.play_gate == 1 {
            return Ok((false, Vec::new()));
        }
        let mut selected = None;
        for _ in 0..SE_ADMIN_ROWS {
            let index = usize::from(self.allocation_cursor);
            self.allocation_cursor = ((index + 1) % SE_ADMIN_ROWS) as u8;
            if self.rows[index].is_none() {
                selected = Some(index);
                break;
            }
        }
        let Some(index) = selected else {
            return Ok((false, Vec::new()));
        };
        while self
            .rows
            .iter()
            .flatten()
            .any(|row| row.native_index == self.next_native_index)
        {
            self.next_native_index = self.next_native_index.wrapping_add(1) & 0x7fff_ffff;
        }
        let admin = self.identity()?;
        // A file sound takes its row now and is read from disc before its
        // Play is sent.
        let read = (request.bank < 0 && file_read_runs > 0).then(|| FileSoundRead {
            request,
            ready_tick: tick.saturating_add(file_read_runs),
        });
        self.rows[index] = Some(SeAdminRow {
            admin,
            native_index: self.next_native_index,
            bank: request.bank,
            spatial_token: request.spatial.map(|volume| volume.token),
            packed: request.packed | 0x8000_0000,
            handle: None,
            stop_pending: false,
            stop_fade: 0,
            pushed: false,
            read,
        });
        self.next_native_index = self.next_native_index.wrapping_add(1) & 0x7fff_ffff;
        if read.is_some() {
            return Ok((true, Vec::new()));
        }
        Ok((true, vec![NativeSoundCommand::Play { admin, request }]))
    }
    /// Sends the Play of every file sound whose read has ended, in row
    /// order. A row stopped during its read is freed without sounding.
    fn finish_file_reads(&mut self, tick: u64) -> Vec<NativeSoundCommand> {
        let mut commands = Vec::new();
        for slot in &mut self.rows {
            let Some(row) = *slot else {
                continue;
            };
            let Some(read) = row.read.filter(|read| tick >= read.ready_tick) else {
                continue;
            };
            if row.stop_pending {
                *slot = None;
            } else {
                *slot = Some(SeAdminRow { read: None, ..row });
                commands.push(NativeSoundCommand::Play {
                    admin: row.admin,
                    request: read.request,
                });
            }
        }
        commands
    }
    /// A row still being read, or waiting for its Play callback, only
    /// records the stop.
    pub fn stop(&mut self, key: u32, mask: u32, fade: u16) -> Vec<NativeSoundCommand> {
        let mut commands = Vec::new();
        for row in self
            .rows
            .iter_mut()
            .flatten()
            .filter(|row| row.packed & mask == key)
        {
            if let Some(handle) = row.handle {
                commands.push(NativeSoundCommand::Stop { handle, fade });
            } else {
                row.stop_pending = true;
                row.stop_fade = fade;
            }
        }
        commands
    }
    /// Compares the SE info's bank byte before fading the SE out.
    pub fn stop_bank(&mut self, bank: i32, fade: u16) -> Vec<NativeSoundCommand> {
        let mut commands = Vec::new();
        for row in self
            .rows
            .iter_mut()
            .flatten()
            .filter(|row| row.bank == bank)
        {
            if let Some(handle) = row.handle {
                commands.push(NativeSoundCommand::Stop { handle, fade });
            } else {
                row.stop_pending = true;
                row.stop_fade = fade;
            }
        }
        commands
    }
    pub fn stack(&mut self, pushed: bool, fade: u16) -> Vec<NativeSoundCommand> {
        let mut commands = Vec::new();
        for row in self.rows.iter_mut().flatten() {
            if let Some(handle) = row.handle
                && row.pushed != pushed
                && (!pushed || ((row.packed >> 28) & 7) != 5)
            {
                row.pushed = pushed;
                commands.push(NativeSoundCommand::Stack {
                    handle,
                    pushed,
                    fade,
                });
            }
        }
        commands
    }
    pub fn observe(&mut self, receipt: &NativeSoundReceipt) -> io::Result<Vec<NativeSoundCommand>> {
        match receipt {
            NativeSoundReceipt::Play { admin, handle } => {
                let index = self
                    .rows
                    .iter()
                    .position(|row| row.is_some_and(|row| row.admin == *admin))
                    .ok_or_else(|| {
                        invalid("SE Play callback has no retained administration row")
                    })?;
                let row = self
                    .rows
                    .get_mut(index)
                    .and_then(Option::as_mut)
                    .ok_or_else(|| {
                        invalid("SE Play callback has no retained administration row")
                    })?;
                if row.handle.is_some() {
                    return Err(invalid("duplicate SE Play callback"));
                }
                if let Some(handle) = handle {
                    row.handle = Some(*handle);
                    if row.stop_pending {
                        let command = NativeSoundCommand::Stop {
                            handle: *handle,
                            fade: row.stop_fade,
                        };
                        // The pending Stop path retires the EE row.
                        self.rows[index] = None;
                        return Ok(vec![command]);
                    }
                } else {
                    self.rows[index] = None;
                }
            }
            NativeSoundReceipt::Query { request, rows } => {
                if self.pending_query.as_ref().is_none_or(|query| {
                    query.request != *request
                        || query.rows.len() != rows.len()
                        || query
                            .rows
                            .iter()
                            .zip(rows)
                            .any(|(expected, actual)| expected.0 != actual.0)
                }) || rows.len() > SE_QUERY_ROWS
                {
                    return Err(invalid("SE completion query has no matching bounded owner"));
                }
                for (admin, playing) in rows {
                    if !playing
                        && let Some(index) = self
                            .rows
                            .iter()
                            .position(|row| row.is_some_and(|row| row.admin == *admin))
                    {
                        self.rows[index] = None;
                    }
                }
                self.pending_query = None;
            }
            NativeSoundReceipt::SetReverb { request, accepted } => {
                if self.reverb_request != Some(*request) {
                    return Err(invalid("room admission receipt has no owner"));
                }
                self.reverb_admitted = *accepted;
                if !accepted {
                    self.room_stage = 0;
                    self.reverb_request = None;
                }
            }
            NativeSoundReceipt::QueryReverb { request, ready } => {
                if self.reverb_request != Some(*request) {
                    return Err(invalid("room completion receipt has no owner"));
                }
                self.reverb_reply = Some(*ready);
            }
            NativeSoundReceipt::LoadBank {
                request,
                slot,
                kind,
                alias,
                content_sha256,
            } => {
                let source = NativeBankLoad {
                    request: *request,
                    slot: *slot,
                    kind: *kind,
                    alias: *alias,
                    content_sha256: *content_sha256,
                };
                let transfer = self
                    .bank_transfer
                    .as_mut()
                    .ok_or_else(|| invalid("bank completion has no retained ReadyData owner"))?;
                if transfer.stage != 2 || transfer.source != source {
                    return Err(invalid(
                        "bank completion does not match its ReadyData source",
                    ));
                }
                transfer.stage = 3;
            }
            NativeSoundReceipt::Unsupported { .. } => {}
        }
        Ok(Vec::new())
    }

    /// The task9 portion of Sync, before its ordinary fifteen-row query tail
    /// and the file sounds whose read has ended.
    pub fn sync_room(
        &mut self,
        manager_task: &mut u8,
        tick: u64,
    ) -> io::Result<Vec<NativeSoundCommand>> {
        let mut commands = Vec::new();
        if *manager_task == 9 {
            match self.room_stage {
                0 if self.rows.iter().all(Option::is_none) => {
                    let parameters =
                        *self
                            .profile
                            .rooms
                            .get(usize::from(self.room))
                            .ok_or_else(|| {
                                invalid(
                                    "native room request indexes outside the eight-row room table",
                                )
                            })?;
                    let request = self.identity()?;
                    self.reverb_request = Some(request);
                    self.reverb_admitted = false;
                    self.reverb_reply = None;
                    self.distance_curve = parameters.distance_curve;
                    self.room_stage = 1;
                    commands.push(NativeSoundCommand::SetReverb {
                        request,
                        parameters,
                    });
                }
                1 if self.reverb_admitted => {
                    let request = self
                        .reverb_request
                        .ok_or_else(|| invalid("native room query has no admitted request"))?;
                    self.room_stage = 2;
                    commands.push(NativeSoundCommand::QueryReverb { request });
                }
                2 => {
                    if let Some(ready) = self.reverb_reply.take() {
                        if ready {
                            *manager_task = 0;
                        } else {
                            self.room_stage = 0;
                            self.reverb_request = None;
                        }
                    }
                }
                0 | 1 => {}
                _ => {
                    return Err(invalid(
                        "native room substate exceeds the qualified task9 domain",
                    ));
                }
            }
        }
        if self.pending_query.is_none() {
            let mut rows = Vec::new();
            // The sync loads the query cursor but never writes it. The scan
            // advances only its local register; recurring queries start at the
            // same row.
            let mut cursor = usize::from(self.query_cursor);
            for _ in 0..SE_ADMIN_ROWS {
                let index = cursor;
                cursor = (index + 1) % SE_ADMIN_ROWS;
                if let Some(row) = self.rows[index]
                    && let Some(handle) = row.handle
                {
                    rows.push((row.admin, handle));
                    if rows.len() == SE_QUERY_ROWS {
                        break;
                    }
                }
            }
            if !rows.is_empty() {
                let request = self.identity()?;
                self.pending_query = Some(SeQuery {
                    request,
                    rows: rows.clone(),
                });
                commands.push(NativeSoundCommand::Query { request, rows });
            }
        }
        // Finished reads are taken after the completion query, only while
        // the manager is idle or setting a room.
        if matches!(*manager_task, 0 | 9) {
            commands.extend(self.finish_file_reads(tick));
        }
        Ok(commands)
    }

    /// The sound object's run. The room set is attempted after the music
    /// control stage.
    pub fn run_room(
        &mut self,
        manager_task: &mut u8,
        manager_busy: bool,
        disabled: bool,
        tick: u64,
    ) -> io::Result<Vec<NativeSoundCommand>> {
        if self.pending_room < 0 {
            return self.sync_room(manager_task, tick);
        }
        if self.pending_room == 0x100 {
            let commands = self.sync_room(manager_task, tick)?;
            if *manager_task == 0 {
                self.pending_room = -1;
            }
            return Ok(commands);
        }
        if *manager_task != 0 || manager_busy {
            // The room waits, but the per-frame sync still runs while the
            // manager is idle or setting a room: it finishes a room set
            // already under way and ends reads.
            if matches!(*manager_task, 0 | 9) {
                return self.sync_room(manager_task, tick);
            }
            return Ok(Vec::new());
        }
        let room = self.pending_room as u8;
        if room != self.room && !disabled {
            self.room = room;
            self.room_stage = 0;
            self.reverb_request = None;
            self.reverb_admitted = false;
            self.reverb_reply = None;
            *manager_task = 9;
        }
        let mut commands = self.sync_room(manager_task, tick)?;
        if *manager_task == 9 {
            commands.extend(self.stop(0, 0, 0));
        }
        self.pending_room = 0x100;
        Ok(commands)
    }

    pub fn validate(&self) -> io::Result<()> {
        if let Some(transfer) = self.bank_transfer {
            transfer.source.validate()?;
            if !(1..=4).contains(&transfer.stage) {
                return Err(invalid("native bank transfer stage is invalid"));
            }
        }
        if self.next_identity == 0
            || self.room_stage > 2
            || usize::from(self.allocation_cursor) >= SE_ADMIN_ROWS
            || usize::from(self.query_cursor) >= SE_ADMIN_ROWS
            || self.next_native_index > 0x7fff_ffff
            || !matches!(self.pending_room, -1 | 0..=15 | 0x100)
            || (self.room != 0xff && self.room > 15)
        {
            return Err(invalid("native sound administration cursors are invalid"));
        }
        for (index, row) in self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| row.map(|row| (i, row)))
        {
            if row.admin == 0
                || row.admin >= self.next_identity
                || !matches!(row.bank, -3..=8)
                || row.read.is_some_and(|read| {
                    read.request.bank >= 0
                        || read.request.bank != row.bank
                        || row.handle.is_some()
                        || row.pushed
                })
                || self.rows[..index]
                    .iter()
                    .flatten()
                    .any(|prior| prior.admin == row.admin || prior.native_index == row.native_index)
            {
                return Err(invalid(
                    "native sound administration row identities are invalid",
                ));
            }
        }
        Ok(())
    }
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.pending_query.as_ref().map_or(0, |query| {
                query.rows.capacity() * std::mem::size_of::<(u64, i32)>()
            })
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        self.profile.fold_digest(word);
        for field in [
            self.pending_room as u32,
            u32::from(self.room),
            u32::from(self.room_stage),
            u32::from(self.allocation_cursor),
            u32::from(self.query_cursor),
            self.next_native_index,
        ] {
            word(field);
        }
        for field in self.distance_curve {
            word(field as u32);
        }
        word(u32::from(self.bound_reverb));
        word(u32::from(self.play_gate));
        word(u32::from(self.speaker_mode));
        fold64(self.next_identity, word);
        word(u32::from(self.pending_query.is_some()));
        if let Some(query) = &self.pending_query {
            fold64(query.request, word);
            word(query.rows.len() as u32);
            for (admin, handle) in &query.rows {
                fold64(*admin, word);
                word(*handle as u32);
            }
        }
        word(u32::from(self.reverb_request.is_some()));
        if let Some(value) = self.reverb_request {
            fold64(value, word);
        }
        word(u32::from(self.reverb_admitted));
        word(self.reverb_reply.map_or(2, u32::from));
        word(u32::from(self.bank_transfer.is_some()));
        if let Some(transfer) = self.bank_transfer {
            transfer.source.fold_digest(word);
            word(u32::from(transfer.stage));
        }
        for row in self.rows {
            word(u32::from(row.is_some()));
            if let Some(row) = row {
                fold64(row.admin, word);
                word(row.native_index);
                word(row.bank as u32);
                word(u32::from(row.spatial_token.is_some()));
                if let Some(token) = row.spatial_token {
                    fold64(token, word);
                }
                word(row.packed);
                word(u32::from(row.handle.is_some()));
                if let Some(handle) = row.handle {
                    word(handle as u32);
                }
                word(u32::from(row.stop_pending));
                word(u32::from(row.stop_fade));
                word(u32::from(row.pushed));
                word(u32::from(row.read.is_some()));
                if let Some(read) = row.read {
                    fold64(read.ready_tick, word);
                    NativeSoundCommand::Play {
                        admin: row.admin,
                        request: read.request,
                    }
                    .fold_digest(word);
                }
            }
        }
    }
}

impl StampedNativeReverbWrite {
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        fold64(self.iop_frame, word);
        fold64(self.service_serial, word);
        word(u32::from(self.sample_offset));
        word(u32::from(self.core));
        match self.write {
            NativeReverbWrite::SetEffectAttr {
                mode,
                depth,
                delay,
                feedback,
            } => {
                word(0);
                word(mode);
                word(depth[0] as u32);
                word(depth[1] as u32);
                word(delay);
                word(feedback);
            }
            NativeReverbWrite::OutputLevel(depth) => {
                word(1);
                word(depth[0] as u32);
                word(depth[1] as u32);
            }
            NativeReverbWrite::Enable(value) => {
                word(2);
                word(u32::from(value));
            }
            NativeReverbWrite::ClearWorkArea { mode } => {
                word(3);
                word(u32::from(mode));
            }
            NativeReverbWrite::ClearWorkRange { offset, halfwords } => {
                word(4);
                word(offset);
                word(halfwords);
            }
        }
    }
}
impl NativeSoundCommand {
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        match self {
            Self::Play { admin, request } => {
                word(0);
                fold64(*admin, word);
                word(request.bank as u32);
                word(request.id);
                word(request.packed);
                word(u32::from(request.positional));
                fold_spatial(request.spatial, word);
                word(request.params.p5 as u32);
                word(u32::from(request.params.p6));
                word(u32::from(request.params.p7));
                word(request.params.p8 as u32);
                word(u32::from(request.reverb));
            }
            Self::Stop { handle, fade } => {
                word(1);
                word(*handle as u32);
                word(u32::from(*fade));
            }
            Self::Stack {
                handle,
                pushed,
                fade,
            } => {
                word(2);
                word(*handle as u32);
                word(u32::from(*pushed));
                word(u32::from(*fade));
            }
            Self::Spatial(value) => {
                word(3);
                fold_spatial(Some(*value), word);
            }
            Self::Query { request, rows } => {
                word(4);
                fold64(*request, word);
                word(rows.len() as u32);
                for (admin, handle) in rows {
                    fold64(*admin, word);
                    word(*handle as u32);
                }
            }
            Self::SetReverb {
                request,
                parameters,
            } => {
                word(5);
                fold64(*request, word);
                for value in [
                    parameters.mode,
                    parameters.depth,
                    parameters.delay,
                    parameters.feedback,
                ]
                .into_iter()
                .chain(parameters.distance_curve)
                {
                    word(value as u32);
                }
            }
            Self::QueryReverb { request } => {
                word(6);
                fold64(*request, word);
            }
            Self::Speaker { mode } => {
                word(7);
                word(u32::from(*mode));
            }
            Self::LoadBank {
                request,
                slot,
                kind,
                alias,
                content_sha256,
            } => {
                word(8);
                NativeBankLoad {
                    request: *request,
                    slot: *slot,
                    kind: *kind,
                    alias: *alias,
                    content_sha256: *content_sha256,
                }
                .fold_digest(word);
            }
        }
    }
    pub fn retained_bytes(&self) -> usize {
        match self {
            Self::Query { rows, .. } => rows.capacity() * std::mem::size_of::<(u64, i32)>(),
            _ => 0,
        }
    }
}
impl NativeSoundReceipt {
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        match self {
            Self::Play { admin, handle } => {
                word(0);
                fold64(*admin, word);
                word(u32::from(handle.is_some()));
                if let Some(handle) = handle {
                    word(*handle as u32);
                }
            }
            Self::Query { request, rows } => {
                word(1);
                fold64(*request, word);
                word(rows.len() as u32);
                for (admin, playing) in rows {
                    fold64(*admin, word);
                    word(u32::from(*playing));
                }
            }
            Self::SetReverb { request, accepted } => {
                word(2);
                fold64(*request, word);
                word(u32::from(*accepted));
            }
            Self::QueryReverb { request, ready } => {
                word(3);
                fold64(*request, word);
                word(u32::from(*ready));
            }
            Self::LoadBank {
                request,
                slot,
                kind,
                alias,
                content_sha256,
            } => {
                word(5);
                NativeBankLoad {
                    request: *request,
                    slot: *slot,
                    kind: *kind,
                    alias: *alias,
                    content_sha256: *content_sha256,
                }
                .fold_digest(word);
            }
            Self::Unsupported { finding, detail } => {
                word(4);
                fold_text(finding, word);
                fold_text(detail, word);
            }
        }
    }
    pub fn retained_bytes(&self) -> usize {
        match self {
            Self::Query { rows, .. } => rows.capacity() * std::mem::size_of::<(u64, bool)>(),
            Self::Unsupported { finding, detail } => finding.capacity() + detail.capacity(),
            _ => 0,
        }
    }
}
fn fold_spatial(value: Option<SpatialVolume>, word: &mut dyn FnMut(u32)) {
    word(u32::from(value.is_some()));
    if let Some(value) = value {
        fold64(value.token, word);
        word(value.left as u32);
        word(value.right as u32);
        word(u32::from(value.reverb));
    }
}
fn fold_text(value: &str, word: &mut dyn FnMut(u32)) {
    word(value.len() as u32);
    let mut sha = Digest::new();
    sha.update(value.as_bytes());
    for part in sha.finish().as_chunks::<4>().0 {
        word(u32::from_le_bytes(*part));
    }
}
pub fn fold64(value: u64, word: &mut dyn FnMut(u32)) {
    word(value as u32);
    word((value >> 32) as u32);
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[path = "../tests/unit/native_sound/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/native_sound/admission_hash_tests.rs"]
mod admission_hash_tests;
