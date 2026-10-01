use crate::clock::{ClockError, RateRatio, tick_to_sample};
use crate::sac_decoder::{Checkpoint, Decoder};
use crate::transport::StereoFrame;
use lycoris_formats::sac::{arithmetic::Portable, decoder};
use std::io;

pub const MUSIC_COUNT: u32 = 134;

pub const MUSIC_DISK_BASE: u32 = 41;

/// The disk file one music id loads, or `None` for "no music" / out of range.
pub fn music_disk_index(music: u32) -> Option<u32> {
    (1..=MUSIC_COUNT)
        .contains(&music)
        .then_some(MUSIC_DISK_BASE + music)
}

pub const MUSIC_MASTER_VOLUME: i32 = 0x4000;

pub fn music_volume_register(volume: i32, master: i32) -> i32 {
    let x = master.wrapping_mul(volume);
    let hi = (i64::from(0x8001_0003u32 as i32) * i64::from(x)) >> 32;
    let value = ((hi + i64::from(x)) >> 14) + i64::from((x as u32) >> 31);
    if value < 0 {
        0
    } else if value >= 0x8000 {
        0x7fff
    } else {
        value as i32
    }
}

/// `Csd_ 0x4ae0`/`0x4ae8`: the second decoder control ramps 0 -> 127.
pub const PLAYBACK_RAMP_TARGET: i32 = 127;
/// `Csd_ 0x2c18`-`0x2c44`: the two controls are multiplied and divided by 128
/// toward zero into both channel headers at `+4`/`+0x804`.
pub const PLAYBACK_RAMP_DIVISOR: i32 = 128;

/// The fixed SAC mixer rate used by the shipped IOP driver.
pub const NATIVE_SAC_SAMPLE_RATE: u32 = 48_000;
/// `Csd_ 0x13A4`-`0x13AC`: the runtime's nonzero init flag selects a
/// `0x18000`-byte stereo-i16 output ring.
pub const NATIVE_SAC_OUTPUT_RING_BYTES: u64 = 0x18000;
/// `Csd_ 0x1F4C`: one mixer return contributes `0x1000` bytes.
pub const NATIVE_SAC_MIX_BLOCK_BYTES: u64 = 0x1000;
/// Stereo i16: two two-byte samples per media frame.
pub const NATIVE_SAC_STEREO_FRAME_BYTES: u64 = 4;
/// `Csd_ 0x2110`-`0x21A8`: AutoDMA first keys on after the producer reaches
/// the ring midpoint, twelve `0x1000`-byte mixer returns from empty.
pub const NATIVE_SAC_FIRST_KEY_ON_BYTES: u64 = NATIVE_SAC_OUTPUT_RING_BYTES / 2;
/// The first AutoDMA source is midpoint + `0x800`. Libsd halves the loop size,
/// so it traverses this many bytes before wrapping to the newly filled first
/// half (`libsd 0x2CB0`-`0x2D4C`).
pub const NATIVE_SAC_POST_KEY_ON_TAIL_BYTES: u64 =
    NATIVE_SAC_OUTPUT_RING_BYTES - (NATIVE_SAC_FIRST_KEY_ON_BYTES + 0x800);
/// Bounded startup latency in source-rate frames. The half-ring key-on threshold and post-key-on
/// tail determine the model; the producer cadence remains an approximation.
pub const NATIVE_SAC_FRESH_START_FRAMES: u64 = (NATIVE_SAC_FIRST_KEY_ON_BYTES
    + NATIVE_SAC_POST_KEY_ON_TAIL_BYTES)
    / NATIVE_SAC_STEREO_FRAME_BYTES;

pub const NATIVE_BGM_EE_ADMISSION_RUNS: u64 = 2;

/// Convert the fresh, inactive SAC output-ring latency to this timeline's
/// media rate. The driver geometry itself is always measured in 48 kHz stereo
/// frames; device-rate conversion happens later.
pub fn native_sac_fresh_start_frames(sample_rate: u32) -> Result<u64, ClockError> {
    RateRatio::try_new(NATIVE_SAC_SAMPLE_RATE, sample_rate)?
        .target_frames(NATIVE_SAC_FRESH_START_FRAMES)
}

