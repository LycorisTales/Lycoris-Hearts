use crate::clock::{ClockError, tick_to_sample};
use crate::sequencer::{PlaySe, SeParams};

pub const VOICE_KIND: u32 = 3;

pub const VOICE_BANK_SLOT: i32 = -1;

pub const VOICE_P6: u8 = 0x70;

pub const VOICE_P7: u8 = 0x40;

pub const VOICE_P8: i16 = 0;
/// A kind-3 container holds one sequence record, id 0.
pub const VOICE_SEQUENCE_ID: u32 = 0;

pub const VOICE_BASE_MULTIPLIER: u32 = 1000;
pub const VOICE_OPERATION_LIMIT: usize = 4096;

/// The kind-3 alias a page voice resolves to: `base * 1000 + page`.
///
/// Event 500 script 13 sets `word0 = 10101`, so its RMF pages 1..10 are aliases
/// `10101001`..`10101010`.
pub fn voice_alias(base_word: u32, page_voice: u32) -> Option<u32> {
    base_word
        .checked_mul(VOICE_BASE_MULTIPLIER)?
        .checked_add(page_voice)
}

pub fn voice_play_se(bank_slot: i32) -> PlaySe {
    PlaySe {
        bank: bank_slot,
        id: VOICE_SEQUENCE_ID,

        packed: 0x2000_0000,
        positional: false,
        spatial: None,
        params: SeParams {
            p5: 0,
            p6: VOICE_P6,
            p7: VOICE_P7,
            p8: VOICE_P8,
        },
    }
}

/// One dialogue voice the message runtime asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceRequest {
    pub base: u32,

    pub page_voice: u32,

    pub alias: u32,
    pub key: u32,
    pub params: SeParams,
}

impl VoiceRequest {
    pub fn new(base: u32, page_voice: u32) -> Option<Self> {
        Some(Self {
            base,
            page_voice,
            alias: voice_alias(base, page_voice)?,
            key: 0x2000_0000,
            params: voice_play_se(VOICE_BANK_SLOT).params,
        })
    }

    pub fn play_se(self) -> PlaySe {
        PlaySe {
            id: self.alias,
            packed: self.key,
            params: self.params,
            ..voice_play_se(VOICE_BANK_SLOT)
        }
    }
}

/// One voice request placed on the tick timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledVoice {
    pub tick: u64,
    pub order: usize,
    pub request: VoiceRequest,
}

/// Producer identity stays unchanged when a request is moved to a later render tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceProducerStamp {
    pub tick: u64,
    pub order: usize,
    pub generation: u64,
    pub serial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceOperation {
    Play(VoiceRequest),
    Stop { key: u32, mask: u32, fade: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledVoiceOperation {
    pub tick: u64,
    pub producer: VoiceProducerStamp,
    pub operation: VoiceOperation,
}

impl ScheduledVoiceOperation {
    fn order_key(&self) -> (u64, u64, usize, u64) {
        (
            self.tick,
            self.producer.tick,
            self.producer.order,
            self.producer.serial,
        )
    }
}

impl VoiceProducerStamp {
    fn order_key(self) -> (u64, usize, u64) {
        (self.tick, self.order, self.serial)
    }
}

/// A voice request that arrived for a tick the schedule had already run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LateVoice {
    pub request: ScheduledVoiceOperation,
    pub reached: u64,
    pub behind: u64,
}

/// Tick-ordered voice requests. Same contract as
/// [`crate::se_schedule::SeSchedule`]: a late request is reported and still
/// queued, at the tick the schedule reached.
#[derive(Debug, Clone)]
pub struct VoiceSchedule {
    sample_rate: u32,
    tick_rate_numerator: u32,
    tick_rate_denominator: u32,
    queue: Vec<ScheduledVoiceOperation>,
    cursor: usize,
    reached: u64,
    started: bool,
    late: Vec<LateVoice>,
    next_serial: u64,
    refused: u64,
}

impl VoiceSchedule {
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
            next_serial: 0,
            refused: 0,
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
    pub fn late(&self) -> &[LateVoice] {
        &self.late
    }
    pub fn pending(&self) -> &[ScheduledVoiceOperation] {
        self.queue.get(self.cursor..).unwrap_or_default()
    }
    pub fn reached(&self) -> u64 {
        self.reached
    }

    pub fn refused(&self) -> u64 {
        self.refused
    }
    pub(crate) fn admission_floor(&self, producer: VoiceProducerStamp) -> u64 {
        self.pending()
            .iter()
            .filter(|operation| operation.producer.order_key() < producer.order_key())
            .map(|operation| operation.tick)
            .max()
            .unwrap_or(0)
    }
    pub(crate) fn producer_stamp(&mut self, tick: u64, order: usize) -> VoiceProducerStamp {
        let producer = VoiceProducerStamp {
            tick,
            order,
            generation: 0,
            serial: self.next_serial,
        };
        self.next_serial = self.next_serial.saturating_add(1);
        producer
    }
    pub fn submit(&mut self, request: ScheduledVoice) -> Option<LateVoice> {
        let producer = self.producer_stamp(request.tick, request.order);
        self.submit_operation(ScheduledVoiceOperation {
            tick: request.tick,
            producer,
            operation: VoiceOperation::Play(request.request),
        })
    }
    pub fn submit_operation(&mut self, mut request: ScheduledVoiceOperation) -> Option<LateVoice> {
        if self.cursor != 0 {
            self.queue.drain(..self.cursor);
            self.cursor = 0;
        }
        if self.queue.len() >= VOICE_OPERATION_LIMIT {
            self.refused = self.refused.saturating_add(1);
            return None;
        }
        let mut late = None;
        if self.started && request.tick < self.reached {
            let record = LateVoice {
                request,
                reached: self.reached,
                behind: self.reached - request.tick,
            };
            if self.late.len() < VOICE_OPERATION_LIMIT {
                self.late.push(record);
            }
            late = Some(record);
            request.tick = self.reached;
        }
        let position = self.queue[self.cursor..]
            .iter()
            .position(|held| held.order_key() > request.order_key())
            .map_or(self.queue.len(), |offset| self.cursor + offset);
        self.queue.insert(position, request);
        late
    }

    /// Due operations keep original producer order even at a displaced tick.
    pub fn due(&mut self, tick: u64) -> &[ScheduledVoiceOperation] {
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
        let start = self.cursor;
        while self
            .queue
            .get(self.cursor)
            .is_some_and(|entry| entry.tick == tick)
        {
            self.cursor += 1;
        }
        self.queue.get(start..self.cursor).unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "../tests/unit/voice_schedule/tests.rs"]
pub(crate) mod tests;
