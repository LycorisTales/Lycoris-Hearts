//! SEQW containers: sequence banks, WAV instrument and zone tables, ADPCM sample extents, and
//! datacenter sound indexes. Sequence events follow the status, variable-length delay, optional
//! gate and data layout. Raw header fields remain available alongside interpreted fields.
//!
//! Audio decoding is separate. Instrument::offset, Instrument::bytes and Zone::sample expose
//! bounded extents to codecs. Offsets and allocation counts are checked; unknown words, gaps and
//! trailing bytes are preserved for exact reconstruction.
use crate::{
    kods::Kods,
    reader::{ReadError, Reader},
    slz,
    source::AssetSource,
};
use lycoris_core::DiskIndex;
use serde::Serialize;
use std::{io, ops::Range};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn bad_range(error: ReadError) -> io::Error {
    invalid(&error.to_string())
}

pub const SEQW_MAGIC: &[u8; 4] = b"SEQW";
pub const WAV_MAGIC: &[u8; 4] = b"WAV ";
/// `Csd_ sub_004A04` `0x004BFC`: the bank pointer the EE hands the IOP.
pub const SEQUENCE_BANK_OFFSET: usize = 0x20;
/// The word at the bank pointer that selects the offset-table shape.
pub const INDEXED_SENTINEL: u32 = 0xffff_ffff;
/// Instrument records start here, relative to the `WAV ` block.
pub const INSTRUMENT_TABLE_OFFSET: usize = 0x20;
/// The smallest instrument record the legacy walk accepts: one zone, no
/// articulation. `+0x14` — the zone's sample field — is inside it.
pub const MIN_INSTRUMENT_BYTES: usize = 0x1c;
/// `Csm_ sub_002FA8` reads a zone through `ZONE_BYTES` of header.
pub const ZONE_BYTES: usize = 0x14;
/// `Csm_`'s default articulation, legacy `.rodata 0x57E8`: ADSR1, ADSR2 and the
/// `level | pan << 8` word. Used by every zone whose `+0x02` link is zero.
pub const DEFAULT_ARTICULATION: (u16, u16, u32) = (0x053f, 0x5fc3, 0x0000_407f);
/// `Csd_ sub_004A04`: one sequence tick per 1/60 s at this tempo.
pub const TEMPO_REFERENCE: u8 = 75;

/// A container declaring more instrument records than this is refused.
pub const MAX_INSTRUMENTS: usize = 65536;
/// Zones walked from one instrument record before the walk is refused.
pub const MAX_ZONES: usize = 4096;
/// Sequence ids walked in an unindexed bank before the walk is refused.
pub const MAX_SEQUENCE_IDS: usize = 65536;
/// Events decoded from one track before decoding stops and reports truncation.
pub const MAX_TRACK_COMMANDS: usize = 65536;
/// Bytes accepted in one variable-length quantity. The driver has no limit; the
/// legacy `read_vlq` stops at four, and no shipped track reaches even that.
pub const MAX_VLQ_BYTES: usize = 5;

fn byte(reader: Reader<'_>, offset: usize) -> io::Result<u8> {
    Ok(reader.array::<1>(offset).map_err(bad_range)?[0])
}
fn signed_byte(reader: Reader<'_>, offset: usize) -> io::Result<i8> {
    Ok(byte(reader, offset)? as i8)
}
fn signed_half(reader: Reader<'_>, offset: usize) -> io::Result<i16> {
    Ok(reader.u16(offset).map_err(bad_range)? as i16)
}
fn as_usize(value: u32, what: &str) -> io::Result<usize> {
    usize::try_from(value).map_err(|_| invalid(what))
}

/// The 0x20-byte container header. Field names at `+0x08` and `+0x0C` are the
/// legacy inspector's; the engine only uses `+0x04` and the bank at `+0x20`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Header {
    pub wav_offset: u32,
    /// Legacy "table end".
    pub table_end: u32,
    /// Legacy "sequence start".
    pub sequence_start: u32,
    pub unknown_10: u32,
    pub wave_data_size: u32,
    pub sequence_id: u32,
    pub unknown_1c: u32,
}

/// The 0x20-byte `WAV ` block header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct WavHeader {
    pub offset: usize,
    pub block_size: u32,
    /// ADPCM starts at `offset + header_size`.
    pub header_size: u32,
    /// Bytes of instrument-record table after `+0x20`. The legacy inspector
    /// calls this `sequence_start`; `SeqwBank.programs` bounds its record walk
    /// with it while the inspector bounds it with the ADPCM offset instead.
    pub record_table_size: u32,
    pub data_size_1: u32,
    /// The stored ADPCM area, the one every extent is bounded by.
    pub data_size_2: u32,
    pub entry_counts: u32,
    pub unknown_1c: u32,
}

impl WavHeader {
    pub fn entry_count_low(self) -> usize {
        (self.entry_counts & 0xffff) as usize
    }
    pub fn entry_count_high(self) -> usize {
        (self.entry_counts >> 16) as usize
    }
}

/// One `WAV ` instrument record: a program number and its zone list, plus the
/// ADPCM extent the record's first zone addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Instrument {
    /// Position in the stored record order.
    pub index: usize,
    /// Byte offset of the record inside the container.
    pub record_offset: usize,
    /// Record size in bytes, from `+0x00`.
    pub record_bytes: usize,
    /// `+0x02`: the program a `C0` event plus controller `0x20` selects.
    pub program: u16,
    /// `+0x14`, i.e. zone 0's sample field: an offset inside the ADPCM area.
    pub adpcm_relative: u32,
    /// The same offset resolved against the container.
    pub offset: usize,
    /// Derived: no field holds it, so it runs to the next strictly greater
    /// stored offset, or to the end of the area. Aliases share an extent.
    pub bytes: usize,
}