/// The SAC frame-header gain produced by stream volume and playback ramp. At a completed ramp,
/// initial control 32767 yields 32511. Script volume 25000 maps to register 12500 and gain 12402.
pub fn stream_header_gain(register: i32, ramp: i32) -> i16 {
    let product = i64::from(register) * i64::from(ramp);
    let value = product / i64::from(PLAYBACK_RAMP_DIVISOR.max(1));
    value.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
}

// --- requests ---------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BgmInfo {
    pub bank: i32,
    /// `sp+0x14`, `word0 & 0xFFFF`.
    pub music: u32,
    /// `sp+0x16`, `(word0 >> 16) & 0x7FFF`.
    pub volume: i32,
    /// `sp+0x18`, `word1 & 0xFFFF`. A fade/ramp time in engine frames.
    pub field_08: u32,
    /// `sp+0x1C`, `word1 >> 16`.
    pub field_0c: u32,

    pub flags: u32,
}

/// One decoded BGM command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmRequest {
    Set(BgmInfo),

    Play { bank: i32 },

    Stop { bank: i32, fade: u32 },

    Pause { bank: i32, fade: u32 },

    Volume { bank: i32, volume: i32, time: i32 },
}

impl BgmRequest {
    /// Decode one audio-family command. Returns `None` for an opcode outside
    /// `0x70`-`0x73` or an operand stream shorter than the handler reads.
    pub fn decode(opcode: u8, argument: u8, operands: &[i64]) -> Option<Self> {
        let bank = i32::from(argument & 3);
        let word = |index: usize| -> Option<u32> { operands.get(index).map(|value| *value as u32) };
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

// --- the engine state machine ----------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BgmBank {
    pub flags: u32,
    /// `+0x04`.
    pub music: u32,
    /// `+0x06`.
    pub volume: i32,
    /// `+0x08`.
    pub field_08: u32,
    /// `+0x0C`.
    pub field_0c: u32,

    pub paused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmPending {
    pub bank: i32,
    pub music: u32,
    pub volume: i32,
    pub field_08: u32,
    pub field_0c: u32,
    pub flags: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeRamp {
    /// `+0x58`. Negative means no ramp is running.
    pub elapsed: f32,
    /// `+0x5C`.
    pub duration: f32,
    /// `+0x60`.
    pub from: f32,
    /// `+0x64`.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmAction {
    Start {
        bank: i32,
        music: u32,

        volume: i32,
        flags: u32,
    },

    Pop {
        bank: i32,
        music: u32,
        volume: i32,
        flags: u32,
    },

    Stop {
        bank: i32,
        fade: u32,
    },
}

#[derive(Debug, Clone)]
pub struct BgmState {
    banks: [BgmBank; 3],
    pending: Option<BgmPending>,
    /// States 1..3 are fading and releasing the current stream. The single
    /// native pending record remains writable until state 4 consumes it.
    transitioning: bool,
    playing: i32,
    bank2_owns: bool,
    ramp: VolumeRamp,

    register: i32,
    master: i32,
    push_count: u32,
    push_requested: bool,
}

impl Default for BgmState {
    fn default() -> Self {
        Self::new()
    }
}

impl BgmState {
    pub fn new() -> Self {
        Self {
            banks: [BgmBank::default(); 3],
            pending: None,
            transitioning: false,
            playing: -1,
            bank2_owns: false,
            ramp: VolumeRamp::default(),
            register: 0,
            master: MUSIC_MASTER_VOLUME,
            push_count: 0,
            push_requested: false,
        }
    }
    pub fn bank(&self, bank: i32) -> Option<&BgmBank> {
        usize::try_from(bank)
            .ok()
            .and_then(|index| self.banks.get(index))
    }
    pub fn playing(&self) -> i32 {
        self.playing
    }
    pub fn bank2_owns(&self) -> bool {
        self.bank2_owns
    }
    pub fn register(&self) -> i32 {
        self.register
    }
    pub fn ramp(&self) -> VolumeRamp {
        self.ramp
    }
    pub fn pending(&self) -> Option<BgmPending> {
        self.pending
    }

    pub fn push_count(&self) -> u32 {
        self.push_count
    }

    fn record(&mut self, bank: i32) -> Option<&mut BgmBank> {
        usize::try_from(bank)
            .ok()
            .and_then(|index| self.banks.get_mut(index))
    }

    pub fn set_bgm(&mut self, info: BgmInfo) {
        if !(0..3).contains(&info.bank) {
            return;
        }
        if self.playing != info.bank {
            if let Some(record) = self.record(info.bank) {
                record.music = info.music;
                record.volume = info.volume;
                record.field_08 = info.field_08;
                record.field_0c = info.field_0c;
                record.flags = info.flags;
            }
            return;
        }
        let pending_bank = self.pending.map_or(-1, |pending| pending.bank);
        if pending_bank != -1 && pending_bank != info.bank {
            let existing = self.bank(info.bank).map_or(0, |record| record.volume);
            if let Some(record) = self.record(info.bank) {
                record.music = info.music;
                record.field_08 = info.field_08;
                record.field_0c = info.field_0c;
                record.flags = info.flags;
            }
            if existing != info.volume {
                self.set_bgm_volume(info.bank, info.volume, info.field_08 as i32);
            }
            return;
        }
        if self.bank(info.bank).map_or(0, |record| record.music) != info.music {
            self.pending = Some(BgmPending {
                bank: info.bank,
                music: info.music,
                volume: info.volume,
                field_08: info.field_08,
                field_0c: info.field_0c,
                flags: info.flags,
            });
            self.bank2_owns = info.bank == 2;
            if let Some(record) = self.record(info.bank) {
                record.music = info.music;
                record.volume = info.volume;
            }
            return;
        }

        let existing = self.bank(info.bank).map_or(0, |record| record.volume);
        if existing != info.volume {
            self.set_bgm_volume(info.bank, info.volume, info.field_08 as i32);
        }
        if let Some(record) = self.record(info.bank) {
            record.field_08 = info.field_08;
            record.field_0c = info.field_0c;
            record.flags = info.flags;
        }
    }

    pub fn play_bgm(&mut self, bank: i32) {
        if !(0..3).contains(&bank) {
            return;
        }

        if self.playing == bank {
            return;
        }

        if bank != 2 && self.bank2_owns {
            return;
        }
        let Some(record) = self.bank(bank).copied() else {
            return;
        };
        self.pending = Some(BgmPending {
            bank,
            music: record.music,
            volume: record.volume,
            field_08: record.field_08,
            field_0c: record.field_0c,
            flags: record.flags,
        });

        self.bank2_owns = bank == 2;
    }

    pub fn stop_bgm(&mut self, bank: i32, fade: u32) {
        if bank >= 3 {
            return;
        }

        let bank = if bank < 0 { self.playing } else { bank };
        if bank == self.playing {
            self.pending = Some(BgmPending {
                bank,
                music: 0,
                volume: 0,
                field_08: fade,
                field_0c: 0,
                flags: 0,
            });
        } else if let Some(record) = self.record(bank) {
            *record = BgmBank::default();
        }
        if bank == 2 {
            self.bank2_owns = false;
        }
    }

    pub fn pause_bgm(&mut self, bank: i32, fade: u32) {
        if !(0..3).contains(&bank) {
            return;
        }
        let bank = if bank < 0 { self.playing } else { bank };

        if bank != self.playing {
            return;
        }
        for index in 0..3i32 {
            if index != self.playing && self.bank(index).is_some_and(|record| record.paused) {
                self.stop_bgm(index, fade);
            }
        }
        self.push_count = self.push_count.saturating_add(1);
        self.push_requested = true;
        if let Some(record) = self.record(self.playing) {
            record.paused = true;
        }
        self.stop_bgm(bank, fade);
    }

    pub fn set_bgm_volume(&mut self, bank: i32, volume: i32, time: i32) {
        if bank >= 3 {
            return;
        }
        let bank = if bank < 0 { self.playing } else { bank };
        if bank < 0 {
            return;
        }
        let volume = volume & 0x7fff;
        if bank != self.playing {
            if let Some(record) = self.record(bank) {
                record.volume = volume;
            }
            return;
        }
        if self.ramp.running() {
            if let Some(record) = self.record(bank) {
                record.volume = volume;
            }
            return;
        }
        let start = self.bank(bank).map_or(0, |record| record.volume);
        if time == 0 {
            self.register = music_volume_register(volume, self.master);
        } else {
            self.ramp = VolumeRamp {
                elapsed: 0.0,
                duration: time.unsigned_abs() as f32,
                from: start as f32,
                to: volume as f32,
                from_register: false,
            };
        }
        if let Some(record) = self.record(bank) {
            record.volume = volume;
        }
    }

    pub fn run(&mut self, sync_count: f32) -> BgmStep {
        let volume = self.ramp_step(sync_count);
        let action = if self.transitioning {
            // The final fade Run writes volume zero and retires the ramp. Do
            // not start in that same step: Timeline applies `step.volume`
            // after the action, which would otherwise mute the new stream.
            if self.ramp.running() || volume.is_some() {
                None
            } else {
                self.complete_transition()
            }
        } else {
            self.dispatch()
        };
        BgmStep {
            action,
            volume,
            push: std::mem::take(&mut self.push_requested),
        }
    }

    fn ramp_step(&mut self, sync_count: f32) -> Option<i32> {
        if !self.ramp.running() {
            return None;
        }
        let ramp = self.ramp;
        let span = ramp.to - ramp.from;
        let value = if ramp.duration == 0.0 {
            ramp.to
        } else {
            ramp.from + ramp.elapsed * span / ramp.duration
        };

        let truncated = value as i32;
        if ramp.elapsed == ramp.duration {
            self.ramp.elapsed = -1.0;
        } else {
            let next = ramp.elapsed + sync_count;
            self.ramp.elapsed = if next > ramp.duration {
                ramp.duration
            } else {
                next
            };
        }
        self.register = music_volume_register(truncated, self.master);
        Some(self.register)
    }

    fn dispatch(&mut self) -> Option<BgmAction> {
        let pending = self.pending?;
        if self.playing >= 0 {
            // States 1 and 2 fade every active request, including nonzero
            // replacement music, from the current manager register. State 1
            // also replaces any unrelated volume ramp already in the fields.
            self.ramp = if pending.field_08 != 0 {
                VolumeRamp {
                    elapsed: 0.0,
                    duration: pending.field_08 as f32,
                    from: self.register as f32,
                    to: 0.0,
                    from_register: true,
                }
            } else {
                VolumeRamp::default()
            };
            self.transitioning = true;
            return Some(BgmAction::Stop {
                bank: pending.bank,
                fade: pending.field_08,
            });
        }
        let pending = self.pending.take()?;
        if pending.music == 0 {
            self.playing = -1;
            return Some(BgmAction::Stop {
                bank: pending.bank,
                fade: pending.field_08,
            });
        }
        self.start(pending)
    }

    fn complete_transition(&mut self) -> Option<BgmAction> {
        self.transitioning = false;
        let pending = self.pending.take()?;
        if pending.music == 0 {
            // State 4's silent branch clears playing after states 2 and 3 have
            // stopped and released the old stream. The Stop action was emitted
            // when state 1 began, so no second timeline action is needed.
            self.playing = -1;
            self.ramp = VolumeRamp::default();
            None
        } else {
            self.start(pending)
        }
    }

    fn start(&mut self, pending: BgmPending) -> Option<BgmAction> {
        self.register = music_volume_register(pending.volume, self.master);
        self.ramp = VolumeRamp::default();
        self.playing = pending.bank;
        let paused = self.bank(pending.bank).is_some_and(|bank| bank.paused);
        if let Some(bank) = self.record(pending.bank) {
            bank.paused = false;
        }
        if paused {
            return Some(BgmAction::Pop {
                bank: pending.bank,
                music: pending.music,
                volume: pending.volume,
                flags: pending.flags,
            });
        }
        Some(BgmAction::Start {
            bank: pending.bank,
            music: pending.music,
            volume: pending.volume,
            flags: pending.flags,
        })
    }
}

/// What [`BgmState::run`] produced for one engine frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BgmStep {
    /// Accepted Pause's synchronous Push, before Run's fade action/volume.
    pub push: bool,
    pub action: Option<BgmAction>,

    pub volume: Option<i32>,
}

// --- the tick schedule ------------------------------------------------------

/// One BGM request placed on the tick timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledBgm {
    pub tick: u64,
    /// The interpreter's own command order inside a tick. `stop_or_pause_bgm`
    /// runs *before* `set_bgm` on the same frame in the shipped scripts, and
    /// sorting by opcode would swap them, so this order must survive.
    pub order: usize,
    pub request: BgmRequest,
}

/// A BGM request that arrived for a tick the schedule had already run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LateBgm {
    pub request: ScheduledBgm,
    pub reached: u64,
    pub behind: u64,
}

