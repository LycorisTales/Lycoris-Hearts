use crate::{actors::ActorId, particles::random::FastRandom};
use std::{io, sync::Arc};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

pub const FACE_CHANNELS: usize = 16;

#[must_use]
pub fn channel_for_morph_id(id: u32) -> Option<usize> {
    let channel = usize::try_from(id).ok()?.checked_add(1)?;
    (channel < FACE_CHANNELS).then_some(channel)
}

/// The inverse: which morph id channel `channel` addresses, if any.
#[must_use]
pub fn morph_id_for_channel(channel: usize) -> Option<u32> {
    u32::try_from(channel.checked_sub(1)?).ok()
}

pub const DEFAULT_BLINK_SPEED: f32 = 20.0;
pub const DEFAULT_BLINK_LEVEL: f32 = 100.0;

pub const DEFAULT_BLINK_CHANNEL: u32 = 5;

pub const DEFAULT_FLAP_BASE: u8 = 9;
pub const DEFAULT_FLAP_RANGE: u8 = 5;

pub const DEFAULT_SPEAK_MASK: u16 = 6;

pub const BLINK_SPEED_WHEN_ZERO: f32 = 20.0;

pub const FLAP_AMPLITUDE_BASE: i32 = 40;
pub const FLAP_AMPLITUDE_RANGE: i32 = 60;

pub const FLAP_SPEED_FACTOR: f32 = f32::from_bits(0x3fcc_cccd);

pub const MOUTH_CHANNEL_MASKS: [u16; 7] = [2, 4, 8, 6, 10, 12, 14];

pub const MOUTH_KIND_COUNT: u8 = 23;

pub const BLINK_MODE_COUNT: u8 = 8;

pub const EXPRESSION_SPEED: f32 = 20.0;

pub const MOUTH_HOLD_LEVEL: f32 = 100.0;

pub const HOLD_FOREVER: f32 = f32::MAX;

pub const RECORD_CHANNEL_LIMIT: u8 = 17;

pub const FACE_NONE: u8 = 0xFF;

pub const PARAMETER_NONE: u8 = 0xFF;

const FLAG_BOUND: u8 = 0x01;
const FLAG_BLINK_PAUSED: u8 = 0x02;
const FLAG_BLINK_HELD: u8 = 0x04;
const FLAG_SPEAK_PROHIBITED: u8 = 0x08;
const FLAG_LIP_ACTIVE: u8 = 0x10;
const FLAG_VOICE_DRIVEN: u8 = 0x20;
const FLAG_SPEAK_FREE: u8 = 0x40;

