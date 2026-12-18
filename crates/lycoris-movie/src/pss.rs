use std::fmt;

const START_CODE_PREFIX: [u8; 3] = [0, 0, 1];
const PROGRAM_END_CODE: u8 = 0xB9;
const PACK_START_CODE: u8 = 0xBA;
const PRIVATE_STREAM_1: u8 = 0xBD;
const SECTOR_BYTES: usize = 0x800;

const PCM_TAG: [u8; 4] = [0xFF, 0x90, 0x00, 0x00];
const SAC_TAG: [u8; 4] = [0xFF, 0x90, 0x00, 0x01];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp90Khz(pub u64);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PacketTiming {
    pub pts: Option<Timestamp90Khz>,
    pub dts: Option<Timestamp90Khz>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}

impl FrameRate {
    pub const fn from_mpeg_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self {
                numerator: 24_000,
                denominator: 1_001,
            }),
            2 => Some(Self {
                numerator: 24,
                denominator: 1,
            }),
            3 => Some(Self {
                numerator: 25,
                denominator: 1,
            }),
            4 => Some(Self {
                numerator: 30_000,
                denominator: 1_001,
            }),
            5 => Some(Self {
                numerator: 30,
                denominator: 1,
            }),
            6 => Some(Self {
                numerator: 50,
                denominator: 1,
            }),
            7 => Some(Self {
                numerator: 60_000,
                denominator: 1_001,
            }),
            8 => Some(Self {
                numerator: 60,
                denominator: 1,
            }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mpeg2SequenceHeader {
    pub width: u16,
    pub height: u16,
    pub aspect_ratio_code: u8,
    pub frame_rate_code: u8,
    pub frame_rate: FrameRate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPacket {
    pub stream_id: u8,
    pub file_offset: u64,
    pub timing: PacketTiming,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioPacket {
    Pcm {
        file_offset: u64,
        timing: PacketTiming,
        data: Vec<u8>,
    },
    Sac {
        file_offset: u64,
        timing: PacketTiming,
        data: Vec<u8>,
    },
}

impl AudioPacket {
    pub fn data(&self) -> &[u8] {
        match self {
            Self::Pcm { data, .. } | Self::Sac { data, .. } => data,
        }
    }

    pub const fn timing(&self) -> PacketTiming {
        match self {
            Self::Pcm { timing, .. } | Self::Sac { timing, .. } => *timing,
        }
    }

    pub const fn file_offset(&self) -> u64 {
        match self {
            Self::Pcm { file_offset, .. } | Self::Sac { file_offset, .. } => *file_offset,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DemuxEvent {
    SequenceHeader(Mpeg2SequenceHeader),
    Video(VideoPacket),
    Audio(AudioPacket),
    ProgramEnd { file_offset: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemuxLimits {
    pub max_push_bytes: usize,
    pub max_buffered_bytes: usize,
    pub max_packet_bytes: usize,
    pub max_events_per_push: usize,
}

impl Default for DemuxLimits {
    fn default() -> Self {
        Self {
            max_push_bytes: 1024 * 1024,
            max_buffered_bytes: 2 * 1024 * 1024,
            max_packet_bytes: u16::MAX as usize + 6,
            max_events_per_push: 4096,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DemuxError {
    PushLimit {
        requested: usize,
        limit: usize,
    },
    BufferLimit {
        requested: usize,
        limit: usize,
    },
    PacketLimit {
        requested: usize,
        limit: usize,
    },
    EventLimit {
        limit: usize,
    },
    Allocation,
    OffsetOverflow,
    Malformed {
        file_offset: u64,
        message: &'static str,
    },
    UnexpectedEof {
        file_offset: u64,
        buffered: usize,
    },
    MissingProgramEnd,
}

impl fmt::Display for DemuxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PushLimit { requested, limit } => {
                write!(f, "PSS push {requested} exceeds limit {limit}")
            }
            Self::BufferLimit { requested, limit } => {
                write!(f, "PSS pending buffer {requested} exceeds limit {limit}")
            }
            Self::PacketLimit { requested, limit } => {
                write!(f, "PSS packet {requested} exceeds limit {limit}")
            }
            Self::EventLimit { limit } => {
                write!(f, "PSS push produced more than {limit} events")
            }
            Self::Allocation => write!(f, "PSS allocation failed"),
            Self::OffsetOverflow => write!(f, "PSS absolute offset overflow"),
            Self::Malformed {
                file_offset,
                message,
            } => write!(f, "malformed PSS at {file_offset:#x}: {message}"),
            Self::UnexpectedEof {
                file_offset,
                buffered,
            } => write!(
                f,
                "truncated PSS at {file_offset:#x} with {buffered} pending bytes"
            ),
            Self::MissingProgramEnd => write!(f, "PSS stream has no program-end sector"),
        }
    }
}

impl std::error::Error for DemuxError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PacketExtent {
    NeedMore,
    Complete(usize),
}

#[derive(Debug, Clone)]
struct SequenceScanner {
    window: [u8; 8],
    count: usize,
    found: Option<Mpeg2SequenceHeader>,
}

impl SequenceScanner {
    fn new() -> Self {
        Self {
            window: [0; 8],
            count: 0,
            found: None,
        }
    }

    fn push(&mut self, data: &[u8]) -> Option<Mpeg2SequenceHeader> {
        if self.found.is_some() {
            return None;
        }
        for &byte in data {
            if self.count < self.window.len() {
                self.window[self.count] = byte;
                self.count += 1;
            } else {
                self.window.copy_within(1.., 0);
                self.window[7] = byte;
            }
            if self.count == self.window.len() && self.window[..4] == [0, 0, 1, 0xB3] {
                let width = (u16::from(self.window[4]) << 4) | u16::from(self.window[5] >> 4);
                let height = (u16::from(self.window[5] & 0x0F) << 8) | u16::from(self.window[6]);
                let aspect_ratio_code = self.window[7] >> 4;
                let frame_rate_code = self.window[7] & 0x0F;
                if let Some(frame_rate) = FrameRate::from_mpeg_code(frame_rate_code) {
                    let header = Mpeg2SequenceHeader {
                        width,
                        height,
                        aspect_ratio_code,
                        frame_rate_code,
                        frame_rate,
                    };
                    self.found = Some(header);
                    return Some(header);
                }
            }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct PssDemuxer {
    limits: DemuxLimits,
    buffer: Vec<u8>,
    buffer_offset: u64,
    ended: bool,
    sequence: SequenceScanner,
}

impl Default for PssDemuxer {
    fn default() -> Self {
        Self::new(DemuxLimits::default())
    }
}

impl PssDemuxer {
    pub fn new(limits: DemuxLimits) -> Self {
        Self {
            limits,
            buffer: Vec::new(),
            buffer_offset: 0,
            ended: false,
            sequence: SequenceScanner::new(),
        }
    }

    /// Compatibility entry point for existing CLI callers.
    #[doc(hidden)]
    pub fn retail() -> Self {
        Self::default()
    }

    pub const fn has_program_end(&self) -> bool {
        self.ended
    }

    pub const fn sequence_header(&self) -> Option<Mpeg2SequenceHeader> {
        self.sequence.found
    }

    pub fn push(&mut self, input: &[u8]) -> Result<Vec<DemuxEvent>, DemuxError> {
        if self.ended {
            return Ok(Vec::new());
        }
        if input.len() > self.limits.max_push_bytes {
            return Err(DemuxError::PushLimit {
                requested: input.len(),
                limit: self.limits.max_push_bytes,
            });
        }
        let requested = self
            .buffer
            .len()
            .checked_add(input.len())
            .ok_or(DemuxError::OffsetOverflow)?;
        if requested > self.limits.max_buffered_bytes {
            return Err(DemuxError::BufferLimit {
                requested,
                limit: self.limits.max_buffered_bytes,
            });
        }
        self.buffer
            .try_reserve(input.len())
            .map_err(|_| DemuxError::Allocation)?;
        self.buffer.extend_from_slice(input);

        let mut events = Vec::new();
        let mut consumed = 0_usize;
        loop {
            let available = &self.buffer[consumed..];
            if available.len() < 4 {
                break;
            }
            let file_offset = self
                .buffer_offset
                .checked_add(u64::try_from(consumed).map_err(|_| DemuxError::OffsetOverflow)?)
                .ok_or(DemuxError::OffsetOverflow)?;
            if available[..3] != START_CODE_PREFIX {
                return Err(DemuxError::Malformed {
                    file_offset,
                    message: "expected program-stream start code",
                });
            }
            let code = available[3];
            if code == PROGRAM_END_CODE {
                if !file_offset.is_multiple_of(SECTOR_BYTES as u64) {
                    return Err(DemuxError::Malformed {
                        file_offset,
                        message: "program end is not at a sector boundary",
                    });
                }
                if available.len() < SECTOR_BYTES {
                    break;
                }
                push_event(
                    &mut events,
                    DemuxEvent::ProgramEnd { file_offset },
                    self.limits.max_events_per_push,
                )?;
                self.ended = true;
                consumed = self.buffer.len();
                break;
            }

            let extent = packet_extent(available, code, file_offset, self.limits.max_packet_bytes)?;
            let PacketExtent::Complete(packet_len) = extent else {
                break;
            };
            if code == PRIVATE_STREAM_1 || (0xE0..=0xEF).contains(&code) {
                let packet = &available[..packet_len];
                let (timing, payload) = pes_payload(packet, file_offset)?;
                if code == PRIVATE_STREAM_1 {
                    let audio = audio_packet(payload, timing, file_offset)?;
                    push_event(
                        &mut events,
                        DemuxEvent::Audio(audio),
                        self.limits.max_events_per_push,
                    )?;
                } else {
                    if let Some(header) = self.sequence.push(payload) {
                        push_event(
                            &mut events,
                            DemuxEvent::SequenceHeader(header),
                            self.limits.max_events_per_push,
                        )?;
                    }
                    let data = copy_bytes(payload)?;
                    push_event(
                        &mut events,
                        DemuxEvent::Video(VideoPacket {
                            stream_id: code,
                            file_offset,
                            timing,
                            data,
                        }),
                        self.limits.max_events_per_push,
                    )?;
                }
            }
            consumed = consumed
                .checked_add(packet_len)
                .ok_or(DemuxError::OffsetOverflow)?;
        }

        if consumed != 0 {
            self.buffer.copy_within(consumed.., 0);
            self.buffer.truncate(self.buffer.len() - consumed);
            self.buffer_offset = self
                .buffer_offset
                .checked_add(u64::try_from(consumed).map_err(|_| DemuxError::OffsetOverflow)?)
                .ok_or(DemuxError::OffsetOverflow)?;
        }
        Ok(events)
    }

    pub fn finish(&self) -> Result<(), DemuxError> {
        if self.ended {
            Ok(())
        } else if self.buffer.is_empty() {
            Err(DemuxError::MissingProgramEnd)
        } else {
            Err(DemuxError::UnexpectedEof {
                file_offset: self.buffer_offset,
                buffered: self.buffer.len(),
            })
        }
    }
}

fn packet_extent(
    available: &[u8],
    code: u8,
    file_offset: u64,
    packet_limit: usize,
) -> Result<PacketExtent, DemuxError> {
    if code == PACK_START_CODE {
        if available.len() < 14 {
            return Ok(PacketExtent::NeedMore);
        }
        if available[4] & 0xC0 != 0x40 {
            return Err(DemuxError::Malformed {
                file_offset,
                message: "unsupported pack-header form",
            });
        }
        let packet_len = 14 + usize::from(available[13] & 7);
        return bounded_extent(available, packet_len, packet_limit);
    }

    if !is_length_delimited_program_code(code) {
        return Err(DemuxError::Malformed {
            file_offset,
            message: "unexpected start code outside a PES packet",
        });
    }
    if available.len() < 6 {
        return Ok(PacketExtent::NeedMore);
    }
    let payload_len = usize::from(u16::from_be_bytes([available[4], available[5]]));
    if payload_len == 0 && (0xE0..=0xEF).contains(&code) {
        if let Some(next) = find_next_program_packet(&available[6..]) {
            let packet_len = 6 + next;
            return bounded_extent(available, packet_len, packet_limit);
        }
        if available.len() > packet_limit {
            return Err(DemuxError::PacketLimit {
                requested: available.len(),
                limit: packet_limit,
            });
        }
        return Ok(PacketExtent::NeedMore);
    }
    let packet_len = payload_len
        .checked_add(6)
        .ok_or(DemuxError::OffsetOverflow)?;
    bounded_extent(available, packet_len, packet_limit)
}

fn bounded_extent(
    available: &[u8],
    packet_len: usize,
    packet_limit: usize,
) -> Result<PacketExtent, DemuxError> {
    if packet_len > packet_limit {
        Err(DemuxError::PacketLimit {
            requested: packet_len,
            limit: packet_limit,
        })
    } else if available.len() < packet_len {
        Ok(PacketExtent::NeedMore)
    } else {
        Ok(PacketExtent::Complete(packet_len))
    }
}

fn is_length_delimited_program_code(code: u8) -> bool {
    matches!(code, 0xBB..=0xBF | 0xF0..=0xF2 | 0xF8 | 0xFF) || (0xC0..=0xEF).contains(&code)
}

fn find_next_program_packet(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|window| {
        window[..3] == START_CODE_PREFIX
            && (window[3] == PROGRAM_END_CODE
                || window[3] == PACK_START_CODE
                || is_length_delimited_program_code(window[3]))
    })
}

fn pes_payload(packet: &[u8], file_offset: u64) -> Result<(PacketTiming, &[u8]), DemuxError> {
    if packet.len() < 9 {
        return Err(DemuxError::Malformed {
            file_offset,
            message: "PES header is truncated",
        });
    }
    if packet[6] & 0xC0 != 0x80 {
        return Err(DemuxError::Malformed {
            file_offset,
            message: "unsupported PES header form",
        });
    }
    let header_data_len = usize::from(packet[8]);
    let payload_start = 9_usize
        .checked_add(header_data_len)
        .ok_or(DemuxError::OffsetOverflow)?;
    if payload_start > packet.len() {
        return Err(DemuxError::Malformed {
            file_offset,
            message: "PES optional header exceeds packet",
        });
    }

    let timestamp_mode = packet[7] >> 6;
    let timing = match timestamp_mode {
        0 => PacketTiming::default(),
        2 => {
            if header_data_len < 5 {
                return Err(DemuxError::Malformed {
                    file_offset,
                    message: "PES PTS flag has no timestamp",
                });
            }
            PacketTiming {
                pts: Some(parse_timestamp(&packet[9..14], 2, file_offset)?),
                dts: None,
            }
        }
        3 => {
            if header_data_len < 10 {
                return Err(DemuxError::Malformed {
                    file_offset,
                    message: "PES PTS/DTS flags have no timestamps",
                });
            }
            PacketTiming {
                pts: Some(parse_timestamp(&packet[9..14], 3, file_offset)?),
                dts: Some(parse_timestamp(&packet[14..19], 1, file_offset)?),
            }
        }
        _ => {
            return Err(DemuxError::Malformed {
                file_offset,
                message: "reserved PES timestamp mode",
            });
        }
    };
    Ok((timing, &packet[payload_start..]))
}

fn parse_timestamp(
    bytes: &[u8],
    prefix: u8,
    file_offset: u64,
) -> Result<Timestamp90Khz, DemuxError> {
    if bytes.len() < 5
        || bytes[0] >> 4 != prefix
        || bytes[0] & 1 == 0
        || bytes[2] & 1 == 0
        || bytes[4] & 1 == 0
    {
        return Err(DemuxError::Malformed {
            file_offset,
            message: "invalid PES timestamp marker",
        });
    }
    let value = (u64::from((bytes[0] >> 1) & 7) << 30)
        | (u64::from(bytes[1]) << 22)
        | (u64::from(bytes[2] >> 1) << 15)
        | (u64::from(bytes[3]) << 7)
        | u64::from(bytes[4] >> 1);
    Ok(Timestamp90Khz(value))
}

fn audio_packet(
    payload: &[u8],
    timing: PacketTiming,
    file_offset: u64,
) -> Result<AudioPacket, DemuxError> {
    if payload.len() < 4 {
        return Err(DemuxError::Malformed {
            file_offset,
            message: "private audio packet has no four-byte selector",
        });
    }

    let data = copy_bytes(&payload[4..])?;
    if payload[..4] == PCM_TAG {
        Ok(AudioPacket::Pcm {
            file_offset,
            timing,
            data,
        })
    } else if payload[..4] == SAC_TAG {
        Ok(AudioPacket::Sac {
            file_offset,
            timing,
            data,
        })
    } else {
        Err(DemuxError::Malformed {
            file_offset,
            message: "unknown private audio selector",
        })
    }
}

fn copy_bytes(source: &[u8]) -> Result<Vec<u8>, DemuxError> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(source.len())
        .map_err(|_| DemuxError::Allocation)?;
    copy.extend_from_slice(source);
    Ok(copy)
}

fn push_event(
    events: &mut Vec<DemuxEvent>,
    event: DemuxEvent,
    limit: usize,
) -> Result<(), DemuxError> {
    if events.len() >= limit {
        return Err(DemuxError::EventLimit { limit });
    }
    events.try_reserve(1).map_err(|_| DemuxError::Allocation)?;
    events.push(event);
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/pss/tests.rs"]
mod tests;
