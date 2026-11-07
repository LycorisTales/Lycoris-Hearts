use crate::{
    commands::{DecodedCommand, flow},
    condition::{Comparator, pack_control},
    flags::EventFlags,
    script::Cursor,
    world::{AudioRequestKind, audio},
};
use lycoris_formats::evd;
use std::{collections::BTreeSet, io, sync::Arc};

const WALK_LIMIT: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EntryBgm {
    pub set_offset: usize,
    pub play_offset: usize,
    pub bank: i32,
    pub music: u32,
    pub volume: i32,
    pub field_08: u32,
    pub field_0c: u32,
    pub flags: u32,
}

impl EntryBgm {
    #[must_use]
    pub fn requests(self) -> [AudioRequestKind; 2] {
        [
            AudioRequestKind::BgmSet {
                bank: self.bank,
                music: self.music,
                volume: self.volume,
                field_08: self.field_08,
                field_0c: self.field_0c,
                flags: self.flags,
            },
            AudioRequestKind::BgmPlay { bank: self.bank },
        ]
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AmbiguousEntryBgm {
    pub offset: usize,
    pub opcode: u8,
    pub argument: u8,
    pub operands: Vec<u32>,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub reason: crate::snapshot::StaticName,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EntryBgmScan {
    Absent,
    Ready(EntryBgm),
    Ambiguous(AmbiguousEntryBgm),
}

/// Prove the narrow direct-session boundary at which map script 0 has already
/// launched the selected event and has no continuation left to resume.
///
/// The walk uses the same source flag bank and owned conditional branches as
/// [`scan_map_script`]. `false` includes malformed, unresolved and continuing
/// paths: callers must preserve the ordinary map-script start unless terminal
/// consumption is positively established.
pub fn terminal_init_launch(
    payload: &[u8],
    initial_flags: &EventFlags,
    event_file: i32,
    event_script: u32,
    resolve: &mut dyn FnMut(u8, u32) -> io::Result<Option<Arc<[u8]>>>,
) -> io::Result<bool> {
    let script = match evd::Script::parse(
        payload,
        crate::trigger_entry::DECODE_LIMIT,
        crate::trigger_entry::MARKER_LIMIT,
    ) {
        Ok(script) => script,
        Err(_) => return Ok(false),
    };
    let end = script.payload().len();
    let mut flags = initial_flags.clone();
    flags.set(0, false);
    let mut loaded_file = None;
    let mut offset = evd::ENTRY_OFFSET;
    let mut visited = BTreeSet::new();
    for _ in 0..WALK_LIMIT {
        if offset + 4 > end || !visited.insert(offset) {
            return Ok(false);
        }
        let instruction = match script.instruction(offset) {
            Ok(instruction) => instruction,
            Err(_) => return Ok(false),
        };
        let command = match DecodedCommand::from_instruction(&instruction) {
            // StepProcess never tests the count: stream-reading handlers see
            // the words a short count leaves out (as the interpreter does).
            Ok(command) => {
                command.reading_stream(script.payload(), flow::stream_words(command.opcode))
            }
            Err(_) => return Ok(false),
        };
        let next = instruction.next_offset();
        match command.opcode {
            0x00 | 0x01 | 0x0b | 0x0d => return Ok(false),
            0x02 => {
                let mut cursor = Cursor(Some(command.offset.saturating_add(4)));
                // USA Command_02 reads its words through the cursor (2CDCAC).
                let stream = flow::stream_instruction(
                    &instruction,
                    script.payload(),
                    flow::stream_words(0x02),
                );
                let result = crate::control::command_02(&stream, &mut cursor, |id, operand| {
                    known_condition(id, operand, &flags, resolve)?.ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::Unsupported,
                            "condition depends on state outside config event flags",
                        )
                    })
                });
                let Ok(result) = result else {
                    return Ok(false);
                };
                offset = if result == 2 {
                    let Some(target) = cursor.0.filter(|target| *target <= end) else {
                        return Ok(false);
                    };
                    target
                } else {
                    next
                };
                continue;
            }
            0x04 => {
                let Ok(started) = flow::start_script(&command) else {
                    return Ok(false);
                };
                let enabled = if let Some(operand) = started.condition {
                    let Some(enabled) =
                        known_condition(started.condition_id, operand, &flags, resolve)?
                    else {
                        return Ok(false);
                    };
                    enabled
                } else {
                    true
                };
                if enabled {
                    let matches = loaded_file == Some(event_file)
                        && started.mode == 1
                        && u32::from(started.script) == event_script
                        && started.character_word.is_none();
                    if matches {
                        if started.wait_for_started {
                            return Ok(false);
                        }
                        let Ok(after) = script.instruction(next) else {
                            return Ok(false);
                        };
                        return Ok(after.opcode() == 0x00);
                    }
                    // An enabled concurrent child can change the flags that
                    // select the later launch before this parent resumes.
                    return Ok(false);
                }
            }
            0x05 => {
                let Ok(decoded) = flow::command_05(&command) else {
                    return Ok(false);
                };
                let end_now = if let Some(operand) = decoded.condition {
                    let Some(result) =
                        known_condition(decoded.condition_id, operand, &flags, resolve)?
                    else {
                        return Ok(false);
                    };
                    result
                } else {
                    true
                };
                if end_now {
                    return Ok(false);
                }
            }
            0x06 => {
                let Ok(load) = flow::command_06(&command) else {
                    return Ok(false);
                };
                // USA Run 2C57DC queues nothing for a literal zero id.
                loaded_file = (load.id != 0).then_some(load.id);
            }
            0x10 => {
                let Some(word) = command.operands.first().copied() else {
                    return Ok(false);
                };
                flags.command_10_words(word, command.argument);
            }
            0x14 => {
                if command
                    .operands
                    .first()
                    .is_some_and(|control| (control >> 4) & 0xf == 0)
                {
                    return Ok(false);
                }
            }
            // Map 393's proven path waits only for the event file's loading
            // mask (trigger kind 2) before the launch. Any other trigger can
            // observe state this source-only walk does not own.
            0x03 => {
                let Some(word) = command.operands.first().copied() else {
                    return Ok(false);
                };
                if word as u8 != 2 {
                    return Ok(false);
                }
            }

            0x0f => {}
            // Terminal consumption is an opt-in proof. An opcode whose state
            // or control effect is not owned here preserves the ordinary map
            // script start.
            _ => return Ok(false),
        }
        if next <= offset {
            return Ok(false);
        }
        offset = next;
    }
    Ok(false)
}