/// One zone of one instrument — the region a note actually plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Zone {
    /// Position in this instrument's zone chain.
    pub index: usize,
    /// Byte offset of the zone body.
    pub offset: usize,
    /// `+0x00` signed link to the next zone; `<= 0` ends the chain.
    pub next_link: i16,
    /// `+0x02` signed link to the articulation; 0 selects the module default.
    pub articulation_link: i16,
    /// `+0x04`: bit 7 answers status `0x91`, bit 6 zone portamento, bits 0..1
    /// the velocity curve.
    pub flags: u8,
    /// `+0x05..+0x08`, preserved: no engine read is known for these.
    pub unknown_05: [u8; 3],
    pub note_low: u8,
    pub note_high: u8,
    pub velocity_low: u8,
    pub velocity_high: u8,
    pub volume_left: u8,
    pub volume_right: u8,
    /// `+0x0E` signed semitones.
    pub coarse: i8,
    /// `+0x0F` signed 1/64 semitone.
    pub fine: i8,
    /// `+0x10`: the sample's offset inside the ADPCM area.
    pub sample: u32,
    /// The same offset resolved against the container, when it is inside it.
    pub sample_offset: Option<usize>,
    pub articulation: Articulation,
}

impl Zone {
    /// Status `0x91` — a gate-zero note — selects zones with bit 7 set.
    pub fn alternate(self) -> bool {
        self.flags & 0x80 != 0
    }
    pub fn zone_portamento(self) -> bool {
        self.flags & 0x40 != 0
    }
    pub fn velocity_curve(self) -> u8 {
        self.flags & 0x03
    }
    pub fn contains(self, note: u8, velocity: u8, alternate: bool) -> bool {
        self.note_low <= note
            && note <= self.note_high
            && self.velocity_low <= velocity
            && velocity <= self.velocity_high
            && self.alternate() == alternate
    }
}

/// A zone's articulation: the two SPU2 ADSR registers and the level/pan word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Articulation {
    /// `None` when the zone's link is zero and the module default applies.
    pub offset: Option<usize>,
    /// `+0x00` raw, written to SPU2 voice register 6.
    pub adsr1: u16,
    /// `+0x02` raw, written to SPU2 voice register 8.
    pub adsr2: u16,
    /// `+0x04` raw.
    pub level_word: u32,
    pub level: u8,
    pub pan: u8,
    /// `level_word >> 16`, preserved: no engine read is known for it.
    pub unknown_level_high: u16,
    /// `+0x08`, read by `Csm_ 000794/0010F8`. `None` when unreadable.
    pub portamento_time: Option<u8>,
    /// `+0x0C` signed link to a level modulation list (legacy keep-SE §5.6).
    pub level_modulation_link: Option<i16>,
    /// `+0x10` signed link to a pan modulation list.
    pub pan_modulation_link: Option<i16>,
    /// The two registers split into their SPU2 fields.
    pub adsr: Adsr,
}

impl Articulation {
    /// The module default, for a zone whose articulation link is zero.
    pub fn module_default() -> Self {
        let (adsr1, adsr2, level_word) = DEFAULT_ARTICULATION;
        Self {
            offset: None,
            adsr1,
            adsr2,
            level_word,
            level: (level_word & 0xff) as u8,
            pan: ((level_word >> 8) & 0xff) as u8,
            unknown_level_high: (level_word >> 16) as u16,
            portamento_time: None,
            level_modulation_link: None,
            pan_modulation_link: None,
            adsr: Adsr::decode(adsr1, adsr2),
        }
    }
}

/// The SPU2 ADSR register pair split into its fields. The raw registers stay
/// on [`Articulation`]; this is a decode, never a replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Adsr {
    pub attack_mode: u8,
    pub attack_shift: u8,
    pub attack_step: u8,
    pub decay_shift: u8,
    /// `((adsr1 & 0xF) + 1) * 0x800`, the level decay falls to.
    pub sustain_level: u32,
    pub sustain_mode: u8,
    pub sustain_down: u8,
    pub sustain_shift: u8,
    pub sustain_step: u8,
    pub release_mode: u8,
    pub release_shift: u8,
}

impl Adsr {
    pub fn decode(adsr1: u16, adsr2: u16) -> Self {
        Self {
            attack_mode: ((adsr1 >> 15) & 1) as u8,
            attack_shift: ((adsr1 >> 10) & 0x1f) as u8,
            attack_step: ((adsr1 >> 8) & 3) as u8,
            decay_shift: ((adsr1 >> 4) & 0xf) as u8,
            sustain_level: (u32::from(adsr1 & 0xf) + 1) * 0x800,
            sustain_mode: ((adsr2 >> 15) & 1) as u8,
            sustain_down: ((adsr2 >> 14) & 1) as u8,
            sustain_shift: ((adsr2 >> 8) & 0x1f) as u8,
            sustain_step: ((adsr2 >> 6) & 3) as u8,
            release_mode: ((adsr2 >> 5) & 1) as u8,
            release_shift: (adsr2 & 0x1f) as u8,
        }
    }
}

/// One controller that edits an ADSR register through the track's keep/override
/// mask pair rather than writing the register directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AdsrController {
    pub controller: u8,
    /// 1 for ADSR1, 2 for ADSR2.
    pub word: u8,
    pub mask: u16,
    pub shift: u8,
}

/// The complete family, `Csm_` track record `+0x10..+0x17`.
pub const ADSR_CONTROLLERS: [AdsrController; 8] = [
    AdsrController {
        controller: 0x18,
        word: 1,
        mask: 0x7f00,
        shift: 8,
    },
    AdsrController {
        controller: 0x19,
        word: 1,
        mask: 0x00f0,
        shift: 4,
    },
    AdsrController {
        controller: 0x1a,
        word: 2,
        mask: 0x1fc0,
        shift: 6,
    },
    AdsrController {
        controller: 0x1b,
        word: 2,
        mask: 0x001f,
        shift: 0,
    },
    AdsrController {
        controller: 0x1c,
        word: 1,
        mask: 0x000f,
        shift: 0,
    },
    AdsrController {
        controller: 0x1d,
        word: 1,
        mask: 0x8000,
        shift: 15,
    },
    AdsrController {
        controller: 0x1e,
        word: 2,
        mask: 0xc000,
        shift: 14,
    },
    AdsrController {
        controller: 0x1f,
        word: 2,
        mask: 0x0020,
        shift: 5,
    },
];

/// A track's ADSR keep/override masks: `(zone.adsr & keep) | override`.
/// `Csm_ sub_002E30` `0x002E3C`-`0x002E6C` resets them on program select, which
/// is the behaviour the legacy KEEPSE control tests assert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct AdsrOverride {
    pub keep1: u16,
    pub keep2: u16,
    pub override1: u16,
    pub override2: u16,
}