const CHANNEL_MORPH: u8 = 0x01;
const CHANNEL_RUNNING: u8 = 0x02;
const CHANNEL_PARKED: u8 = 0x04;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChannelTarget {
    Morph(u32),

    TextureOrder(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MorphChannel {
    pub target_object: Option<ChannelTarget>,
    pub level: f32,
    pub source: f32,
    pub target: f32,
    pub hold: f32,
    pub speed: f32,
    pub flags: u8,
}

impl MorphChannel {
    fn bind(&mut self, object: ChannelTarget) {
        self.target_object = Some(object);
        self.flags = match object {
            ChannelTarget::Morph(_) => (self.flags & !CHANNEL_MORPH) | CHANNEL_MORPH,
            ChannelTarget::TextureOrder(_) => self.flags & !CHANNEL_MORPH,
        };
    }

    pub fn start(&mut self, from: f32, to: f32, speed: f32, hold: f32) {
        if self.target_object.is_none() || speed == 0.0 {
            return;
        }
        if from < 0.0 {
            if self.speed == 0.0 {
                self.source = self.level;
            }
        } else {
            self.source = from;
        }
        let magnitude = if speed < 0.0 { -speed } else { speed };
        let to = if to < 0.0 { -to } else { to };
        self.speed = if self.source <= to {
            magnitude
        } else {
            -magnitude
        };
        self.target = to;
        self.hold = if hold < 0.0 { -hold } else { hold };
        self.flags = (self.flags & !CHANNEL_RUNNING) | CHANNEL_RUNNING;
    }

    pub fn drop_to(&mut self, speed: f32) -> Option<AppliedLevel> {
        if self.speed == 0.0 {
            return None;
        }

        self.hold = 0.0;
        if speed <= 0.0 {
            self.level = self.source;
            self.speed = 0.0;
            return self.applied();
        }
        if self.flags & CHANNEL_RUNNING == 0 {
            return None;
        }
        let magnitude = if speed < 0.0 { -speed } else { speed };
        self.speed = if self.speed > 0.0 {
            -magnitude
        } else {
            magnitude
        };
        None
    }

    pub fn change_source_level(&mut self, level: f32) {
        if self.speed == 0.0 {
            return;
        }
        if self.flags & CHANNEL_RUNNING != 0 || self.flags & CHANNEL_PARKED != 0 {
            self.source = level;
            return;
        }
        if self.level < level {
            if self.speed < 0.0 {
                self.speed = -self.speed;
            }
        } else if self.speed > 0.0 {
            self.speed = -self.speed;
        }
        self.source = level;
    }

    pub fn process(&mut self, sync: f32) -> Option<AppliedLevel> {
        self.target_object?;
        if self.speed != 0.0 {
            if self.level == self.target && self.hold != HOLD_FOREVER {
                if self.hold <= 0.0 {
                    self.hold = 0.0;
                } else {
                    self.hold -= sync;
                }
            }
            if self.level == self.target && self.hold != 0.0 {
                self.flags = (self.flags & !CHANNEL_PARKED) | CHANNEL_PARKED;
            } else {
                self.flags &= !CHANNEL_PARKED;
                self.flags |= CHANNEL_RUNNING;
                self.level += self.speed * sync;
                if self.source < self.target {
                    if self.speed <= 0.0 {
                        if self.level <= self.source {
                            self.level = self.source;
                            self.speed = 0.0;
                        }
                    } else if self.level < self.target {
                        self.flags = (self.flags & !CHANNEL_RUNNING) | CHANNEL_RUNNING;
                    } else {
                        self.level = self.target;
                        if self.target >= self.source {
                            self.speed = -self.speed;
                        }
                    }
                } else if self.speed < 0.0 {
                    if self.level <= self.target {
                        self.level = self.target;
                        if self.target <= self.source {
                            self.speed = -self.speed;
                        }
                    } else {
                        self.flags = (self.flags & !CHANNEL_RUNNING) | CHANNEL_RUNNING;
                    }
                } else if self.level >= self.source {
                    self.level = self.source;
                    self.speed = 0.0;
                }
            }
        }
        self.applied()
    }

    fn applied(&self) -> Option<AppliedLevel> {
        let object = self.target_object?;
        Some(match object {
            ChannelTarget::Morph(id) => AppliedLevel::Morph {
                id,
                weight: self.level,
            },
            ChannelTarget::TextureOrder(key) => AppliedLevel::TextureFrame {
                key,
                frame: self.level as i32,
            },
        })
    }

    /// Whether this channel is doing anything a picture would show.
    #[must_use]
    pub fn active(&self) -> bool {
        self.target_object.is_some() && (self.speed != 0.0 || self.level != 0.0)
    }
}

/// What a channel put on the model this Run.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AppliedLevel {
    Morph { id: u32, weight: f32 },

    TextureFrame { key: u32, frame: i32 },
}

pub trait FaceVoice {
    fn is_playing_se(&mut self, handle: u32) -> bool;

    fn lip_sync(&mut self, handle: u32) -> bool;
}

#[derive(Debug, Default, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct SilentVoice;

impl FaceVoice for SilentVoice {
    fn is_playing_se(&mut self, _handle: u32) -> bool {
        false
    }
    fn lip_sync(&mut self, _handle: u32) -> bool {
        false
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FaceControl {
    channels: [MorphChannel; FACE_CHANNELS],
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    table: Option<Arc<FaceTable>>,
    current: u8,
    pending: u8,
    suspend: u8,
    flags: u8,
    pub(crate) blink_channel: u32,
    blink_timer: f32,
    blink_speed: f32,
    blink_level: f32,
    blink_base: u16,
    blink_range: u16,
    speak_timer: f32,
    voice_handle: u32,
    pub(crate) speak_mask: u16,
    speak_count: u8,
    flap_base: u8,
    flap_range: u8,

    pub record_overruns: u64,

    pub record_errors: u64,

    pub flaps: u64,
    pub blinks: u64,
    /// How many of those [`FaceWorld::run`] has already billed to
    /// [`FaceStats`], so the world counts deltas rather than re-summing a live
    /// set whose members are rebuilt on every model attach.
    reported_flaps: u64,
    reported_blinks: u64,

    mirror: crate::actors::FaceState,
    /// Whether [`FaceWorld::route_blink`] / [`FaceWorld::route_mouth`] already
    /// applied this Run's request at the moment the command executed, so the
    /// face stage neither repeats it nor calls it coalesced. Cleared by
    /// [`FaceWorld::run`], one Run's worth of state.
    routed_blink: bool,
    routed_mouth: bool,
}

impl Default for FaceControl {
    fn default() -> Self {
        let mut control = Self {
            channels: [MorphChannel::default(); FACE_CHANNELS],
            table: None,
            current: 0,
            pending: FACE_NONE,
            suspend: 0,
            flags: 0,
            blink_channel: DEFAULT_BLINK_CHANNEL,
            blink_timer: 0.0,
            blink_speed: 0.0,
            blink_level: 0.0,
            blink_base: 0,
            blink_range: 0,
            speak_timer: 0.0,
            voice_handle: 0,
            speak_mask: 0,
            speak_count: 0,
            flap_base: DEFAULT_FLAP_BASE,
            flap_range: DEFAULT_FLAP_RANGE,
            record_overruns: 0,
            record_errors: 0,
            flaps: 0,
            blinks: 0,
            reported_flaps: 0,
            reported_blinks: 0,
            mirror: crate::actors::FaceState::default(),
            routed_blink: false,
            routed_mouth: false,
        };
        control.clear();
        control
    }
}

impl FaceControl {
    pub fn clear(&mut self) {
        self.table = None;
        self.current = 0;
        self.pending = FACE_NONE;
        self.suspend = 0;
        self.flags = 0;
        self.blink_channel = DEFAULT_BLINK_CHANNEL;
        self.blink_timer = 0.0;
        self.blink_base = 0;
        self.blink_range = 0;
        self.speak_timer = 0.0;
        self.voice_handle = 0;
        self.speak_mask = 0;
        self.speak_count = 0;
        self.flap_base = DEFAULT_FLAP_BASE;
        self.flap_range = DEFAULT_FLAP_RANGE;
        self.channels = [MorphChannel::default(); FACE_CHANNELS];
    }

    pub fn init(
        &mut self,
        table: Option<Arc<FaceTable>>,
        morph_ids: &[u32],
        texture_order: TextureOrderFaces,
        random: &mut FastRandom,
    ) {
        self.blink_speed = DEFAULT_BLINK_SPEED;
        self.blink_level = DEFAULT_BLINK_LEVEL;
        let (base, range) = table
            .as_ref()
            .map_or((0, 1), |table| (table.blink_base, table.blink_range));
        self.blink_base = base;
        self.blink_range = range;
        self.blink_timer = next_interval(base, range, random);
        let Some(table) = table else {
            return;
        };
        self.table = Some(table);
        for id in morph_ids {
            if let Some(channel) = channel_for_morph_id(*id)
                && let Some(slot) = self.channels.get_mut(channel)
            {
                slot.bind(ChannelTarget::Morph(*id));
                self.flags |= FLAG_BOUND;
            }
        }
        if let Some(key) = texture_order.blink {
            let index = usize::try_from(self.blink_channel).unwrap_or(usize::MAX);
            if let Some(slot) = self.channels.get_mut(index) {
                slot.bind(ChannelTarget::TextureOrder(key));
                self.flags |= FLAG_BOUND;
            }
        }
        for (offset, key) in texture_order.mouth.iter().enumerate() {
            if let Some(key) = key
                && let Some(slot) = self.channels.get_mut(offset + 1)
            {
                slot.bind(ChannelTarget::TextureOrder(*key));
                self.flags |= FLAG_BOUND;
            }
        }
        self.set_speaking_use_channel(DEFAULT_SPEAK_MASK);
    }

    #[must_use]
    pub fn bound(&self) -> bool {
        self.flags & FLAG_BOUND != 0
    }

    #[must_use]
    pub fn flags(&self) -> u8 {
        self.flags
    }
    #[must_use]
    pub fn current_face(&self) -> u8 {
        self.current
    }
    #[must_use]
    pub fn pending_face(&self) -> u8 {
        self.pending
    }
    #[must_use]
    pub fn channels(&self) -> &[MorphChannel; FACE_CHANNELS] {
        &self.channels
    }
    #[must_use]
    pub fn voice_handle(&self) -> u32 {
        self.voice_handle
    }
    #[must_use]
    pub fn speaking(&self) -> bool {
        self.flags & (FLAG_LIP_ACTIVE | FLAG_SPEAK_FREE) != 0
            && self.flags & FLAG_SPEAK_PROHIBITED == 0
    }
    #[must_use]
    pub fn blink_timer(&self) -> f32 {
        self.blink_timer
    }
    #[must_use]
    pub fn speak_timer(&self) -> f32 {
        self.speak_timer
    }

    #[must_use]
    pub fn speaking_cycle(&self) -> (u8, u8) {
        (self.flap_base, self.flap_range)
    }

    pub fn rmf_start_speaking_cycle(&mut self) {
        if self.flags & FLAG_SPEAK_FREE == 0 {
            self.flap_base = DEFAULT_FLAP_BASE;
            self.flap_range = DEFAULT_FLAP_RANGE;
        }
    }

    pub fn request_face(&mut self, number: u8) {
        self.pending = number;
    }

    pub fn set_speaking_cycle(&mut self, base: u8, range: u8) {
        if base != PARAMETER_NONE {
            self.flap_base = base;
        }
        if range != PARAMETER_NONE {
            self.flap_range = range;
        }
    }

    /// USA `CTalk::Process` 2EB438: the unvoiced-speaker lip bit.
    pub fn set_lip_active(&mut self) {
        self.flags |= FLAG_LIP_ACTIVE;
    }

    pub fn attach_voice(&mut self, handle: u32) {
        self.flags = (self.flags & !FLAG_VOICE_DRIVEN) | FLAG_VOICE_DRIVEN;
        self.voice_handle = handle;
    }

    pub fn set_blink_param(&mut self, speed: f32, level: f32) {
        if speed > 0.0 {
            self.blink_speed = speed;
        }
        if level > 0.0 {
            self.blink_level = level;
        }
    }

    pub fn set_blink_channel(&mut self, index: u32) -> Option<AppliedLevel> {
        if self.blink_channel == index {
            return None;
        }
        let mut applied = None;
        if self.blink_channel != 0 {
            let slot = usize::try_from(self.blink_channel).unwrap_or(usize::MAX);
            if self
                .channels
                .get(slot)
                .is_some_and(|channel| channel.flags & CHANNEL_PARKED != 0)
            {
                self.flags &= !FLAG_BLINK_HELD;
                if let Some(channel) = self.channels.get_mut(slot) {
                    applied = channel.drop_to(DEFAULT_BLINK_SPEED);
                }
            }
        }
        self.blink_channel = index;
        applied
    }

    pub fn set_speaking_use_channel(&mut self, mask: u16) {
        let mut filtered = mask;
        let mut count: u8 = 0;
        for (index, channel) in self.channels.iter().enumerate() {
            let Ok(shift) = u32::try_from(index) else {
                continue;
            };
            let bit = 1u16 << shift;
            if filtered & bit == 0 {
                continue;
            }
            if channel.target_object.is_some() {
                count = count.saturating_add(1);
            } else {
                filtered &= !bit;
            }
        }
        self.speak_mask = filtered;
        self.speak_count = count;
    }

    pub fn mouth_control(&mut self, kind: u8, parameter_2: u8, parameter_3: u8) {
        match kind {
            0 => self.release_mouth_hold(),
            1..=3 => {
                let index = usize::from(kind);
                if let Some(channel) = self.channels.get_mut(index) {
                    channel.start(-1.0, MOUTH_HOLD_LEVEL, EXPRESSION_SPEED, HOLD_FOREVER);
                }
            }
            4..=10 => {
                let mask = MOUTH_CHANNEL_MASKS
                    .get(usize::from(kind - 4))
                    .copied()
                    .unwrap_or(DEFAULT_SPEAK_MASK);
                self.set_speaking_use_channel(mask);
                self.flags |= FLAG_SPEAK_FREE;
            }
            11 => {
                self.set_speaking_use_channel(DEFAULT_SPEAK_MASK);
                self.flags &= !FLAG_SPEAK_FREE;
            }
            12 => {
                if self.flags & FLAG_SPEAK_PROHIBITED != 0 {
                    self.flags &= !FLAG_SPEAK_PROHIBITED;
                    self.speak_timer = 0.0;
                    self.flags &= !FLAG_LIP_ACTIVE;
                }
            }
            13 => {
                if self.flags & FLAG_SPEAK_PROHIBITED == 0 {
                    self.flags |= FLAG_SPEAK_PROHIBITED;
                    self.speak_timer = 0.0;
                    self.flags &= !FLAG_LIP_ACTIVE;
                }
            }
            14 => self.flags |= FLAG_LIP_ACTIVE,
            15..=21 => {
                let mask = MOUTH_CHANNEL_MASKS
                    .get(usize::from(kind - 15))
                    .copied()
                    .unwrap_or(DEFAULT_SPEAK_MASK);
                self.set_speaking_use_channel(mask);
            }
            22 => {
                self.release_mouth_hold();
                self.set_speaking_use_channel(DEFAULT_SPEAK_MASK);
                self.flags &= !FLAG_SPEAK_FREE;
                if self.flags & FLAG_SPEAK_PROHIBITED != 0 {
                    self.flags &= !FLAG_SPEAK_PROHIBITED;
                    self.speak_timer = 0.0;
                    self.flags &= !FLAG_LIP_ACTIVE;
                }
            }
            _ => {}
        }
        self.set_speaking_cycle(parameter_2, parameter_3);
    }

    fn release_mouth_hold(&mut self) {
        for index in 1..4 {
            if let Some(channel) = self.channels.get_mut(index)
                && channel.hold == HOLD_FOREVER
            {
                channel.hold = 0.0;
            }
        }
    }

    pub fn blink_control(&mut self, mode: u8, speed: f32, random: &mut FastRandom) {
        match mode {
            0 => {
                if self.flags & FLAG_BLINK_HELD != 0 {
                    self.flags &= !FLAG_BLINK_HELD;
                }
            }
            1..=3 => {
                self.set_blink_channel(u32::from(mode) + 3);
                self.blink_timer = 0.0;
                self.flags = (self.flags & !FLAG_BLINK_HELD) | FLAG_BLINK_HELD;
            }
            4 => {
                if self.flags & FLAG_BLINK_PAUSED == 0 {
                    self.flags |= FLAG_BLINK_PAUSED;
                    self.reload_blink_timer(random);
                }
            }
            5 => {
                if self.flags & FLAG_BLINK_PAUSED != 0 {
                    self.flags &= !FLAG_BLINK_PAUSED;
                    self.reload_blink_timer(random);
                }
            }
            6 => {
                if self.flags & FLAG_BLINK_HELD == 0 {
                    self.blink_timer = 0.0;
                }
            }
            7 => {
                self.flags &= !FLAG_BLINK_HELD;
                self.set_blink_channel(DEFAULT_BLINK_CHANNEL);
                if self.flags & FLAG_BLINK_PAUSED != 0 {
                    self.flags &= !FLAG_BLINK_PAUSED;
                    self.reload_blink_timer(random);
                }
            }
            _ => {}
        }
        let speed = if speed == 0.0 {
            BLINK_SPEED_WHEN_ZERO
        } else {
            speed
        };
        self.set_blink_param(speed, 0.0);
    }

    fn reload_blink_timer(&mut self, random: &mut FastRandom) {
        self.blink_timer = next_interval(self.blink_base, self.blink_range, random);
    }

    pub fn process(
        &mut self,
        sync: f32,
        random: &mut FastRandom,
        voice: &mut dyn FaceVoice,
        applied: &mut Vec<AppliedLevel>,
    ) {
        if self.flags & FLAG_BOUND == 0 || self.suspend != 0 {
            return;
        }
        if self.pending != FACE_NONE {
            self.apply_expression();
        }
        if let Some(level) = self.blink_count(sync, random) {
            applied.push(level);
        }
        self.random_speaking(sync, random, voice);
        for index in 1..FACE_CHANNELS {
            if let Some(channel) = self.channels.get_mut(index)
                && let Some(level) = channel.process(sync)
            {
                applied.push(level);
            }
        }
    }

    fn apply_expression(&mut self) {
        let Some(table) = self.table.clone() else {
            self.pending = FACE_NONE;
            return;
        };
        let previous: Vec<(u8, u8)> = table
            .record(self.current)
            .map(|record| record.entries.clone())
            .unwrap_or_default();
        for (channel, _) in &previous {
            self.drive_channel(usize::from(*channel), 0.0);
        }
        let incoming = table.record(self.pending).cloned();
        let Some(incoming) = incoming else {
            self.current = self.pending;
            self.pending = FACE_NONE;
            return;
        };
        for (channel, level) in &incoming.entries {
            if *channel >= RECORD_CHANNEL_LIMIT {
                self.record_errors = self.record_errors.saturating_add(1);
                continue;
            }
            if usize::from(*channel) >= FACE_CHANNELS {
                self.record_overruns = self.record_overruns.saturating_add(1);
                continue;
            }
            self.drive_channel(usize::from(*channel), f32::from(*level));
        }
        self.blink_level = f32::from(incoming.blink_level);
        self.current = self.pending;
        self.pending = FACE_NONE;
    }

    fn drive_channel(&mut self, index: usize, level: f32) {
        let Some(channel) = self.channels.get_mut(index) else {
            return;
        };
        if channel.hold == HOLD_FOREVER {
            channel.change_source_level(level);
        } else {
            channel.speed = 0.0;
            channel.target = 0.0;
            channel.start(level, level, EXPRESSION_SPEED, 0.0);
        }
    }

    fn blink_count(&mut self, sync: f32, random: &mut FastRandom) -> Option<AppliedLevel> {
        let index = usize::try_from(self.blink_channel).unwrap_or(usize::MAX);
        let parked = self
            .channels
            .get(index)
            .is_some_and(|channel| channel.flags & CHANNEL_PARKED != 0);
        if parked {
            if self.flags & FLAG_BLINK_HELD != 0 {
                return None;
            }
            return self
                .channels
                .get_mut(index)
                .and_then(|channel| channel.drop_to(DEFAULT_BLINK_SPEED));
        }
        if self.blink_base == 0 {
            return None;
        }
        if self
            .channels
            .get(index)
            .is_some_and(|channel| channel.speed != 0.0)
        {
            return None;
        }
        let allowed = self
            .table
            .as_ref()
            .and_then(|table| table.record(self.current))
            .is_some_and(|record| record.blink_allowed());
        if !allowed {
            return None;
        }
        if self.flags & FLAG_BLINK_PAUSED == 0 {
            self.blink_timer -= sync;
        }
        if self.blink_timer > 0.0 {
            return None;
        }
        self.reload_blink_timer(random);
        let hold = if self.flags & FLAG_BLINK_HELD != 0 {
            HOLD_FOREVER
        } else {
            0.0
        };
        let (level, speed) = (self.blink_level, self.blink_speed);
        if let Some(channel) = self.channels.get_mut(index) {
            channel.start(-1.0, level, speed, hold);
        }
        self.blinks = self.blinks.saturating_add(1);
        None
    }

    fn random_speaking(&mut self, sync: f32, random: &mut FastRandom, voice: &mut dyn FaceVoice) {
        if self.flags & FLAG_SPEAK_PROHIBITED != 0 || self.speak_count == 0 {
            return;
        }
        let allowed = self
            .table
            .as_ref()
            .and_then(|table| table.record(self.current))
            .is_some_and(|record| record.speak_allowed());
        if !allowed {
            return;
        }
        if self.flags & FLAG_VOICE_DRIVEN != 0 {
            if voice.is_playing_se(self.voice_handle) {
                if voice.lip_sync(self.voice_handle) {
                    self.flags = (self.flags & !FLAG_LIP_ACTIVE) | FLAG_LIP_ACTIVE;
                }
            } else {
                self.flags &= !FLAG_VOICE_DRIVEN;
            }
        }
        if self.flags & FLAG_LIP_ACTIVE == 0 && self.flags & FLAG_SPEAK_FREE == 0 {
            return;
        }
        self.speak_timer -= sync;
        if self.speak_timer > 0.0 {
            return;
        }
        self.speak_timer = if self.flap_range == 0 {
            f32::from(self.flap_base)
        } else {
            // 2AF874..2AF900: divu (unsigned) by +0x1EC, addu +0x1EB.
            let draw = divu_hi(random.next_bits(), u32::from(self.flap_range));
            unsigned_to_float(u32::from(self.flap_base).wrapping_add(draw))
        };
        self.flags &= !FLAG_LIP_ACTIVE;
        // 2AF934..2AF98C: divu (unsigned) by +0x1EA << 4; the early return
        // above keeps the count nonzero.
        let span = u32::from(self.speak_count) << 4;
        let mut skip = divu_hi(random.next_bits(), span) >> 4;
        let mut chosen: Option<usize> = None;
        for index in 0..FACE_CHANNELS {
            let Ok(shift) = u32::try_from(index) else {
                continue;
            };
            if self.speak_mask & (1u16 << shift) == 0 {
                continue;
            }
            if skip == 0 {
                chosen = Some(index);
                break;
            }
            skip -= 1;
        }
        let Some(index) = chosen else {
            return;
        };
        if self
            .channels
            .get(index)
            .is_some_and(|channel| channel.speed != 0.0)
        {
            return;
        }
        // 2AFA58..2AFA98: divu (unsigned), +40, unsigned word to float.
        let amplitude = unsigned_to_float(
            (FLAP_AMPLITUDE_BASE as u32)
                .wrapping_add(divu_hi(random.next_bits(), FLAG_AMPLITUDE_MODULUS as u32)),
        );
        let speed = if self.speak_timer == 0.0 {
            f32::MAX
        } else {
            (FLAP_SPEED_FACTOR * amplitude) / self.speak_timer
        };
        if let Some(channel) = self.channels.get_mut(index) {
            channel.start(-1.0, amplitude, speed, 0.0);
        }
        self.flaps = self.flaps.saturating_add(1);
    }

    /// The weights this control would put on a model right now, in channel
    /// order. Channel 0 is never bound, so it never appears.
    #[must_use]
    pub fn published(&self) -> Vec<MorphWeight> {
        let mut result = Vec::new();
        for (index, channel) in self.channels.iter().enumerate() {
            let Some(ChannelTarget::Morph(id)) = channel.target_object else {
                continue;
            };
            if !channel.active() {
                continue;
            }
            let _ = morph_id_for_channel(index);
            result.push(MorphWeight {
                channel: index as u8,
                morph_id: id,
                weight: channel.level,
            });
        }
        result
    }
}

const FLAG_AMPLITUDE_MODULUS: i32 = FLAP_AMPLITUDE_RANGE;

/// The blink interval: one gdwFastRandomSeed draw reduced by `divu` (an
/// unsigned remainder) by +0x1DE, plus +0x1DC (`addu`), then the unsigned
/// word converted to float (BlinkControll USA2AF2CC..2AF340, 2AF398,
/// 2AF4C4; BlinkCount 2AFC44..2AFC9C; Init 2B01B4..2B0208). The draw has no
/// range test, so a zero range still advances the word.
fn next_interval(base: u16, range: u16, random: &mut FastRandom) -> f32 {
    let remainder = divu_hi(random.next_bits(), u32::from(range));
    unsigned_to_float(u32::from(base).wrapping_add(remainder))
}

/// R5900 `divu` then `mfhi`: the unsigned remainder. A zero divisor leaves
/// the dividend in HI.
fn divu_hi(word: u32, divisor: u32) -> u32 {
    if divisor == 0 { word } else { word % divisor }
}

/// The compiler's unsigned word to float sequence: `cvt.s.w` when the sign
/// bit is clear, else `(v >> 1) | (v & 1)` converted and doubled (`add.s`).
fn unsigned_to_float(value: u32) -> f32 {
    use crate::camera_runtime::r5900;
    if value <= i32::MAX as u32 {
        r5900::cvt_s_w(value as i32)
    } else {
        let half = r5900::cvt_s_w(((value >> 1) | (value & 1)) as i32);
        r5900::add(half, half)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextureOrderFaces {
    pub blink: Option<u32>,

    pub mouth: [Option<u32>; 3],
}

/// One published morph weight.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MorphWeight {
    pub channel: u8,

    pub morph_id: u32,

    pub weight: f32,
}

// ---------------------------------------------------------------------------
// The session's side
// ---------------------------------------------------------------------------

#[serde_with::serde_as]
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceFacts {
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub table: Option<Arc<FaceTable>>,

    pub morph_ids: Vec<u32>,
    pub texture_order: TextureOrderFaces,
}

/// Counters a report prints beside the face results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceStats {
    pub faces_initialised: u64,

    pub faces_unresolved: u64,

    pub processed: u64,

    pub flaps: u64,
    pub blinks: u64,

    pub voices_attached: u64,

    pub requests_applied: u64,
    /// Requests whose speaker or actor did not resolve to a live face.
    pub requests_unrouted: u64,
    /// Runs on which at least one channel published a non-zero weight.
    pub ticks_with_weights: u64,
}

/// One actor's published face, one Run.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FacePresentation {
    pub actor: ActorId,
    /// `+0x1C4`, the expression now applied.
    pub face_number: u8,
    /// `+0x1C5`, `0xFF` when nothing is pending.
    pub pending_face: u8,
    /// `+0x1C8`, whole.
    pub flags: u8,
    /// `+0x1CC`.
    pub blink_channel: u8,

    pub speak_mask: u16,
    /// `+0x1D0` and `+0x1E0`, the two countdowns.
    pub blink_timer: f32,
    pub speak_timer: f32,

    pub weights: Vec<MorphWeight>,
    /// A texture-order face channel, which no shipped package has. Reported so
    /// a package that did carry one is visible rather than silently morphed.
    pub texture_frames: Vec<(u8, i32)>,
}

impl FacePresentation {
    /// The lane a digest hashes. Bit-exact on the floats, so `0.0` and `-0.0`
    /// stay different digests.
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(u32::from(self.actor.index));
        word(self.actor.generation);
        word(u32::from(self.face_number));
        word(u32::from(self.pending_face));
        word(u32::from(self.flags));
        word(u32::from(self.blink_channel));
        word(u32::from(self.speak_mask));
        word(self.blink_timer.to_bits());
        word(self.speak_timer.to_bits());
        word(self.weights.len() as u32);
        for weight in &self.weights {
            word(u32::from(weight.channel));
            word(weight.morph_id);
            word(weight.weight.to_bits());
        }
        word(self.texture_frames.len() as u32);
        for (channel, frame) in &self.texture_frames {
            word(u32::from(*channel));
            word(*frame as u32);
        }
    }
}

/// Everything the session publishes about faces this Run.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FacePublication {
    /// In actor-slot order. An actor with no bound face has no row.
    pub actors: Vec<FacePresentation>,
}