/// Tick-ordered BGM requests driving one [`BgmState`].
#[derive(Debug, Clone)]
pub struct BgmSchedule {
    sample_rate: u32,
    tick_rate_numerator: u32,
    tick_rate_denominator: u32,
    queue: Vec<ScheduledBgm>,
    cursor: usize,
    reached: u64,
    started: bool,
    late: Vec<LateBgm>,
    state: BgmState,
}

impl BgmSchedule {
    pub fn try_new(
        sample_rate: u32,
        tick_rate_numerator: u32,
        tick_rate_denominator: u32,
    ) -> Result<Self, ClockError> {
        tick_to_sample(1, sample_rate, tick_rate_numerator, tick_rate_denominator)?;
        Ok(Self {
            sample_rate,
            tick_rate_numerator,
            tick_rate_denominator,
            queue: Vec::new(),
            cursor: 0,
            reached: 0,
            started: false,
            late: Vec::new(),
            state: BgmState::new(),
        })
    }

    pub fn sample_of_tick(&self, tick: u64) -> Result<u64, ClockError> {
        tick_to_sample(
            tick,
            self.sample_rate,
            self.tick_rate_numerator,
            self.tick_rate_denominator,
        )
    }
    pub fn state(&self) -> &BgmState {
        &self.state
    }
    pub fn late(&self) -> &[LateBgm] {
        &self.late
    }
    pub fn pending(&self) -> &[ScheduledBgm] {
        self.queue.get(self.cursor..).unwrap_or_default()
    }