impl Default for AdsrOverride {
    fn default() -> Self {
        Self {
            keep1: 0xffff,
            keep2: 0xffff,
            override1: 0,
            override2: 0,
        }
    }
}

impl AdsrOverride {
    /// Apply one controller write. Returns false for a controller outside the
    /// family, leaving the masks untouched.
    pub fn write(&mut self, controller: u8, value: u8) -> bool {
        let Some(field) = ADSR_CONTROLLERS
            .iter()
            .find(|field| field.controller == controller)
        else {
            return false;
        };
        let raw = (u16::from(value) << field.shift) & field.mask;
        let (keep, over) = if field.word == 1 {
            (&mut self.keep1, &mut self.override1)
        } else {
            (&mut self.keep2, &mut self.override2)
        };
        *keep &= !field.mask;
        *over = (*over & !field.mask) | raw;
        true
    }
    /// What a `C0` program select does to the pair.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// The register pair a note-on installs for one zone.
    pub fn apply(self, adsr1: u16, adsr2: u16) -> (u16, u16) {
        (
            (adsr1 & self.keep1) | self.override1,
            (adsr2 & self.keep2) | self.override2,
        )
    }
}

/// The shape of the sequence bank at `SEQW+0x20`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SequenceBank {
    pub base: usize,

    pub indexed: bool,
    pub id_count: usize,
}

/// One sequence record: the 12-byte header `Csd_ sub_004A04` copies into the
/// sequence slot, plus its track offsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SequenceRecord {
    pub id: usize,
    pub offset: usize,
    /// `+0x00`, the link for the unindexed walk.
    pub size: usize,
    /// `+0x04`: the record's own id in the keep-SE bank.
    pub field_04: u16,
    /// `+0x06`: the type used for same-type polyphony and the EE status report.
    pub field_06: u16,
    /// `+0x08`: voice-stealing priority.
    pub field_08: u8,
    pub track_count: u8,
    pub tempo: u8,
    /// `+0x0B` raw; 1 makes a note's gate its own delay.
    pub gate_mode: u8,
    /// Absolute offsets, from the u32s at `+0x0C` relative to `+0x0C`.
    pub track_offsets: Vec<usize>,
    pub end: usize,
}

impl SequenceRecord {
    pub fn gate_is_delta(&self) -> bool {
        self.gate_mode == 1
    }
    /// A zero relative offset names no stream: `Csd_` PlaySe 0x004DC4 leaves
    /// the track pointer null, so the interpreter never reads it.
    pub fn track_absent(&self, index: usize) -> bool {
        self.track_offsets.get(index) == Some(&(self.offset + 0x0c))
    }
}

/// One decoded event of one track. `offset`/`size` bound the exact stored bytes
/// so a caller can preserve them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Command {
    pub offset: usize,
    pub size: usize,
    pub status: u8,
    /// The wait **after** this event, in sequence ticks.
    pub delay: u32,
    pub kind: CommandKind,
}

impl Command {
    pub fn range(&self) -> Range<usize> {
        self.offset..self.offset.saturating_add(self.size)
    }
}

/// `Csd_ sub_0007BC`'s event grammar. A status below `0x80` is a note whose
/// number is the status itself; everything else takes two data bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CommandKind {
    /// `status < 0x80`. Velocity 0 is a note off; gate 0 becomes status `0x91`.
    GatedNote {
        note: u8,
        gate: u32,
        velocity: u8,
    },
    /// `0x80`.
    NoteOff {
        note: u8,
        velocity: u8,
    },
    /// `0x90`/`0x91`; `velocity == 0` is also a note off.
    NoteOn {
        note: u8,
        velocity: u8,
        alternate: bool,
    },
    /// `0xA0`, dispatched at `Csm_ 0x002DD0`; no record in the resident bank
    /// uses it.
    Aftertouch {
        data1: u8,
        data2: u8,
    },
    /// `0xB0`. Controllers `0x7A..0x7F` never reach `Csm_`.
    Control {
        controller: u8,
        value: u8,
        sequencer: Option<Sequencer>,
    },
    /// `0xC0`: `((d2 & 0x7F) << 7) | (d1 & 0x7F)` into the low bits of the
    /// track's program word, and the ADSR masks reset.
    ProgramChange {
        data1: u8,
        data2: u8,
        program: u16,
    },
    /// `0xD0`; `Csm_ 0x002928` takes the first data byte, masked to 7 bits.
    ChannelPressure {
        data1: u8,
        data2: u8,
    },
    /// `0xE0` pitch bend, `0xE1` the `p8` pitch offset; both signed 16.
    PitchBend {
        value: i16,
    },
    PitchOffset {
        value: i16,
    },
    /// `0xF0..0xFF`: two data bytes and the wait cleared.
    System {
        data1: u8,
        data2: u8,
    },
}

/// The six controllers `Csd_` handles itself, `.rodata 0x5B30`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sequencer {
    /// `0x7A`: retime, `[seq+0x18] = tempo * (value << 10) / 75`.
    Retime,
    /// `0x7B`: the gate-humanising input.
    GateHumanise,
    /// `0x7C`: push the pc, four deep.
    LoopStart,
    /// `0x7D`: iteration count; 0 loops for ever.
    LoopEnd,
    /// `0x7E`: bump a counter.
    Counter,
    /// `0x7F`: end of track.
    EndOfTrack,
}

impl Sequencer {
    pub fn from_controller(controller: u8) -> Option<Self> {
        Some(match controller {
            0x7a => Self::Retime,
            0x7b => Self::GateHumanise,
            0x7c => Self::LoopStart,
            0x7d => Self::LoopEnd,
            0x7e => Self::Counter,
            0x7f => Self::EndOfTrack,
            _ => return None,
        })
    }
}

/// One decoded track. `span` is the stored byte range attributed to it, so a
/// caller can keep the bytes even where decoding stopped early.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Track {
    pub index: usize,
    pub offset: usize,
    /// Last byte the decode consumed, exclusive.
    pub decoded_end: usize,
    /// Offset to the next track offset above this one, or the record end.
    pub span_end: usize,
    /// True when an explicit `B0 .. 7F` end-of-track was reached.
    pub ended: bool,
    /// True when the record end or a cap stopped the decode first.
    pub truncated: bool,
    pub commands: Vec<Command>,
}