impl FacePublication {
    /// The face row an actor's morph objects render with. A clone owns no
    /// morph modifier of its own: `CPolygonObject::Clone` (0x0020A380) hooks
    /// the clone's polygon object onto the source's `CModifierManager`
    /// (`NewHook(src+0x5A4, clone)` at 0x0020A53C, `clone+0x818 = src`) after
    /// `CCharacter::CreateClone` (0x0028A500) put the source handler's
    /// modifiers in status 2 (`SetModifierStatus` 0x00311E50). The
    /// `CMorphModifier` values the source's `CFaceMorphChannel::Process`
    /// (0x002B07F4) writes are therefore what the clone, e.g. a talk
    /// bust-up, draws.
    #[must_use]
    pub fn for_actor(
        &self,
        actor: ActorId,
        clone_of: Option<ActorId>,
    ) -> Option<&FacePresentation> {
        let owner = clone_of.unwrap_or(actor);
        self.actors.iter().find(|row| row.actor == owner)
    }

    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.actors.len() as u32);
        for actor in &self.actors {
            actor.fold_digest(word);
        }
    }
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.actors.capacity() * std::mem::size_of::<FacePresentation>()
            + self
                .actors
                .iter()
                .map(|actor| {
                    actor.weights.capacity() * std::mem::size_of::<MorphWeight>()
                        + actor.texture_frames.capacity() * std::mem::size_of::<(u8, i32)>()
                })
                .sum::<usize>()
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FaceWorld {
    controls: Vec<(ActorId, FaceControl)>,
    random: FastRandom,
    lip_envelope: bool,
    pub stats: FaceStats,
    publication: FacePublication,
    scratch: Vec<AppliedLevel>,
}