    /// Place a request. Like [`crate::se_schedule::SeSchedule::submit`], a
    /// request for a tick already run is reported late **and kept**, at the
    /// tick the schedule reached: dropping a `stop_bgm` would leave music
    /// playing that the script ended.
    pub fn submit(&mut self, mut request: ScheduledBgm) -> Option<LateBgm> {
        let mut late = None;
        if self.started && request.tick < self.reached {
            let record = LateBgm {
                request,
                reached: self.reached,
                behind: self.reached - request.tick,
            };
            self.late.push(record);
            late = Some(record);
            request.tick = self.reached;
        }
        let position = self.queue[self.cursor..]
            .iter()
            .position(|held| held.tick > request.tick)
            .map_or(self.queue.len(), |offset| self.cursor + offset);
        self.queue.insert(position, request);
        late
    }

    fn admit_requests(&mut self, tick: u64) {
        self.reached = if self.started {
            self.reached.max(tick)
        } else {
            tick
        };
        self.started = true;
        while self
            .queue
            .get(self.cursor)
            .is_some_and(|entry| entry.tick < tick)
        {
            self.cursor += 1;
        }
        while let Some(entry) = self.queue.get(self.cursor).copied() {
            if entry.tick != tick {
                break;
            }
            self.cursor += 1;
            match entry.request {
                BgmRequest::Set(info) => self.state.set_bgm(info),
                BgmRequest::Play { bank } => self.state.play_bgm(bank),
                BgmRequest::Stop { bank, fade } => self.state.stop_bgm(bank, fade),
                BgmRequest::Pause { bank, fade } => self.state.pause_bgm(bank, fade),
                BgmRequest::Volume { bank, volume, time } => {
                    self.state.set_bgm_volume(bank, volume, time)
                }
            }
        }
    }