/// The five contiguous raw sections of a valid layout. Concatenating them in order reproduces the whole file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sections {
    /// `[0, wav_offset)`: the container header, the bank and every sequence.
    pub sequence_area: Range<usize>,
    /// `[wav_offset, adpcm_offset)`: the `WAV ` header and instrument records.
    pub wav_header: Range<usize>,
    /// `[adpcm_offset, adpcm_offset + data_size_2)`.
    pub wave_adpcm: Range<usize>,
    /// Between the declared ADPCM area and the declared block end.
    pub wave_padding: Range<usize>,
    /// Everything past the declared block end.
    pub trailing: Range<usize>,
}

impl Sections {
    /// The sections in file order.
    pub fn all(&self) -> [Range<usize>; 5] {
        [
            self.sequence_area.clone(),
            self.wav_header.clone(),
            self.wave_adpcm.clone(),
            self.wave_padding.clone(),
            self.trailing.clone(),
        ]
    }
    /// True when the five sections are contiguous and cover `length` exactly.
    pub fn covers(&self, length: usize) -> bool {
        let mut cursor = 0;
        for range in self.all() {
            if range.start != cursor || range.end < range.start {
                return false;
            }
            cursor = range.end;
        }
        cursor == length
    }
}

/// A parsed SEQW container.
///
/// Construction validates only what the container level guarantees: both
/// magics, the ADPCM extent and the instrument-record walk. The sequence bank,
/// the zone chains and the track events are decoded on demand, so a container
/// whose sequence area is unreadable still yields its instruments — which is
/// what the ADPCM corpus sweep depends on.
#[derive(Debug, Clone)]
pub struct Seqw<'a> {
    data: &'a [u8],
    header: Header,
    wav: WavHeader,
    adpcm_offset: usize,
    adpcm_bytes: usize,
    block_end: usize,
    instruments: Vec<Instrument>,
}

impl<'a> Seqw<'a> {
    pub fn parse(data: &'a [u8]) -> io::Result<Self> {
        let reader = Reader::new(data);
        if reader.bytes(0, 4).map_err(bad_range)? != SEQW_MAGIC {
            return Err(invalid("not a SEQW container"));
        }
        let header = Header {
            wav_offset: reader.u32(0x04).map_err(bad_range)?,
            table_end: reader.u32(0x08).map_err(bad_range)?,
            sequence_start: reader.u32(0x0c).map_err(bad_range)?,
            unknown_10: reader.u32(0x10).map_err(bad_range)?,
            wave_data_size: reader.u32(0x14).map_err(bad_range)?,
            sequence_id: reader.u32(0x18).map_err(bad_range)?,
            unknown_1c: reader.u32(0x1c).map_err(bad_range)?,
        };
        let wav_offset = as_usize(header.wav_offset, "SEQW WAV offset exceeds address space")?;
        if reader.bytes(wav_offset, 4).map_err(bad_range)? != WAV_MAGIC {
            return Err(invalid("SEQW WAV block missing at its stated offset"));
        }
        let field = |offset: usize| -> io::Result<u32> {
            reader
                .u32(wav_offset.saturating_add(offset))
                .map_err(bad_range)
        };
        let wav = WavHeader {
            offset: wav_offset,
            block_size: field(0x04)?,
            header_size: field(0x08)?,
            record_table_size: field(0x0c)?,
            data_size_1: field(0x10)?,
            data_size_2: field(0x14)?,
            entry_counts: field(0x18)?,
            unknown_1c: field(0x1c)?,
        };
        let header_bytes = as_usize(wav.header_size, "SEQW field exceeds address space")?;
        let adpcm_bytes = as_usize(wav.data_size_2, "SEQW field exceeds address space")?;
        let adpcm_offset = wav_offset
            .checked_add(header_bytes)
            .ok_or_else(|| invalid("SEQW ADPCM offset overflow"))?;
        let area_end = adpcm_offset
            .checked_add(adpcm_bytes)
            .ok_or_else(|| invalid("SEQW ADPCM area runs past the container"))?;
        if area_end > data.len() {
            return Err(invalid("SEQW ADPCM area runs past the container"));
        }
        let declared = wav.entry_count_low();
        if declared > MAX_INSTRUMENTS {
            return Err(invalid("SEQW declares more sample records than allowed"));
        }
        // The declared block end is advisory: it is clamped into the file so
        // the raw sections stay a partition even for a short final block.
        let block_end = wav_offset
            .checked_add(as_usize(
                wav.block_size,
                "SEQW block size exceeds address space",
            )?)
            .unwrap_or(data.len())
            .clamp(area_end, data.len());

        let mut instruments = Vec::new();
        let limit = adpcm_offset;
        let mut cursor = wav_offset
            .checked_add(INSTRUMENT_TABLE_OFFSET)
            .ok_or_else(|| invalid("SEQW record cursor overflow"))?;
        while cursor + 4 <= limit && instruments.len() < MAX_INSTRUMENTS {
            // A declared count of zero means "walk until a record stops being
            // one", which is what the legacy walk does.
            if declared != 0 && instruments.len() >= declared {
                break;
            }
            let size = usize::from(reader.u16(cursor).map_err(bad_range)?);
            // The legacy walk stops rather than failing on a malformed record;
            // records already read stay valid, so keep that and report the count.
            if size < MIN_INSTRUMENT_BYTES || cursor.checked_add(size).is_none_or(|end| end > limit)
            {
                break;
            }
            let program = reader.u16(cursor + 0x02).map_err(bad_range)?;
            let relative = reader.u32(cursor + 0x14).map_err(bad_range)?;
            let offset = adpcm_offset.saturating_add(as_usize(
                relative,
                "SEQW record offset exceeds address space",
            )?);
            instruments.push(Instrument {
                index: instruments.len(),
                record_offset: cursor,
                record_bytes: size,
                program,
                adpcm_relative: relative,
                offset,
                bytes: 0,
            });
            cursor += size;
        }
        let mut order: Vec<usize> = (0..instruments.len())
            .filter(|&index| instruments[index].offset < area_end)
            .collect();
        order.sort_by_key(|&index| (instruments[index].offset, index));
        // One reverse pass, so a container full of identical offsets stays
        // linear. Records sharing an offset are aliases and share an extent.
        let mut boundary = area_end;
        let mut previous = None;
        for &index in order.iter().rev() {
            let start = instruments[index].offset;
            if previous.is_none_or(|offset| start < offset) {
                boundary = previous.unwrap_or(area_end);
                previous = Some(start);
            }
            instruments[index].bytes = boundary.saturating_sub(start);
        }
        Ok(Self {
            data,
            header,
            wav,
            adpcm_offset,
            adpcm_bytes,
            block_end,
            instruments,
        })
    }