impl FaceWorld {
    /// `fast_seed` is `gdwFastRandomSeed`'s session input and `lip_envelope`
    /// enables the provider-backed `PlaybackPolicy::face_lip_envelope` path.
    #[must_use]
    pub fn new(fast_seed: u32, lip_envelope: bool) -> Self {
        Self {
            controls: Vec::new(),
            random: FastRandom::from_seed(fast_seed),
            lip_envelope,
            stats: FaceStats::default(),
            publication: FacePublication::default(),
            scratch: Vec::new(),
        }
    }

    fn index_of(&self, actor: ActorId) -> Option<usize> {
        self.controls.iter().position(|(id, _)| *id == actor)
    }

    pub fn initialise(&mut self, actor: ActorId, facts: &FaceFacts) -> bool {
        let mut control = FaceControl::default();
        control.init(
            facts.table.clone(),
            &facts.morph_ids,
            facts.texture_order,
            &mut self.random,
        );
        let bound = control.bound();
        if bound {
            self.stats.faces_initialised = self.stats.faces_initialised.saturating_add(1);
        } else {
            self.stats.faces_unresolved = self.stats.faces_unresolved.saturating_add(1);
        }
        match self.index_of(actor) {
            Some(index) => {
                if let Some(slot) = self.controls.get_mut(index) {
                    slot.1 = control;
                }
            }
            None => self.controls.push((actor, control)),
        }
        bound
    }