    pub fn tick(&mut self, tick: u64, sync_count: f32) -> BgmStep {
        self.admit_requests(tick);
        self.state.run(sync_count)
    }

    /// Requests already issued by an earlier EE Run can land during an
    /// in-game hold. Preserve them and any IOP Push, but do not run the
    /// CRadiSound fade or pending stream admission while SceneAfter is held.
    pub(crate) fn tick_held(&mut self, tick: u64) -> BgmStep {
        let previous_register = self.state.register();
        self.admit_requests(tick);
        BgmStep {
            action: None,
            volume: (self.state.register() != previous_register).then_some(self.state.register()),
            push: std::mem::take(&mut self.state.push_requested),
        }
    }
}

// --- the codec stream -------------------------------------------------------

/// A prepared SAC input plus its tables, borrowed for the timeline's lifetime.
///
/// The caller owns the [`crate::sac_playback::PreparedSac`] (or the bytes and
/// tables directly), so nothing here is self-referential and no `unsafe` is
/// needed to hold a decoder over them.
#[derive(Clone, Copy)]
pub struct BgmSource<'a> {
    pub music: u32,
    pub input: &'a [u8],
    pub tables: &'a decoder::Tables,
}

impl std::fmt::Debug for BgmSource<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BgmSource")
            .field("music", &self.music)
            .field("input_bytes", &self.input.len())
            .finish()
    }
}