    pub fn data(&self) -> &'a [u8] {
        self.data
    }
    pub fn header(&self) -> Header {
        self.header
    }
    pub fn wav(&self) -> WavHeader {
        self.wav
    }
    pub fn wav_offset(&self) -> usize {
        self.wav.offset
    }
    pub fn adpcm_offset(&self) -> usize {
        self.adpcm_offset
    }
    pub fn adpcm_bytes(&self) -> usize {
        self.adpcm_bytes
    }
    /// Records the `WAV ` header declares, which a truncated walk may not reach.
    pub fn declared_instruments(&self) -> usize {
        self.wav.entry_count_low()
    }
    pub fn instruments(&self) -> &[Instrument] {
        &self.instruments
    }
    /// The `WAV ` record-table end the engine walk uses (`WAV +0x0C`), against
    /// the ADPCM offset the inspector uses. They agree on shipped data; the
    /// corpus report counts any container where they do not.
    pub fn record_table_end(&self) -> Option<usize> {
        self.wav
            .offset
            .checked_add(INSTRUMENT_TABLE_OFFSET)?
            .checked_add(usize::try_from(self.wav.record_table_size).ok()?)
    }
    /// The whole stored ADPCM area, padding included.
    pub fn adpcm_area(&self) -> &'a [u8] {
        // The constructor proved this range is inside the buffer.
        self.data
            .get(self.adpcm_offset..self.adpcm_offset + self.adpcm_bytes)
            .unwrap_or_default()
    }
    /// One instrument's stored body. Aliases share a range.
    pub fn body(&self, index: usize) -> io::Result<&'a [u8]> {
        let record = self
            .instruments
            .get(index)
            .ok_or_else(|| invalid("SEQW sample record out of range"))?;
        self.data
            .get(record.offset..record.offset.saturating_add(record.bytes))
            .ok_or_else(|| invalid("SEQW sample body outside the container"))
    }
    /// Any checked byte range inside the container.
    pub fn bytes(&self, offset: usize, length: usize) -> io::Result<&'a [u8]> {
        Reader::new(self.data)
            .bytes(offset, length)
            .map_err(bad_range)
    }

    /// The five raw sections. They always partition the file exactly.
    pub fn sections(&self) -> Sections {
        let area_end = self.adpcm_offset + self.adpcm_bytes;
        Sections {
            sequence_area: 0..self.wav.offset,
            wav_header: self.wav.offset..self.adpcm_offset,
            wave_adpcm: self.adpcm_offset..area_end,
            wave_padding: area_end..self.block_end,
            trailing: self.block_end..self.data.len(),
        }
    }

    // --- zones -------------------------------------------------------------

    /// Walk one instrument's zone chain. `Csm_ sub_002FA8`: zones are linked by
    /// the signed halfword at `+0x00` and the chain ends at a zero word or a
    /// non-positive link.
    pub fn zones(&self, index: usize) -> io::Result<Vec<Zone>> {
        let record = self
            .instruments
            .get(index)
            .ok_or_else(|| invalid("SEQW instrument record out of range"))?;
        let reader = Reader::new(self.data);
        let mut zones = Vec::new();
        let mut cursor = record
            .record_offset
            .checked_add(4)
            .ok_or_else(|| invalid("SEQW zone cursor overflow"))?;
        while cursor
            .checked_add(ZONE_BYTES)
            .is_some_and(|e| e <= self.data.len())
        {
            if zones.len() >= MAX_ZONES {
                return Err(invalid("SEQW zone chain exceeds the walk limit"));
            }
            if reader.u32(cursor).map_err(bad_range)? == 0 {
                break;
            }
            let next_link = signed_half(reader, cursor)?;
            let articulation_link = signed_half(reader, cursor + 0x02)?;
            let articulation = self.articulation(cursor, next_link, articulation_link)?;
            let sample = reader.u32(cursor + 0x10).map_err(bad_range)?;
            let sample_offset = usize::try_from(sample)
                .ok()
                .and_then(|value| self.adpcm_offset.checked_add(value))
                .filter(|offset| *offset < self.adpcm_offset + self.adpcm_bytes);
            zones.push(Zone {
                index: zones.len(),
                offset: cursor,
                next_link,
                articulation_link,
                flags: byte(reader, cursor + 0x04)?,
                unknown_05: reader.array::<3>(cursor + 0x05).map_err(bad_range)?,
                note_low: byte(reader, cursor + 0x08)?,
                note_high: byte(reader, cursor + 0x09)?,
                velocity_low: byte(reader, cursor + 0x0a)?,
                velocity_high: byte(reader, cursor + 0x0b)?,
                volume_left: byte(reader, cursor + 0x0c)?,
                volume_right: byte(reader, cursor + 0x0d)?,
                coarse: signed_byte(reader, cursor + 0x0e)?,
                fine: signed_byte(reader, cursor + 0x0f)?,
                sample,
                sample_offset,
                articulation,
            });
            if next_link <= 0 {
                break;
            }
            cursor = cursor
                .checked_add(usize::from(next_link.unsigned_abs()))
                .ok_or_else(|| invalid("SEQW zone link overflow"))?;
        }
        Ok(zones)
    }

    /// `Csm_ sub_003064` `0x0032BC`: the articulation is `zone + zone[0] - zone[2]`,
    /// or the module default when `zone[2]` is zero.
    fn articulation(&self, zone: usize, next: i16, link: i16) -> io::Result<Articulation> {
        if link == 0 {
            return Ok(Articulation::module_default());
        }
        let offset = isize::try_from(zone)
            .ok()
            .and_then(|base| base.checked_add(isize::from(next)))
            .and_then(|base| base.checked_sub(isize::from(link)))
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| invalid("SEQW articulation link leaves the container"))?;
        let reader = Reader::new(self.data);
        let adsr1 = reader.u16(offset).map_err(bad_range)?;
        let adsr2 = reader.u16(offset + 0x02).map_err(bad_range)?;
        let level_word = reader.u32(offset + 0x04).map_err(bad_range)?;
        Ok(Articulation {
            offset: Some(offset),
            adsr1,
            adsr2,
            level_word,
            level: (level_word & 0xff) as u8,
            pan: ((level_word >> 8) & 0xff) as u8,
            unknown_level_high: (level_word >> 16) as u16,
            portamento_time: byte(reader, offset + 0x08).ok(),
            level_modulation_link: signed_half(reader, offset + 0x0c).ok(),
            pan_modulation_link: signed_half(reader, offset + 0x10).ok(),
            adsr: Adsr::decode(adsr1, adsr2),
        })
    }

    /// program number -> the first record declaring it, in stored order.
    /// `Csm_ sub_002E30` compares the halfword at `record+0x02`; the first
    /// match wins, so a duplicated program is unreachable.
    pub fn program(&self, program: u16) -> Option<&Instrument> {
        self.instruments
            .iter()
            .find(|record| record.program == program)
    }

    // --- sequences ---------------------------------------------------------

    /// The bank at `SEQW+0x20` and its id count.
    pub fn sequence_bank(&self) -> io::Result<SequenceBank> {
        let reader = Reader::new(self.data);
        let base = SEQUENCE_BANK_OFFSET;
        let indexed = reader.u32(base).map_err(bad_range)? == INDEXED_SENTINEL;
        let id_count = if indexed {
            let first = reader.u32(base + 4).map_err(bad_range)?;
            if first < 4 || first % 4 != 0 {
                return Err(invalid(
                    "SEQW sequence offset table has no usable first entry",
                ));
            }
            let count = (first as usize - 4) / 4;
            if count > MAX_SEQUENCE_IDS {
                return Err(invalid("SEQW declares more sequence ids than allowed"));
            }
            count
        } else {
            let mut count = 0usize;
            let mut cursor = base;
            while cursor + 4 <= self.wav.offset {
                let size = as_usize(
                    reader.u32(cursor).map_err(bad_range)?,
                    "SEQW record size exceeds address space",
                )?;
                if size == 0 {
                    break;
                }
                count += 1;
                if count > MAX_SEQUENCE_IDS {
                    return Err(invalid("SEQW declares more sequence ids than allowed"));
                }
                cursor = cursor
                    .checked_add(size)
                    .ok_or_else(|| invalid("SEQW record walk overflow"))?;
            }
            count
        };
        Ok(SequenceBank {
            base,
            indexed,
            id_count,
        })
    }

    /// One sequence record's header and track offsets.
    pub fn sequence_record(&self, id: usize) -> io::Result<SequenceRecord> {
        let bank = self.sequence_bank()?;
        if id >= bank.id_count {
            return Err(invalid("SEQW sound id outside the bank"));
        }
        let reader = Reader::new(self.data);
        let offset = if bank.indexed {
            let relative = as_usize(
                reader.u32(bank.base + 4 + id * 4).map_err(bad_range)?,
                "SEQW record offset exceeds address space",
            )?;
            bank.base
                .checked_add(relative)
                .ok_or_else(|| invalid("SEQW record offset overflow"))?
        } else {
            let mut cursor = bank.base;
            for _ in 0..id {
                let size = as_usize(
                    reader.u32(cursor).map_err(bad_range)?,
                    "SEQW record size exceeds address space",
                )?;
                if size == 0 {
                    return Err(invalid("SEQW record walk ended before the requested id"));
                }
                cursor = cursor
                    .checked_add(size)
                    .ok_or_else(|| invalid("SEQW record walk overflow"))?;
            }
            cursor
        };
        let size = as_usize(
            reader.u32(offset).map_err(bad_range)?,
            "SEQW record size exceeds address space",
        )?;
        let end = offset
            .checked_add(size)
            .filter(|end| *end <= self.wav.offset)
            .ok_or_else(|| invalid("SEQW sequence record runs past the sequence area"))?;
        let track_count = byte(reader, offset + 0x09)?;
        let base = offset
            .checked_add(0x0c)
            .ok_or_else(|| invalid("SEQW track table overflow"))?;
        let mut track_offsets = Vec::new();
        track_offsets
            .try_reserve_exact(usize::from(track_count))
            .map_err(io::Error::other)?;
        for index in 0..usize::from(track_count) {
            let relative = as_usize(
                reader.u32(base + index * 4).map_err(bad_range)?,
                "SEQW track offset exceeds address space",
            )?;
            let absolute = base
                .checked_add(relative)
                .filter(|value| *value < end)
                .ok_or_else(|| invalid("SEQW track offset leaves its record"))?;
            track_offsets.push(absolute);
        }
        Ok(SequenceRecord {
            id,
            offset,
            size,
            field_04: reader.u16(offset + 0x04).map_err(bad_range)?,
            field_06: reader.u16(offset + 0x06).map_err(bad_range)?,
            field_08: byte(reader, offset + 0x08)?,
            track_count,
            tempo: byte(reader, offset + 0x0a)?,
            gate_mode: byte(reader, offset + 0x0b)?,
            track_offsets,
            end,
        })
    }

    /// Decode one track's events. Decoding is linear from the track offset and
    /// stops at an explicit end-of-track, the record end, or the command cap;
    /// the loop and jump controllers are reported, never followed.
    pub fn track(&self, record: &SequenceRecord, index: usize) -> io::Result<Track> {
        let offset = *record
            .track_offsets
            .get(index)
            .ok_or_else(|| invalid("SEQW track index outside its record"))?;
        let span_end = record
            .track_offsets
            .iter()
            .copied()
            .filter(|value| *value > offset)
            .min()
            .unwrap_or(record.end)
            .min(record.end);
        let reader = Reader::new(self.data);
        let end = record.end;
        let mut cursor = offset;
        let mut commands = Vec::new();
        let mut ended = false;
        let mut truncated = false;
        while cursor < end {
            if commands.len() >= MAX_TRACK_COMMANDS {
                truncated = true;
                break;
            }
            let start = cursor;
            let status = byte(reader, cursor)?;
            cursor += 1;
            let Some(delay) = read_vlq(reader, &mut cursor, end)? else {
                truncated = true;
                break;
            };
            let kind = if status < 0x80 {
                let gate = if record.gate_is_delta() {
                    delay
                } else {
                    match read_vlq(reader, &mut cursor, end)? {
                        Some(value) => value,
                        None => {
                            truncated = true;
                            break;
                        }
                    }
                };
                if cursor >= end {
                    truncated = true;
                    break;
                }
                let velocity = byte(reader, cursor)?;
                cursor += 1;
                CommandKind::GatedNote {
                    note: status,
                    gate,
                    velocity,
                }
            } else {
                if cursor + 2 > end {
                    truncated = true;
                    break;
                }
                let data1 = byte(reader, cursor)?;
                let data2 = byte(reader, cursor + 1)?;
                cursor += 2;
                classify(status, data1, data2)
            };
            if let CommandKind::Control {
                sequencer: Some(Sequencer::EndOfTrack),
                ..
            } = kind
            {
                ended = true;
            }
            commands.push(Command {
                offset: start,
                size: cursor - start,
                status,
                delay,
                kind,
            });
            if ended {
                break;
            }
        }
        if !ended && !truncated && cursor >= end {
            truncated = true;
        }
        Ok(Track {
            index,
            offset,
            decoded_end: cursor,
            span_end,
            ended,
            truncated,
            commands,
        })
    }

    /// Inspect every 0xB0/0xC0 byte in a range. Payload bytes can match these markers, so this
    /// heuristic is not used for sequence decoding.
    pub fn status_scan(&self, range: Range<usize>) -> Vec<usize> {
        let Some(slice) = self.data.get(range.clone()) else {
            return Vec::new();
        };
        slice
            .iter()
            .enumerate()
            .filter(|(_, value)| **value == 0xb0 || **value == 0xc0)
            .map(|(index, _)| range.start + index)
            .collect()
    }
}

