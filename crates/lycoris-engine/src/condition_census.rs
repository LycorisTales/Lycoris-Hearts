//! Static census of the condition forms shipped data asks
//! `CRadiScript::CheckCondition` (USA 2CA180) to answer.
//!
//! Retail reaches CheckCondition from Command01/02/04/05/0B (USA 2CDE24,
//! 2CDCE0, 2CD6FC, 2CD5D4, 2CD3D0) and from the RMF Jump callback
//! `CTalk::_CbJump` (USA 2F1608). This module finds those operands with the
//! interpreter's own decoders ([`crate::commands::flow`],
//! [`crate::message::packet::MessagePacket`]) and Command_02's own reads, and
//! names the handler path each one selects. Which paths the port answers is
//! [`ownership`]; the checked-in gaps are [`EXCEPTIONS`].
use crate::commands::{DecodedCommand, flow};
use lycoris_formats::evd::{ENTRY_OFFSET, Instruction, Script};
use std::io;

/// StepProcess (USA 0x2C59D0..0x2C5A54) never tests the count: the
/// stream-reading handlers see the words a short count leaves out.
fn stream_command(instruction: &Instruction<'_>, payload: &[u8]) -> io::Result<DecodedCommand> {
    let command = DecodedCommand::from_instruction(instruction)?;
    Ok(command.reading_stream(payload, flow::stream_words(command.opcode)))
}

/// Matches the static walks in `debug_block` and the CLI inspectors.
pub const DECODE_LIMIT: usize = 16 * 1024 * 1024;
pub const MARKER_LIMIT: usize = 4096;

/// The command that carried a condition.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum Carrier {
    /// An EVD command opcode (0x01, 0x02, 0x04, 0x05 or 0x0B).
    Command(u8),
    /// RMF record 0x0F/7 (dispatch 0x27), `CTalk::_CbJump`.
    MessageJump,
}

/// One condition operand found in shipped data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConditionSite {
    /// Byte offset of the carrying command (EVD payload) or record (packet).
    pub offset: usize,
    /// RMF packet index for a message jump.
    pub packet: Option<usize>,
    pub carrier: Carrier,
    /// The full condition id, invert bit included.
    pub id: u8,
    pub operand: u64,
    /// Inside a block only flag 8000 (debug builds) enters.
    pub debug_only: bool,
}

impl ConditionSite {
    #[must_use]
    pub fn form(&self) -> ConditionForm {
        ConditionForm::of(self.id, self.operand)
    }
}

/// What one script's linear walk found.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ScriptConditions {
    pub sites: Vec<ConditionSite>,
    pub commands: usize,
    /// Why the walk stopped early, when it did.
    pub stopped: Option<String>,
}

fn marker_table_offset(parsed: &lycoris_formats::evd::ScriptSlice<'_>) -> Option<usize> {
    usize::try_from(parsed.markers.table_word_offset)
        .ok()
        .and_then(|words| words.checked_mul(4))
        .filter(|offset| *offset >= ENTRY_OFFSET && *offset <= parsed.script.payload().len())
}