fn decoded_audio(command: &DecodedCommand) -> Option<AudioRequestKind> {
    let audio::Decoded::Requests(mut requests) = audio::decode(
        command,
        audio::ScriptIdentity {
            mode: 3,
            script: 0,
            stop_character: None,
        },
    ) else {
        return None;
    };
    (requests.len() == 1).then(|| requests.remove(0))
}

/// Evaluate a condition whose base is completely owned by the pre-event flag
/// bank. `None` names a condition that depends on event values, pad, actors,
/// time, map collision, or another runtime subsystem.
fn known_condition(
    id: u8,
    operand: u64,
    flags: &EventFlags,
    resolve: &mut dyn FnMut(u8, u32) -> io::Result<Option<Arc<[u8]>>>,
) -> io::Result<Option<bool>> {
    let invert = id >> 7 != 0;
    let words = [operand as u32, (operand >> 32) as u32];
    Ok(match id & 0x7f {
        0 => Some(!invert),
        1 => {
            let left = crate::condition::flag_run(flags, words[0]);
            let control = pack_control(u8::from(invert) << 2, (words[0] >> 24) as u8);
            (control & 0x10 == 0)
                .then(|| Comparator::from_selector(control & 7).apply(left as i32, words[1] as i32))
        }
        0x0a => {
            let selector = (words[1] >> 24) as u8;

            if selector & 0xf0 != 0x90 {
                None
            } else {
                let mode = (words[0] >> 24) as u8;
                let script = words[1] & 0xffff;
                if mode != 3 {
                    None
                } else {
                    let present = resolve(mode, script)?.is_some();
                    Some(present ^ invert)
                }
            }
        }
        _ => None,
    })
}