    /// Whether this actor already has a control, bound or not.
    #[must_use]
    pub fn has(&self, actor: ActorId) -> bool {
        self.index_of(actor).is_some()
    }

    #[must_use]
    pub fn get(&self, actor: ActorId) -> Option<&FaceControl> {
        let index = self.index_of(actor)?;
        self.controls.get(index).map(|(_, control)| control)
    }

    /// CCharacterOption+2C6 is its embedded face controller's suspend byte.
    pub fn set_suspend_mask(&mut self, actor: ActorId, value: u8, mask: u8) -> bool {
        let Some(index) = self.index_of(actor) else {
            return false;
        };
        let Some((_, control)) = self.controls.get_mut(index) else {
            return false;
        };
        control.suspend = (control.suspend & !mask) | (value & mask);
        true
    }

    pub fn fold_suspend_digest(&self, fold: &mut dyn FnMut(u32)) {
        if !self
            .controls
            .iter()
            .any(|(_, control)| control.suspend != 0)
        {
            return;
        }
        fold(0xface_02c6);
        for (actor, control) in &self.controls {
            fold(u32::from(actor.index));
            fold(actor.generation);
            fold(u32::from(control.suspend));
        }
    }

    pub fn rmf_start_speaking_cycle(&mut self, actor: ActorId) -> bool {
        let Some(index) = self.index_of(actor) else {
            return false;
        };
        let Some((_, control)) = self.controls.get_mut(index) else {
            return false;
        };
        control.rmf_start_speaking_cycle();
        true
    }