/// Every condition operand in one EVD payload, in command order.
///
/// The walk is the linear one `event_entry_census` and `debug_block` use: from
/// the entry to the marker table, one instruction at a time.
pub fn script_conditions(payload: &[u8]) -> io::Result<ScriptConditions> {
    let parsed = Script::parse_slice(payload, DECODE_LIMIT, MARKER_LIMIT)?;
    let end = marker_table_offset(&parsed).unwrap_or_else(|| parsed.script.payload().len());
    let script = parsed.script;
    let debug_blocks: Vec<(usize, usize)> =
        crate::debug_block::scan(payload, DECODE_LIMIT, MARKER_LIMIT)
            .map(|scan| {
                scan.gates
                    .iter()
                    .filter(|gate| gate.enters_when_set())
                    .filter_map(|gate| gate.block)
                    .collect()
            })
            .unwrap_or_default();
    // StepProcess (USA 0x2C59D0) reaches a command by falling through, by a
    // Command_02 jump (0x2CDD20) or through a marker. Past a command that
    // ends the slot the linear walk is in bytes the console only reaches
    // through one of those targets; bytes there that do not decode (a
    // following script, an orphaned marker table) end the walk without a
    // failure, since StepProcess never decodes them.
    let mut targets = std::collections::BTreeSet::new();
    for index in 0..script.marker_count() {
        if let Ok(Some(target)) = script.marker(index) {
            targets.insert(target);
        }
    }
    let mut reached = true;
    let mut out = ScriptConditions::default();
    let mut offset = ENTRY_OFFSET;
    while offset + 4 <= end {
        reached |= targets.contains(&offset);
        let instruction = match script.instruction(offset) {
            Ok(instruction) => instruction,
            Err(error) => {
                if reached {
                    out.stopped = Some(format!("offset {offset}: {error}"));
                }
                break;
            }
        };
        out.commands += 1;
        let debug_only = debug_blocks
            .iter()
            .any(|(start, stop)| offset >= *start && offset < *stop);
        let mut push = |id: u8, operand: u64| {
            out.sites.push(ConditionSite {
                offset,
                packet: None,
                carrier: Carrier::Command(instruction.opcode()),
                id,
                operand,
                debug_only,
            });
        };
        let decoded = match instruction.opcode() {
            // USA Command_02 reads word 0 through the cursor (2CDCAC) and the
            // condition pair when its top byte is set (2CDCC0/2CDCC4). The
            // target it stores (2CDCF0..2CDD20, a signed word displacement
            // from the cursor past those words) is only recorded here: the
            // walk is linear, and a target outside the script is the
            // interpreter's to refuse, not a read failure.
            0x02 => stream_command(&instruction, script.payload()).and_then(|command| {
                let control = command.word(0)?;
                let kind = (control >> 24) as u8;
                let base = offset as i64 + if kind == 0 { 8 } else { 16 };
                if let Ok(target) =
                    usize::try_from(base + i64::from((control << 8) as i32 >> 8) * 4)
                {
                    targets.insert(target);
                }
                Ok(if kind == 0 {
                    None
                } else {
                    Some((kind, command.condition_payload(1)?))
                })
            }),
            0x01 | 0x04 => stream_command(&instruction, script.payload())
                .and_then(|command| flow::start_script(&command))
                .map(|start| start.condition.map(|operand| (start.condition_id, operand))),
            0x05 => stream_command(&instruction, script.payload())
                .and_then(|command| flow::command_05(&command))
                .map(|end| end.condition.map(|operand| (end.condition_id, operand))),
            0x0b => stream_command(&instruction, script.payload())
                .and_then(|command| flow::command_0b(&command))
                .map(|stop| stop.condition.map(|operand| (stop.condition_id, operand))),
            _ => Ok(None),
        };
        // Command_00 (USA 0x2CE030) and an unconditional Command_05
        // (0x2CD5F8) stop the slot; an unconditional Command_02 never falls
        // through.
        let ends_slot = match instruction.opcode() {
            0x00 => true,
            0x05 => instruction.argument() == 0,
            0x02 => matches!(decoded, Ok(None)),
            _ => false,
        };
        match decoded {
            Ok(Some((id, operand))) => push(id, operand),
            Ok(None) => {}
            Err(error) if reached => {
                out.stopped = Some(format!(
                    "offset {offset} opcode {:#04x}: {error}",
                    instruction.opcode()
                ));
            }
            Err(_) => {}
        }
        let next = instruction.next_offset();
        if next <= offset {
            out.stopped = Some(format!("offset {offset}: cursor did not advance"));
            break;
        }
        if ends_slot {
            reached = false;
        }
        offset = next;
    }
    Ok(out)
}