/// Prove that an immediately stepped or interleaved helper cannot change the
/// two inputs this scan owns: config flags and BGM. This is a whole-payload
/// syntactic proof, so branches cannot hide a side effect from it.
fn bgm_and_flags_neutral(payload: &[u8]) -> bool {
    let Ok(script) = evd::Script::parse(
        payload,
        crate::trigger_entry::DECODE_LIMIT,
        crate::trigger_entry::MARKER_LIMIT,
    ) else {
        return false;
    };
    let end = script.payload().len();
    let mut offset = evd::ENTRY_OFFSET;
    while offset + 4 <= end {
        let Ok(instruction) = script.instruction(offset) else {
            return false;
        };
        match instruction.opcode() {
            // Chaining/global-file changes, config flags, displayed-map
            // changes and BGM can all affect the parent or its audio context.
            0x01 | 0x04 | 0x06 | 0x0b | 0x10 | 0x40..=0x44 | 0x70..=0x73 => return false,
            0x14 => {
                let Ok(command) = DecodedCommand::from_instruction(&instruction) else {
                    return false;
                };
                // USA Command_14 loads its control through the cursor (2CC1D4).
                let command = command.reading_stream(script.payload(), flow::stream_words(0x14));
                if command
                    .operands
                    .first()
                    .is_some_and(|control| (control >> 4) & 0xf == 0)
                {
                    return false;
                }
            }
            _ => {}
        }
        let next = instruction.next_offset();
        if next <= offset {
            return false;
        }
        offset = next;
    }
    true
}

fn ambiguous(command: &DecodedCommand, reason: &'static str) -> EntryBgmScan {
    EntryBgmScan::Ambiguous(AmbiguousEntryBgm {
        offset: command.offset,
        opcode: command.opcode,
        argument: command.argument,
        operands: command.operands.clone(),
        reason,
    })
}