    /// Apply one request, counting whether it reached a face.
    pub fn with(&mut self, actor: Option<ActorId>, apply: impl FnOnce(&mut FaceControl)) {
        let Some(index) = actor.and_then(|actor| self.index_of(actor)) else {
            self.stats.requests_unrouted = self.stats.requests_unrouted.saturating_add(1);
            return;
        };
        let Some((_, control)) = self.controls.get_mut(index) else {
            self.stats.requests_unrouted = self.stats.requests_unrouted.saturating_add(1);
            return;
        };
        apply(control);
        self.stats.requests_applied = self.stats.requests_applied.saturating_add(1);
    }

    pub fn apply_actor_requests(
        &mut self,
        actor: ActorId,
        requested: crate::actors::FaceState,
    ) -> bool {
        let Some(index) = self.index_of(actor) else {
            return false;
        };
        let random = &mut self.random;
        let Some((_, control)) = self.controls.get_mut(index) else {
            return false;
        };
        let previous = control.mirror;
        let mut applied = 0u64;
        if let Some(number) = requested.face_number
            && previous.face_number != requested.face_number
        {
            control.request_face(number);
            applied += 1;
        }
        if let Some(mode) = requested.blink.filter(|_| !control.routed_blink)
            && previous.blink != requested.blink
        {
            control.blink_control(mode, 0.0, random);
            applied += 1;
        }
        if let Some((kind, first, second)) = requested.mouth.filter(|_| !control.routed_mouth)
            && previous.mouth != requested.mouth
        {
            control.mouth_control(kind, first, second);
            applied += 1;
        }
        control.mirror = requested;
        self.stats.requests_applied = self.stats.requests_applied.saturating_add(applied);
        false
    }