fn classify(status: u8, data1: u8, data2: u8) -> CommandKind {
    match status & 0xf0 {
        0x80 => CommandKind::NoteOff {
            note: data1 & 0x7f,
            velocity: data2,
        },
        0x90 if data2 == 0 => CommandKind::NoteOff {
            note: data1 & 0x7f,
            velocity: 0,
        },
        0x90 => CommandKind::NoteOn {
            note: data1 & 0x7f,
            velocity: data2,
            alternate: status == 0x91,
        },
        0xa0 => CommandKind::Aftertouch { data1, data2 },
        0xb0 => CommandKind::Control {
            controller: data1,
            value: data2,
            sequencer: Sequencer::from_controller(data1),
        },
        0xc0 => CommandKind::ProgramChange {
            data1,
            data2,
            program: (u16::from(data2 & 0x7f) << 7) | u16::from(data1 & 0x7f),
        },
        0xd0 => CommandKind::ChannelPressure { data1, data2 },
        0xe0 => {
            let value = ((u16::from(data1) << 8) | u16::from(data2)) as i16;
            if status == 0xe1 {
                CommandKind::PitchOffset { value }
            } else {
                CommandKind::PitchBend { value }
            }
        }
        _ => CommandKind::System { data1, data2 },
    }
}

/// `Csd_ 0x0008EC`: 7 bits a byte, the high bit continuing. `None` when the
/// quantity runs off the end of the record. The engine has no width limit;
/// [`MAX_VLQ_BYTES`] bounds it here and refuses anything wider.
fn read_vlq(reader: Reader<'_>, cursor: &mut usize, end: usize) -> io::Result<Option<u32>> {
    let mut value: u32 = 0;
    for index in 0..MAX_VLQ_BYTES {
        if *cursor >= end {
            return Ok(None);
        }
        let current = byte(reader, *cursor)?;
        *cursor += 1;
        value = value
            .checked_mul(128)
            .and_then(|value| value.checked_add(u32::from(current & 0x7f)))
            .ok_or_else(|| invalid("SEQW variable-length quantity overflows 32 bits"))?;
        if current & 0x80 == 0 {
            return Ok(Some(value));
        }
        if index + 1 == MAX_VLQ_BYTES {
            return Err(invalid("SEQW variable-length quantity exceeds five bytes"));
        }
    }
    Ok(None)
}