/// Every RMF Jump condition in one message container (an RMF, or a block
/// that holds one after a prefix, as the talk runtime attaches it).
pub fn message_conditions(container: &[u8]) -> io::Result<Vec<ConditionSite>> {
    use crate::message::{layout::PageStyle, packet::MessagePacket};
    let Some(base) = lycoris_formats::rmf::find_magic(container) else {
        return Ok(Vec::new());
    };
    use lycoris_formats::rmf::{GlyphTable, Limits, Options, PacketEnd, Rmf, TableBase};
    let glyphs = GlyphTable::empty();
    // The layout choice of `message_asset_from_rmf` (USA order): the first
    // table base whose packets all validate. Older map RMFs (header version
    // 201..205) use the 0x14 base; the last packet ends where a map's local
    // glyph block begins.
    let mut chosen = None;
    let mut last_error = None;
    for table_base in [TableBase::English, TableBase::Japanese] {
        let options = Options {
            table_base,
            packet_end: PacketEnd::LocalGlyphBlock,
        };
        match Rmf::parse(&container[base..], options, Limits::default(), &glyphs) {
            Ok(rmf)
                if rmf.diagnostics.is_empty()
                    && rmf
                        .packets
                        .iter()
                        .all(|packet| packet.offset.is_none() || packet.body.is_some()) =>
            {
                chosen = Some(rmf);
                break;
            }
            Ok(_) => last_error = Some(io::Error::other("RMF packet table failed validation")),
            Err(error) => last_error = Some(error),
        }
    }
    let Some(rmf) = chosen else {
        return Err(last_error.unwrap_or_else(|| io::Error::other("RMF has no packet table")));
    };
    let mut out = Vec::new();
    for packet in &rmf.packets {
        if packet.offset.is_none() || packet.alias_of.is_some() {
            continue;
        }
        let parsed = MessagePacket::parse(packet.index, packet.raw, PageStyle::default(), 1 << 16)?;
        for token in &parsed.tokens {
            if token.dispatch() != Some(0x27) {
                continue;
            }
            // The same fields `TalkRuntime` hands to the interpreter.
            let read = |at| u64::from(token.half(at).unwrap_or(0));
            out.push(ConditionSite {
                offset: token.offset,
                packet: Some(packet.index),
                carrier: Carrier::MessageJump,
                id: token.byte(2).unwrap_or(0),
                operand: read(4) | (read(6) << 16) | (read(8) << 32) | (read(10) << 48),
                debug_only: false,
            });
        }
    }
    Ok(out)
}

/// One handler path: the base (`CheckCondition_NN`, NN = base in decimal)
/// and the operand field that selects a distinct arm inside it. `path` is
/// base-specific; [`ConditionForm::label`] spells it out.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ConditionForm {
    pub base: u8,
    pub path: u32,
}

/// `GetAbstractionStandPosNumber` (USA 2C7550) code classes: literal stand
/// (<1000), caller local (1000..1009), exit stand of the caller's land
/// (1010), caller float/angle slots (1011/1013), battle formation stand
/// (1012, flag 220 + step1 3B6DC0), out of range (>1013, returns -1).
const STAND_CLASSES: [&str; 7] = [
    "literal",
    "local",
    "land-exit",
    "slot-float",
    "battle-formation",
    "slot-angle",
    "invalid",
];
const STAND_BATTLE: u32 = 4;

fn stand_class(code: u32) -> u32 {
    match code {
        0..1000 => 0,
        1000..=1009 => 1,
        1010 => 2,
        1011 => 3,
        1012 => STAND_BATTLE,
        1013 => 5,
        _ => 6,
    }
}

impl ConditionForm {
    #[must_use]
    pub const fn new(base: u8, path: u32) -> Self {
        Self { base, path }
    }