    pub fn route_blink(&mut self, actor: ActorId, mode: u8, speed: f32) -> bool {
        let Some(index) = self.index_of(actor) else {
            return false;
        };
        let random = &mut self.random;
        let Some((_, control)) = self.controls.get_mut(index) else {
            return false;
        };

        // USA2D053C: Command_34 passes 0.5*((w1>>16)&0xFF) through; BlinkControll
        // substitutes 20.0 only for 0 (USA2AF558).
        control.blink_control(mode, speed, random);
        control.mirror.blink = Some(mode);
        control.routed_blink = true;
        self.stats.requests_applied = self.stats.requests_applied.saturating_add(1);
        true
    }

    pub fn route_mouth(&mut self, actor: ActorId, kind: u8, first: u8, second: u8) -> bool {
        let Some(index) = self.index_of(actor) else {
            return false;
        };
        let Some((_, control)) = self.controls.get_mut(index) else {
            return false;
        };
        control.mouth_control(kind, first, second);
        control.mirror.mouth = Some((kind, first, second));
        control.routed_mouth = true;
        self.stats.requests_applied = self.stats.requests_applied.saturating_add(1);
        true
    }

    pub fn route_face(&mut self, actor: ActorId, number: u8) -> bool {
        let Some(index) = self.index_of(actor) else {
            return false;
        };
        let Some((_, control)) = self.controls.get_mut(index) else {
            return false;
        };
        control.request_face(number);
        control.mirror.face_number = Some(number);
        self.stats.requests_applied = self.stats.requests_applied.saturating_add(1);
        true
    }

    pub fn blink_control(&mut self, actor: Option<ActorId>, mode: u8, speed: f32) {
        let Some(index) = actor.and_then(|actor| self.index_of(actor)) else {
            self.stats.requests_unrouted = self.stats.requests_unrouted.saturating_add(1);
            return;
        };
        let random = &mut self.random;
        let Some((_, control)) = self.controls.get_mut(index) else {
            self.stats.requests_unrouted = self.stats.requests_unrouted.saturating_add(1);
            return;
        };
        control.blink_control(mode, speed, random);
        self.stats.requests_applied = self.stats.requests_applied.saturating_add(1);
    }

    /// Drop every control whose actor is no longer live.
    pub fn retain(&mut self, live: impl Fn(ActorId) -> bool) {
        self.controls.retain(|(id, _)| live(*id));
    }

    pub fn detach_model(&mut self, actor: ActorId) {
        self.controls.retain(|(id, _)| *id != actor);
    }

    pub fn run(&mut self, sync: f32, voice: &mut dyn FaceVoice) {
        self.run_admitted(sync, voice, |_| true);
    }

    /// The character manager decides whether the option controller advances.
    /// Frozen controls retain their last published texture and morph values.
    pub fn run_admitted(
        &mut self,
        sync: f32,
        voice: &mut dyn FaceVoice,
        mut admitted: impl FnMut(ActorId) -> bool,
    ) {
        let weighted = self.run_admitted_inner(sync, voice, &mut admitted);
        self.finish_actor_run(weighted);
    }
    pub(crate) fn run_actor(
        &mut self,
        sync: f32,
        voice: &mut dyn FaceVoice,
        actor: ActorId,
        mut admitted: impl FnMut(ActorId) -> bool,
    ) -> bool {
        self.run_admitted_inner(sync, voice, &mut |id| id == actor && admitted(id))
    }
    pub(crate) fn finish_actor_run(&mut self, weighted: bool) {
        if weighted {
            self.stats.ticks_with_weights = self.stats.ticks_with_weights.saturating_add(1);
        }
    }
    fn run_admitted_inner(
        &mut self,
        sync: f32,
        voice: &mut dyn FaceVoice,
        admitted: &mut dyn FnMut(ActorId) -> bool,
    ) -> bool {
        self.controls
            .sort_by_key(|(id, _)| (id.index, id.generation));
        let previous = std::mem::take(&mut self.publication.actors);
        let mut any_weight = false;
        for (id, control) in &mut self.controls {
            if !admitted(*id) {
                if let Some(row) = previous.iter().find(|row| row.actor == *id) {
                    self.publication.actors.push(row.clone());
                }
                continue;
            }
            // One Run's worth of "the command already reached me directly".
            control.routed_blink = false;
            control.routed_mouth = false;
            if !control.bound() {
                continue;
            }
            self.scratch.clear();
            control.process(sync, &mut self.random, voice, &mut self.scratch);
            self.stats.processed = self.stats.processed.saturating_add(1);

            let flaps = control.flaps.saturating_sub(control.reported_flaps);
            let blinks = control.blinks.saturating_sub(control.reported_blinks);
            control.reported_flaps = control.flaps;
            control.reported_blinks = control.blinks;
            self.stats.flaps = self.stats.flaps.saturating_add(flaps);
            self.stats.blinks = self.stats.blinks.saturating_add(blinks);
            let weights = control.published();
            let mut frames = Vec::new();
            for level in &self.scratch {
                if let AppliedLevel::TextureFrame { key: _, frame } = level {
                    frames.push((0u8, *frame));
                }
            }
            any_weight |= weights.iter().any(|weight| weight.weight != 0.0);
            self.publication.actors.push(FacePresentation {
                actor: *id,
                face_number: control.current_face(),
                pending_face: control.pending_face(),
                flags: control.flags(),
                blink_channel: u8::try_from(control.blink_channel).unwrap_or(u8::MAX),
                speak_mask: control.speak_mask,
                blink_timer: control.blink_timer(),
                speak_timer: control.speak_timer(),
                weights,
                texture_frames: frames,
            });
        }
        any_weight
    }

    /// The publication the last [`Self::run`] produced.
    #[must_use]
    pub fn publication(&self) -> &FacePublication {
        &self.publication
    }

    /// `PlaybackPolicy::face_lip_envelope`, for a caller building the voice
    /// adaptor.
    #[must_use]
    pub fn lip_envelope(&self) -> bool {
        self.lip_envelope
    }

    /// The engine-global `gdwFastRandomSeed` word after the last face draw.
    #[must_use]
    pub fn fast_random_state(&self) -> FastRandom {
        self.random
    }