/// The music ids a timeline can start, resolved without touching the disc while
/// the timeline runs.
#[derive(Debug, Clone, Default)]
pub struct BgmLibrary<'a> {
    entries: Vec<BgmSource<'a>>,
}

impl<'a> BgmLibrary<'a> {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
    /// Install one music id, replacing an earlier one with the same id.
    pub fn insert(&mut self, source: BgmSource<'a>) {
        match self
            .entries
            .iter()
            .position(|held| held.music == source.music)
        {
            Some(index) => self.entries[index] = source,
            None => self.entries.push(source),
        }
    }
    pub fn source(&self, music: u32) -> Option<BgmSource<'a>> {
        self.entries
            .iter()
            .copied()
            .find(|held| held.music == music)
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// One decoding BGM stream. Worker-side only.
#[derive(Clone)]
pub struct BgmStream<'a> {
    decoder: Decoder<'a, Portable>,
    music: u32,
    register: i32,
    ramp: i32,
    gain: i16,
    gain_changes: u64,
    pop_ramp_elapsed: Option<u16>,
    /// Intentional source-start silence while the native EE/IOP path admits a
    /// request and, for a fresh inactive SAC player, fills its output ring.
    /// These frames are delivered silence, not decoder starvation.
    startup_silence_remaining: u64,
    starved_frames: u64,
    ended: bool,
}

/// Everything a [`BgmStream`] needs to resume exactly, including the decoder's
/// codec histories, buffered PCM and gain timeline. No device state.
#[derive(Clone)]
pub struct BgmStreamCheckpoint<'a> {
    decoder: Checkpoint<'a, Portable>,
    music: u32,
    register: i32,
    ramp: i32,
    gain: i16,
    gain_changes: u64,
    pop_ramp_elapsed: Option<u16>,
    startup_silence_remaining: u64,
    starved_frames: u64,
    ended: bool,
}