    #[must_use]
    pub fn of(id: u8, operand: u64) -> Self {
        let base = id & 0x7f;
        let word0 = operand as u32;
        let word1 = (operand >> 32) as u32;
        let byte3 = word0 >> 24;
        let byte7 = word1 >> 24;
        let stand = (word0 >> 24) | ((word1 & 0xff) << 8);
        let path = match base {
            // CheckCondition_04: clock part selected by byte0.
            0x04 => word0 & 0xff,
            // CheckCondition_05: byte0 bit0 picks elapsed time over result.
            0x05 => word0 & 1,
            // CheckCondition_06: byte7 bit6 picks a stand target.
            0x06 if byte7 & 0x40 != 0 => 0x10 | stand_class(stand),
            // CheckCondition_07 (2C9710): pfnParamTbl index byte2 (<0x4B).
            0x07 => (word0 >> 16) & 0xff,
            // CheckCondition_08 (2C9500): jump table 372AB0 on byte3 (<8).
            0x08 => byte3.min(8),
            // CheckCondition_09 (2C8E10): selector byte7 bits4..6, bit7
            // orientation, and the stand class for selector 2.
            0x09 => {
                let selector = (word1 >> 28) & 7;
                let stand = if selector == 2 { stand_class(stand) } else { 0 };
                selector | ((word1 >> 31) << 3) | (stand << 4)
            }
            // CheckCondition_10 (2C8C20): byte7 bits 4..7.
            0x0a => byte7 >> 4,
            // CheckCondition_11 (2C88C0): byte3 bit4 (every actor) and the
            // attribute selector in its low nibble.
            0x0b => byte3 & 0x1f,
            // CheckCondition_12 (2C8790): word1 >> 29 background slot.
            0x0c => word1 >> 29,
            // CheckCondition_13 (2C8680): word1 bit31 previous list.
            0x0d => word1 >> 31,
            // CheckCondition_16 (2C8310): GetAbstractionItemNumber (2C74E0)
            // maps 9900..9909 to caller locals; item 0 counts everything.
            0x10 => match (word0 >> 14) & 0x3fff {
                0 => 1,
                9900..=9909 => 2,
                _ => 0,
            },
            // CheckCondition_17 (2C8070): word1 bit31 point target.
            0x11 => word1 >> 31,
            // CheckCondition_18 (2C7EA0): byte3 bit4 stand position.
            0x12 if byte3 & 0x10 != 0 => 0x10 | stand_class(word0 & 0xffff),
            // CheckCondition_19 (2C7D10): byte3 bit4 hits only.
            0x13 => (byte3 >> 4) & 1,
            _ => 0,
        };
        Self { base, path }
    }

    /// A readable name for reports and gate failures.
    #[must_use]
    pub fn label(&self) -> String {
        let stand = |class: u32| STAND_CLASSES.get(class as usize).copied().unwrap_or("?");
        let path = self.path;
        let detail = match self.base {
            0x04 => format!("clock part {path}"),
            0x05 => (if path == 0 { "result" } else { "elapsed" }).to_owned(),
            0x06 if path & 0x10 != 0 => format!("to stand {}", stand(path & 0xf)),
            0x06 => "to character".to_owned(),
            0x07 => format!("code {path} ({path:#04x})"),
            0x08 if path >= 8 => "selector >= 8".to_owned(),
            0x08 => format!("selector {path}"),
            0x09 => format!(
                "selector {}{}{}",
                path & 7,
                if path & 8 != 0 {
                    " orientation"
                } else {
                    " position"
                },
                if path & 7 == 2 {
                    format!(" stand {}", stand(path >> 4))
                } else {
                    String::new()
                }
            ),
            0x0a => format!("byte7 high nibble {path:#x}"),
            0x0b => format!(
                "{} attribute {}",
                if path & 0x10 != 0 {
                    "any actor"
                } else {
                    "character"
                },
                path & 0xf
            ),
            0x0c => format!("selector {path}"),
            0x0d => (if path == 0 {
                "current list"
            } else {
                "previous list"
            })
            .to_owned(),
            0x10 => match path {
                0 => "one item",
                1 => "all items",
                _ => "item from caller local",
            }
            .to_owned(),
            0x11 => (if path == 0 {
                "to character"
            } else {
                "to point"
            })
            .to_owned(),
            0x12 if path & 0x10 != 0 => format!("at stand {}", stand(path & 0xf)),
            0x12 => "under character".to_owned(),
            0x13 => (if path == 0 { "hits+guards" } else { "hits" }).to_owned(),
            _ => String::new(),
        };
        let summary = crate::condition::base_info(self.base).map_or("out of range", |info| {
            info.summary
                .split([',', ':', ';'])
                .next()
                .unwrap_or(info.summary)
        });
        if detail.is_empty() {
            format!("{:02x} {summary}", self.base)
        } else {
            format!("{:02x}/{detail} ({summary})", self.base)
        }
    }
}