    pub fn set_fast_random_state(&mut self, state: FastRandom) {
        self.random = state;
    }

    /// Heap this world retains, on top of `size_of::<Self>()`.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.controls.capacity() * std::mem::size_of::<(ActorId, FaceControl)>()
            + self.publication.retained_bytes()
    }
}

pub const CHARA_ATTR_FLAGS: usize = 0x09;

pub const CHARA_ATTR_CHRFM_OFFSET: usize = 0x14;
/// `"RCAD"`.
pub const CHARA_ATTR_MAGIC: &[u8; 4] = b"RCAD";
/// Reader budgets, so a corrupt word cannot make one unbounded allocation. The
/// engine has no bound of its own here.
pub const MAX_RECORDS: usize = 4096;
/// The same, per record's entry list.
pub const MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ExpressionRecord {
    pub flags: u8,
    pub blink_level: u8,
    pub unknown_02: u8,
    pub entries: Vec<(u8, u8)>,
    pub entry_tails: Vec<(u8, u8)>,
}

impl ExpressionRecord {
    #[must_use]
    pub fn blink_allowed(&self) -> bool {
        self.flags & 0x10 != 0
    }

    #[must_use]
    pub fn speak_allowed(&self) -> bool {
        self.flags & 0x20 != 0
    }

    fn decode(record: &[u8]) -> io::Result<Self> {
        let (Some(flags), Some(blink_level), Some(unknown_02), Some(count)) =
            (record.first(), record.get(1), record.get(2), record.get(3))
        else {
            return Err(invalid("CHRFM record header is outside the block"));
        };
        let count = usize::from(*count);
        if count > MAX_ENTRIES {
            return Err(invalid("CHRFM entry budget exceeded"));
        }
        let mut entries = Vec::new();
        let mut tails = Vec::new();
        entries.try_reserve_exact(count).map_err(io::Error::other)?;
        tails.try_reserve_exact(count).map_err(io::Error::other)?;
        for index in 0..count {
            let at = 4usize
                .checked_add(index.checked_mul(4).ok_or_else(|| invalid("CHRFM entry"))?)
                .ok_or_else(|| invalid("CHRFM entry offset overflow"))?;
            let (Some(channel), Some(level), Some(a), Some(b)) = (
                record.get(at),
                record.get(at + 1),
                record.get(at + 2),
                record.get(at + 3),
            ) else {
                return Err(invalid("CHRFM entry is outside the block"));
            };
            entries.push((*channel, *level));
            tails.push((*a, *b));
        }
        Ok(Self {
            flags: *flags,
            blink_level: *blink_level,
            unknown_02: *unknown_02,
            entries,
            entry_tails: tails,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceTable {
    pub blink_base: u16,

    pub blink_range: u16,
    pub records: Vec<ExpressionRecord>,
    /// Records whose offset did not land inside the block. Counted, never
    /// substituted.
    pub unreadable_records: usize,
}

impl FaceTable {
    pub fn from_chara_attr(block: &[u8]) -> io::Result<Option<Self>> {
        if block.len() < 0x18 || block.get(..4) != Some(&CHARA_ATTR_MAGIC[..]) {
            return Ok(None);
        }
        let Some(flags) = block.get(CHARA_ATTR_FLAGS) else {
            return Ok(None);
        };
        if flags & 0x80 == 0 {
            return Ok(None);
        }
        let offset = usize::try_from(word(block, CHARA_ATTR_CHRFM_OFFSET)?)
            .map_err(|_| invalid("CharaAttrData+0x14 does not fit an offset"))?;
        let Some(table) = block.get(offset..) else {
            return Ok(None);
        };
        Self::decode(table).map(Some)
    }

    pub fn decode(table: &[u8]) -> io::Result<Self> {
        let blink_base = half(table, 0x00)?;

        let blink_range = half(table, 0x02)?.wrapping_add(1);
        let declared = usize::try_from(word(table, 0x04)?)
            .map_err(|_| invalid("CHRFM record count does not fit"))?;
        if declared > MAX_RECORDS {
            return Err(invalid("CHRFM record budget exceeded"));
        }
        let mut records = Vec::new();
        records
            .try_reserve_exact(declared)
            .map_err(io::Error::other)?;
        let mut unreadable = 0usize;
        for index in 0..declared {
            let at = 0x08usize
                .checked_add(index.checked_mul(4).ok_or_else(|| invalid("CHRFM index"))?)
                .ok_or_else(|| invalid("CHRFM offset table overflow"))?;
            let entry_offset = usize::try_from(word(table, at)?)
                .map_err(|_| invalid("CHRFM record offset does not fit"))?;
            match table
                .get(entry_offset..)
                .map(ExpressionRecord::decode)
                .transpose()
            {
                Ok(Some(record)) => records.push(record),
                Ok(None) | Err(_) => unreadable = unreadable.saturating_add(1),
            }
        }
        Ok(Self {
            blink_base,
            blink_range,
            records,
            unreadable_records: unreadable,
        })
    }

    #[must_use]
    pub fn record(&self, number: u8) -> Option<&ExpressionRecord> {
        if self.records.is_empty() {
            return None;
        }
        let index = usize::from(number);
        self.records
            .get(if index < self.records.len() { index } else { 0 })
    }

    /// Heap this table retains, for the session's own byte accounting.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.records
            .iter()
            .map(|record| {
                std::mem::size_of::<ExpressionRecord>()
                    + record.entries.capacity() * 2
                    + record.entry_tails.capacity() * 2
            })
            .sum()
    }
}

fn half(bytes: &[u8], at: usize) -> io::Result<u16> {
    let (Some(a), Some(b)) = (bytes.get(at), bytes.get(at + 1)) else {
        return Err(invalid("CHRFM halfword is outside the block"));
    };
    Ok(u16::from_le_bytes([*a, *b]))
}

fn word(bytes: &[u8], at: usize) -> io::Result<u32> {
    let (Some(a), Some(b), Some(c), Some(d)) = (
        bytes.get(at),
        bytes.get(at + 1),
        bytes.get(at + 2),
        bytes.get(at + 3),
    ) else {
        return Err(invalid("CHRFM word is outside the block"));
    };
    Ok(u32::from_le_bytes([*a, *b, *c, *d]))
}

#[cfg(test)]
#[path = "../tests/unit/face/tests.rs"]
mod tests;