// --- the sound index -------------------------------------------------------

pub const DATACENTER_INDEX: u32 = 5;
/// `[this+8] + slot*4` is a byte offset into an array starting 8 bytes in.
pub const SOUND_SLOT_BIAS: usize = 2;

pub const KEEP_SE_DISK: u32 = 3;
/// `GetMapFileNumber`: map *n* is disk file *n* + 206.
pub const MAP_DISK_BASE: u32 = 206;
/// The map archive Kods slot holding the map's SEQW, uploaded as SE bank 8.
pub const MAP_SEQW_SLOT: usize = 9;
/// `GetMapFileNumber` rejects map ids at or above this.
pub const MAP_ID_LIMIT: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SoundKind {
    pub kind: u32,
    pub disk: u32,
    pub slot: usize,
    pub name: &'static str,
}

pub const SOUND_KINDS: [SoundKind; 6] = [
    SoundKind {
        kind: 0,
        disk: 0xb2,
        slot: 0x1d,
        name: "battle_voice_bank_0_5",
    },
    SoundKind {
        kind: 1,
        disk: 0xb1,
        slot: 0x1e,
        name: "se_bank_minus2",
    },
    SoundKind {
        kind: 2,
        disk: 0xb0,
        slot: 0x1f,
        name: "se_bank_minus3",
    },
    SoundKind {
        kind: 3,
        disk: 0xb4,
        slot: 0x20,
        name: "voice",
    },
    SoundKind {
        kind: 4,
        disk: 0xb3,
        slot: 0x1c,
        name: "battle_voice_bank_6",
    },
    SoundKind {
        kind: 5,
        disk: 0xbc,
        slot: 0x21,
        name: "event_se",
    },
];

/// The datacenter index file, held for the life of a sweep. Preparation-side:
/// never load or query this from a device callback.
pub struct SoundIndex {
    bytes: Vec<u8>,
}