/// Whether the port has a handler arm for this path. `Err` names what the
/// arm would need. This is a static reading of `world::conditions` (and, for
/// base 0x07, `WorldHost::character_parameter`): a path the engine answers
/// only with world state present is still owned.
pub fn ownership(form: ConditionForm) -> Result<(), &'static str> {
    let path = form.path;
    // Stand 1012 (step1 SieveByNumberID 3B6DC0) is owned by
    // World::battle_formation_stand for bases 06/09/12.
    match form.base {
        // 2C9780: codes of 75 and more compare 0 without a getter.
        0x07 if path < 75 && !character_parameter_owned(path) => {
            Err("character parameter code without an engine arm")
        }
        // 2C89B8/2C8A90: selectors 7..15 leave the compared value unwritten.
        0x0b if path & 0x0f > 6 => Err("land attribute selector above 6"),
        // 2C8F60: selectors 3..7 compare against an uninitialised f22.
        0x09 if path & 7 > 2 => Err("facing selector above 2"),
        _ => Ok(()),
    }
}

/// Codes `WorldHost::character_parameter` or `character_parameter_resolved`
/// answer, plus every personal-record field `profile` maps.
fn character_parameter_owned(code: u32) -> bool {
    const ARMS: &[u32] = &[
        0, 1, 4, 5, 8, 10, 11, 12, 14, 17, 22, 23, 24, 25, 26, 31, 32, 33, 35, 36, 37, 38, 39, 40,
        41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 64,
        65, 66, 68, 69, 70, 71, 73, 74,
    ];
    ARMS.contains(&code)
        || u8::try_from(code)
            .ok()
            .and_then(crate::profile::chara_para_code_field)
            .is_some()
}

/// The character numbers a condition hands to
/// `CRadiScript::GetAbstractionCharacterNumber` (USA 2C7840), per base.
#[must_use]
pub fn character_references(id: u8, operand: u64) -> Vec<u32> {
    let word0 = operand as u32;
    let word1 = (operand >> 32) as u32;
    let first = word0 & 0xffff;
    let second = (word0 >> 24) | ((word1 & 0xff) << 8);
    let byte3 = word0 >> 24;
    let byte7 = word1 >> 24;
    match id & 0x7f {
        0x06 if byte7 & 0x40 == 0 => vec![first, second],
        0x09 if (word1 >> 28) & 7 == 1 => vec![first, second],
        0x0a if byte7 & 0x40 == 0 => Vec::new(),
        0x0b | 0x12 if byte3 & 0x10 != 0 => Vec::new(),
        0x0c if word1 >> 29 != 0 => Vec::new(),
        0x10 => vec![word0 & 0x3fff],
        0x11 if word1 >> 31 == 0 => vec![first, word1 & 0xffff],
        0x06..=0x0e | 0x11..=0x13 => vec![first],
        _ => Vec::new(),
    }
}

/// `GetAbstractionCharacterNumber` (USA 2C7840, common helper 2A88F0)
/// classes of a character number.
#[must_use]
pub fn reference_class(number: u32) -> &'static str {
    match number {
        0 => "caller default",
        1..9900 => "literal",
        9900 => "current character",
        9901..=9905 => "party slot",
        9906 => "talk speaker",
        9907..=9911 => "party by ranking",
        9912..=9949 => "common, passed through",
        9950..=9952 => "equipment owner",
        9953..=9962 => "caller local",
        9970..=9971 => "person attachment",
        _ => "null reference",
    }
}

/// A used form the port does not answer yet, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConditionException {
    pub form: ConditionForm,
    pub reason: &'static str,
}

/// Every used-but-unowned form the source gate tolerates. A form leaves this
/// list when its arm lands; the gate fails on entries that are owned or
/// unused. Base 0x07 arms land in `WorldHost::character_parameter`; add the
/// code to `character_parameter_owned` in the same change.
pub const EXCEPTIONS: &[ConditionException] = &[];