/// Single IOP Push producer checkpoint; no queued PCM or EE synthesis rewind.
#[derive(Clone)]
pub struct BgmProducerCheckpoint<'a> {
    pub(crate) music: u32,
    decoder: crate::sac_decoder::ProducerCheckpoint<'a>,
}

impl<'a> BgmStream<'a> {
    /// Open a stream at the engine register the state machine produced.
    ///
    /// `looping` follows the stream's own metadata: `SacSource` reduces it to
    /// false when the header carries no loop target, which is the producer's
    /// own rule (`Csd_ 0x2cf8`-`0x2d34`).
    pub fn start(source: BgmSource<'a>, register: i32, ramp: i32) -> io::Result<Self> {
        let gain = stream_header_gain(register, ramp);
        let decoder = Decoder::new(
            source.input,
            source.tables,
            decoder::FrameParameters {
                gain,
                pass1_entry_vf1: [[0; 4]; 2],
                pass3_entry_vf2: [[0; 4]; 2],
            },
            decoder::State::default(),
            Portable::default(),
            true,
        )?;
        Ok(Self {
            decoder,
            music: source.music,
            register,
            ramp,
            gain,
            gain_changes: 0,
            pop_ramp_elapsed: None,
            startup_silence_remaining: 0,
            starved_frames: 0,
            ended: false,
        })
    }

    /// Open a stream behind an explicit native admission interval.
    ///
    /// [`Self::start`] remains the immediate codec primitive. The audio
    /// timeline uses this constructor for the EE/IOP lifecycle around it. The
    /// decoder is held at source sample zero during admission, so register
    /// changes made during the interval apply to the first decoded frame. This
    /// models audible onset, not the native ring's hidden predecoded gain
    /// history.
    pub fn start_with_native_admission(
        source: BgmSource<'a>,
        register: i32,
        ramp: i32,
        startup_frames: u64,
    ) -> io::Result<Self> {
        let mut stream = Self::start(source, register, ramp)?;
        stream.startup_silence_remaining = startup_frames;
        Ok(stream)
    }

    pub fn music(&self) -> u32 {
        self.music
    }
    /// Delivered stereo frames, loops included. This is the logical position a
    /// checkpoint records; it is not a device or speaker position.
    pub fn position(&self) -> u64 {
        self.decoder.position()
    }
    pub fn gain(&self) -> i16 {
        self.gain
    }
    pub fn register(&self) -> i32 {
        self.register
    }
    pub fn ramp(&self) -> i32 {
        self.ramp
    }
    pub fn gain_changes(&self) -> u64 {
        self.gain_changes
    }
    pub fn startup_silence_remaining(&self) -> u64 {
        self.startup_silence_remaining
    }
    pub fn starved_frames(&self) -> u64 {
        self.starved_frames
    }
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Latch a new engine register. The decoder applies it when it decodes its
    /// next compressed frame; already buffered PCM keeps the gain that made it.
    pub fn set_register(&mut self, register: i32) -> io::Result<()> {
        self.apply(register, self.ramp)
    }

    pub(crate) fn begin_pop_ramp(&mut self) -> io::Result<()> {
        self.pop_ramp_elapsed = Some(0);
        self.apply(self.register, 0)
    }

    /// Csm VBlank callback wakes Csd; helper04AC increments elapsed first.
    /// One logical audio tick corresponds to one native VBlank update. Exact
    /// initial EE/IOP phase remains qualified, independent of PCM block size.
    pub(crate) fn run_pop_ramp_vblank(&mut self) -> io::Result<()> {
        if let Some(elapsed) = self.pop_ramp_elapsed {
            let elapsed = elapsed + 1;
            self.apply(self.register, (127 * i32::from(elapsed)) / 60)?;
            self.pop_ramp_elapsed = (elapsed < 60).then_some(elapsed);
        }
        Ok(())
    }

    /// Advance the `Csd_` playback ramp by one engine frame toward 127.
    pub fn advance_ramp(&mut self, steps: i32) -> io::Result<()> {
        let ramp = (self.ramp + steps).clamp(0, PLAYBACK_RAMP_TARGET);
        self.apply(self.register, ramp)
    }