impl SoundIndex {
    pub fn load(source: &dyn AssetSource, byte_limit: u64) -> io::Result<Self> {
        let disk = DiskIndex(DATACENTER_INDEX);
        let size = source.size(disk)?;
        if size > byte_limit {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "datacenter index exceeds byte budget",
            ));
        }
        let bytes = source.read_range(disk, 0, size)?;
        Kods::parse(&bytes, 0)?;
        Ok(Self { bytes })
    }

    /// One kind's alias table. `GetKodsIndexFromAlias` refuses a header without
    /// the second parallel table outright, and so does this.
    pub fn table(&self, kind: &SoundKind) -> io::Result<SoundTable<'_>> {
        let outer = Kods::parse(&self.bytes, 0)?;
        let entry = kind
            .slot
            .checked_sub(SOUND_SLOT_BIAS)
            .ok_or_else(|| invalid("sound kind slot below the entry bias"))?;
        if entry >= outer.count {
            return Err(invalid("datacenter index has no entry for this sound kind"));
        }
        let base = outer
            .internal_address(entry)?
            .ok_or_else(|| invalid("sound kind entry is an empty slot"))?;
        let table = Kods::parse(&self.bytes, base)?;
        if !table.has_second_table {
            return Err(invalid("sound kind header has no alias table"));
        }
        Ok(SoundTable {
            table,
            disk: DiskIndex(kind.disk),
        })
    }
}

/// One kind's parallel offset/alias tables. The last slot is a terminator.
#[derive(Debug, Clone, Copy)]
pub struct SoundTable<'a> {
    table: Kods<'a>,
    disk: DiskIndex,
}

impl SoundTable<'_> {
    pub fn disk(&self) -> DiskIndex {
        self.disk
    }
    /// Addressable aliases; the terminator slot is not one.
    pub fn len(&self) -> usize {
        self.table.count.saturating_sub(1)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn alias(&self, slot: usize) -> io::Result<u32> {
        if slot >= self.len() {
            return Err(invalid("sound alias slot is the terminator or beyond"));
        }
        self.table.raw(slot, true)
    }
    /// `GetKodsDataOffset`: the slot's byte range inside its disk file, bounded
    /// by that file's real length. `None` is an empty (sentinel) slot.
    pub fn span(&self, slot: usize, disk_bytes: u64) -> io::Result<Option<Range<u64>>> {
        if slot >= self.len() {
            return Err(invalid("sound alias slot is the terminator or beyond"));
        }
        self.table.external_span(slot, disk_bytes)
    }
    /// `GetKodsIndexFromAlias`: the scan is linear and the first match wins.
    pub fn slot_of(&self, alias: u32) -> io::Result<usize> {
        (0..self.len())
            .find(|&slot| self.alias(slot).is_ok_and(|value| value == alias))
            .ok_or_else(|| invalid("sound kind has no such alias"))
    }
}

/// The disk file holding one map's archive, or `None` for a rejected map id.
pub fn map_disk(map: u32) -> Option<u32> {
    (map < MAP_ID_LIMIT).then_some(map + MAP_DISK_BASE)
}

/// What one map archive's SEQW slot turned out to hold.
#[derive(Debug)]
pub enum MapSlot {
    /// No archive, no slot, or an empty one.
    Absent,
    /// Present but neither a SEQW nor a compressed block: map 0's archive is
    /// message data, not a map, and its slot 9 is not a sound bank.
    NotABank,
    Bank(Vec<u8>),
}

/// Read one map archive's SEQW attachment, decompressing it when stored so.
/// Preparation-side and bounded by `limit`; nothing here is written back.
pub fn map_bank(source: &dyn AssetSource, map: u32, limit: usize) -> io::Result<MapSlot> {
    let Some(disk) = map_disk(map).map(DiskIndex) else {
        return Ok(MapSlot::Absent);
    };
    let size = match source.size(disk) {
        Ok(0) => return Ok(MapSlot::Absent),
        Ok(size) => size,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(MapSlot::Absent),
        Err(error) => return Err(error),
    };
    if size > limit as u64 {
        return Err(io::Error::new(
            io::ErrorKind::OutOfMemory,
            "map archive exceeds byte budget",
        ));
    }
    let archive = source.read_range(disk, 0, size)?;
    map_bank_from_archive(&archive, limit)
}

/// Decode member9 from an already prepared map archive. This shares the exact
/// bounds and absent/invalid distinction with source-side sound preparation.
pub fn map_bank_from_archive(archive: &[u8], limit: usize) -> io::Result<MapSlot> {
    let kods = Kods::parse(archive, 0)?;
    if MAP_SEQW_SLOT >= kods.count {
        return Ok(MapSlot::Absent);
    }
    let Some(offset) = kods.internal_address(MAP_SEQW_SLOT)? else {
        return Ok(MapSlot::Absent);
    };
    let tail = archive
        .get(offset..)
        .ok_or_else(|| invalid("map SEQW slot outside the archive"))?;
    if tail.starts_with(SEQW_MAGIC) {
        if tail.len() > limit {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "map SEQW exceeds byte budget",
            ));
        }
        return Ok(MapSlot::Bank(tail.to_vec()));
    }
    // Attachments are stored as self-sized SLZ blocks; decode just this one.
    let Ok(header) = slz::Header::parse(tail) else {
        return Ok(MapSlot::NotABank);
    };
    let end = 16usize
        .checked_add(header.compressed_size as usize)
        .ok_or_else(|| invalid("map SEQW compressed extent overflow"))?;
    let payload = tail
        .get(16..end)
        .ok_or_else(|| invalid("truncated map SEQW attachment"))?;
    let mut scratch = Vec::new();
    let payload = if header.encrypted {
        scratch
            .try_reserve_exact(payload.len())
            .map_err(io::Error::other)?;
        scratch.extend_from_slice(payload);
        slz::decrypt(&mut scratch);
        &scratch
    } else {
        payload
    };
    let decoded = slz::decode_payload(payload, header.mode, header.raw_size as usize, limit)?;
    Ok(MapSlot::Bank(decoded))
}

#[cfg(test)]
#[path = "../tests/unit/seqw/tests.rs"]
mod tests;