/// Walk one selected map's script 0 with its complete pre-event config flags.
pub fn scan_map_script(
    payload: &[u8],
    initial_flags: &EventFlags,
    resolve: &mut dyn FnMut(u8, u32) -> io::Result<Option<Arc<[u8]>>>,
) -> io::Result<EntryBgmScan> {
    let script = match evd::Script::parse(
        payload,
        crate::trigger_entry::DECODE_LIMIT,
        crate::trigger_entry::MARKER_LIMIT,
    ) {
        Ok(script) => script,
        Err(_) => return Ok(EntryBgmScan::Absent),
    };
    let end = script.payload().len();
    let mut flags = initial_flags.clone();
    // Flag 0 is the global event-running flag and is clear immediately before
    // a field trigger installs its event, independent of the selected origin's
    // other source-derived flags.
    flags.set(0, false);
    let mut offset = evd::ENTRY_OFFSET;
    let mut visited = BTreeSet::new();
    let mut staged: Option<(usize, AudioRequestKind)> = None;
    let mut concurrent_started = false;
    for _ in 0..WALK_LIMIT {
        if offset + 4 > end || !visited.insert(offset) {
            return Ok(if offset + 4 > end {
                EntryBgmScan::Absent
            } else {
                EntryBgmScan::Ambiguous(AmbiguousEntryBgm {
                    offset,
                    opcode: 0x02,
                    argument: 0,
                    operands: Vec::new(),
                    reason: "the pre-BGM control-flow walk cycles",
                })
            });
        }
        let instruction = match script.instruction(offset) {
            Ok(instruction) => instruction,
            Err(_) => {
                return Ok(EntryBgmScan::Ambiguous(AmbiguousEntryBgm {
                    offset,
                    opcode: 0,
                    argument: 0,
                    operands: Vec::new(),
                    reason: "the map script instruction is malformed",
                }));
            }
        };
        let command = match DecodedCommand::from_instruction(&instruction) {
            Ok(command) => {
                command.reading_stream(script.payload(), flow::stream_words(command.opcode))
            }
            Err(_) => {
                return Ok(EntryBgmScan::Ambiguous(AmbiguousEntryBgm {
                    offset,
                    opcode: instruction.opcode(),
                    argument: instruction.argument(),
                    operands: Vec::new(),
                    reason: "the map script instruction operands are malformed",
                }));
            }
        };
        let next = instruction.next_offset();
        match command.opcode {
            0x00 => return Ok(EntryBgmScan::Absent),
            0x01 => {
                return Ok(ambiguous(
                    &command,
                    "map script 0 replaces itself before BGM",
                ));
            }
            0x04 => {
                let started = match flow::start_script(&command) {
                    Ok(started) => started,
                    Err(_) => return Ok(ambiguous(&command, "concurrent start is malformed")),
                };
                let enabled = if let Some(operand) = started.condition {
                    match known_condition(started.condition_id, operand, &flags, resolve) {
                        Ok(Some(enabled)) => enabled,
                        Ok(None) => {
                            return Ok(ambiguous(
                                &command,
                                "a concurrent start depends on state the entry does not own",
                            ));
                        }
                        Err(_) => {
                            return Ok(ambiguous(
                                &command,
                                "a concurrent start dependency could not be resolved",
                            ));
                        }
                    }
                } else {
                    true
                };
                if enabled {
                    if started.mode != 3 || started.character_word.is_some() {
                        return Ok(ambiguous(
                            &command,
                            "a concurrent pre-BGM start is not a literal map script",
                        ));
                    }
                    if started.wait_for_started {
                        return Ok(ambiguous(
                            &command,
                            "a concurrent pre-BGM start installs a wait",
                        ));
                    }
                    match resolve(started.mode, u32::from(started.script)) {
                        Ok(Some(payload)) => {
                            let neutral = bgm_and_flags_neutral(&payload);
                            let immediate = payload.get(4).is_some_and(|flags| flags & 1 != 0);
                            if immediate && !neutral {
                                return Ok(ambiguous(
                                    &command,
                                    "an immediate child can change flags or BGM before the parent resumes",
                                ));
                            }
                            if !command.keep_going && !neutral {
                                return Ok(ambiguous(
                                    &command,
                                    "a yield lets a concurrent script change flags or BGM before the parent resumes",
                                ));
                            }
                            concurrent_started |= !neutral;
                        }
                        Ok(None) => {
                            return Ok(ambiguous(
                                &command,
                                "a concurrent pre-BGM script is unavailable",
                            ));
                        }
                        Err(_) => {
                            return Ok(ambiguous(
                                &command,
                                "a concurrent pre-BGM script could not be resolved",
                            ));
                        }
                    }
                }
            }
            0x0b => {
                return Ok(ambiguous(
                    &command,
                    "map script 0 stops another script before BGM",
                ));
            }
            0x0d => {
                return Ok(ambiguous(
                    &command,
                    "map script 0 seeks a marker before BGM",
                ));
            }
            0x02 => {
                let mut cursor = Cursor(Some(command.offset.saturating_add(4)));
                // USA Command_02 reads its words through the cursor (2CDCAC).
                let stream = flow::stream_instruction(
                    &instruction,
                    script.payload(),
                    flow::stream_words(0x02),
                );
                let result = crate::control::command_02(&stream, &mut cursor, |id, operand| {
                    let Some(result) = known_condition(id, operand, &flags, resolve)? else {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "condition depends on state outside config event flags",
                        ));
                    };
                    Ok(result)
                });
                let result = match result {
                    Ok(result) => result,
                    Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                        return Ok(ambiguous(
                            &command,
                            "a pre-BGM branch depends on state outside config event flags",
                        ));
                    }
                    Err(_) => return Ok(ambiguous(&command, "conditional branch is malformed")),
                };
                offset = if result == 2 {
                    let Some(target) = cursor.0.filter(|target| *target <= end) else {
                        return Ok(ambiguous(
                            &command,
                            "branch target is outside the map script",
                        ));
                    };
                    target
                } else {
                    next
                };
                if result != 2 && concurrent_started && !command.keep_going {
                    return Ok(ambiguous(
                        &command,
                        "a yield lets a concurrent script run before BGM",
                    ));
                }
                continue;
            }
            0x05 => {
                let decoded = match flow::command_05(&command) {
                    Ok(decoded) => decoded,
                    Err(_) => return Ok(ambiguous(&command, "conditional end is malformed")),
                };
                let end_now = if let Some(operand) = decoded.condition {
                    match known_condition(decoded.condition_id, operand, &flags, resolve) {
                        Ok(Some(result)) => result,
                        Ok(None) => {
                            return Ok(ambiguous(
                                &command,
                                "a pre-BGM conditional end depends on state outside config event flags",
                            ));
                        }
                        Err(_) => {
                            return Ok(ambiguous(
                                &command,
                                "a pre-BGM conditional dependency could not be resolved",
                            ));
                        }
                    }
                } else {
                    true
                };
                if end_now {
                    return Ok(EntryBgmScan::Absent);
                }
            }
            0x10 => {
                let Some(word) = command.operands.first().copied() else {
                    return Ok(ambiguous(&command, "truncated config event flag write"));
                };
                flags.command_10_words(word, command.argument);
            }
            0x14 => {
                if command
                    .operands
                    .first()
                    .is_some_and(|control| (control >> 4) & 0xf == 0)
                {
                    return Ok(ambiguous(
                        &command,
                        "a pre-BGM expression writes config flags",
                    ));
                }
            }
            0x70 => {
                if staged.is_some() {
                    return Ok(ambiguous(
                        &command,
                        "more than one BGM is staged before Play",
                    ));
                }
                let Some(request @ AudioRequestKind::BgmSet { music, .. }) =
                    decoded_audio(&command)
                else {
                    return Ok(ambiguous(&command, "set_bgm is truncated"));
                };
                if music == 0 {
                    return Ok(ambiguous(
                        &command,
                        "the pre-event path explicitly stages silence",
                    ));
                }
                staged = Some((command.offset, request));
            }
            0x71 => {
                let Some((
                    set_offset,
                    AudioRequestKind::BgmSet {
                        bank,
                        music,
                        volume,
                        field_08,
                        field_0c,
                        flags,
                    },
                )) = staged
                else {
                    return Ok(ambiguous(&command, "play_bgm has no preceding set_bgm"));
                };
                let Some(AudioRequestKind::BgmPlay { bank: play_bank }) = decoded_audio(&command)
                else {
                    return Ok(ambiguous(&command, "play_bgm could not be decoded"));
                };
                if bank != play_bank {
                    return Ok(ambiguous(
                        &command,
                        "set_bgm and play_bgm name different banks",
                    ));
                }
                return Ok(EntryBgmScan::Ready(EntryBgm {
                    set_offset,
                    play_offset: command.offset,
                    bank,
                    music,
                    volume,
                    field_08,
                    field_0c,
                    flags,
                }));
            }
            0x72 | 0x73 => {
                return Ok(ambiguous(
                    &command,
                    "a stop, pause, or volume request precedes the inherited Set/Play pair",
                ));
            }
            _ => {}
        }
        if concurrent_started && !command.keep_going {
            return Ok(ambiguous(
                &command,
                "a yield lets a concurrent script run before BGM",
            ));
        }
        if next <= offset {
            return Ok(ambiguous(&command, "instruction cursor did not advance"));
        }
        offset = next;
    }
    Ok(EntryBgmScan::Ambiguous(AmbiguousEntryBgm {
        offset,
        opcode: 0,
        argument: 0,
        operands: Vec::new(),
        reason: "the pre-BGM control-flow walk reached its instruction bound",
    }))
}