    fn apply(&mut self, register: i32, ramp: i32) -> io::Result<()> {
        self.register = register;
        self.ramp = ramp;
        let gain = stream_header_gain(register, ramp);
        if gain != self.gain {
            self.decoder.set_gain(gain)?;
            self.gain = gain;
            self.gain_changes += 1;
        }
        Ok(())
    }

    /// Fill `out` with decoded frames. Native admission writes an intentional
    /// zero prefix without advancing the decoder or starvation counter. A
    /// short decoder fill is logical end of stream: only that remainder is
    /// counted as source starvation, separately from a device underrun.
    ///
    /// The return value is decoded source frames, excluding admission silence.
    pub fn read_into(&mut self, out: &mut [StereoFrame]) -> io::Result<usize> {
        let admission = usize::try_from(self.startup_silence_remaining.min(out.len() as u64))
            .unwrap_or(out.len());
        out[..admission].fill([0; 2]);
        self.startup_silence_remaining -= admission as u64;

        let mut decoded = 0;
        while admission + decoded < out.len() {
            let count = self.decoder.read_frames(&mut out[admission + decoded..])?;
            if count == 0 {
                self.ended = true;
                break;
            }
            decoded += count;
        }
        let filled = admission + decoded;
        for frame in &mut out[filled..] {
            *frame = [0; 2];
        }
        self.starved_frames += (out.len() - filled) as u64;
        Ok(decoded)
    }

    pub fn producer_checkpoint(&self) -> BgmProducerCheckpoint<'a> {
        BgmProducerCheckpoint {
            music: self.music,
            decoder: self.decoder.producer_checkpoint(),
        }
    }

    pub fn restore_producer(
        &mut self,
        saved: &BgmProducerCheckpoint<'a>,
        register: i32,
    ) -> io::Result<()> {
        if self.music != saved.music {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "BGM producer source mismatch",
            ));
        }
        self.decoder.restore_producer(&saved.decoder)?;
        self.startup_silence_remaining = 0;
        self.ended = false;
        // Native Pop retains the live EE synthesis state and applies the new
        // manager volume. Ensure a gain event even if the register is unchanged.
        self.register = register;
        self.gain = stream_header_gain(register, self.ramp);
        self.decoder.set_gain(self.gain)?;
        Ok(())
    }

    pub fn checkpoint(&self) -> BgmStreamCheckpoint<'a> {
        BgmStreamCheckpoint {
            decoder: self.decoder.checkpoint(),
            music: self.music,
            register: self.register,
            ramp: self.ramp,
            gain: self.gain,
            gain_changes: self.gain_changes,
            pop_ramp_elapsed: self.pop_ramp_elapsed,
            startup_silence_remaining: self.startup_silence_remaining,
            starved_frames: self.starved_frames,
            ended: self.ended,
        }
    }

    /// Restore a checkpoint taken from this same prepared input and tables.
    pub fn restore(&mut self, checkpoint: &BgmStreamCheckpoint<'a>) -> io::Result<()> {
        self.decoder.restore(&checkpoint.decoder)?;
        self.music = checkpoint.music;
        self.register = checkpoint.register;
        self.ramp = checkpoint.ramp;
        self.gain = checkpoint.gain;
        self.gain_changes = checkpoint.gain_changes;
        self.pop_ramp_elapsed = checkpoint.pop_ramp_elapsed;
        self.startup_silence_remaining = checkpoint.startup_silence_remaining;
        self.starved_frames = checkpoint.starved_frames;
        self.ended = checkpoint.ended;
        Ok(())
    }
}

impl BgmStreamCheckpoint<'_> {
    pub fn music(&self) -> u32 {
        self.music
    }
    pub fn gain(&self) -> i16 {
        self.gain
    }
    pub fn register(&self) -> i32 {
        self.register
    }
}

#[cfg(test)]
#[path = "../tests/unit/bgm_schedule/tests.rs"]
mod tests;
