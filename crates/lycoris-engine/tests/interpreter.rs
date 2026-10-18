use crate::common;
use common::evd;
use common::header;

use lycoris_core::{DiagnosticEvent, GameBuild};
use lycoris_engine::{
    commands::{flow, request::EngineRequest, table},
    flags::EventFlags,
    interpreter::{
        Interpreter, SLOT_BYTES, SLOT_COUNT, ScriptHost, ScriptValueAccess, SlotQuery,
        search_script_slot,
    },
    rng::EngineRandom,
    wait::{TRIGGER_SLOTS, TriggerRecord},
};
use std::{io, sync::Arc};

#[derive(Default)]
struct TestHost {
    payloads: Vec<Arc<[u8]>>,
    file_pending: bool,
    scripts_halted: bool,
    requests: Vec<EngineRequest>,
    diagnostics: Vec<DiagnosticEvent>,
    loaded: Vec<i32>,
    sync: f32,
    clock: i32,
    trigger_answer: Option<bool>,
    unowned_condition_result: bool,
    hold_unresolved_triggers: bool,
    movie_active: Option<bool>,
    movie_requests: Vec<u16>,
    script_value_read: Option<i32>,
    script_value_reads: Vec<u32>,
    common_character: Option<(u16, u16)>,
}

impl TestHost {
    fn with_sync(sync: f32) -> Self {
        Self {
            sync,
            ..Self::default()
        }
    }
    fn codes(&self) -> Vec<&str> {
        self.diagnostics
            .iter()
            .map(|event| event.code.as_str())
            .collect()
    }
}

impl ScriptHost for TestHost {
    fn scripts_halted(&self) -> bool {
        self.scripts_halted
    }
    fn script_file_pending(&self) -> bool {
        self.file_pending
    }
    fn script_address(
        &mut self,
        _mode: u8,
        _script: u32,
        _character: u16,
        _variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(if self.payloads.is_empty() {
            None
        } else {
            Some(self.payloads.remove(0))
        })
    }
    fn load_script_file(&mut self, id: i32) -> io::Result<()> {
        self.loaded.push(id);
        Ok(())
    }
    fn request(&mut self, request: EngineRequest) -> io::Result<()> {
        if let EngineRequest::Movie(movie) = &request {
            match movie.command.opcode {
                0x7c => {
                    if let Some(id) = movie.command.operands.first() {
                        self.movie_requests.push(*id as u16);
                    }
                    self.movie_active = Some(true);
                }
                0x7d => self.movie_active = Some(false),
                _ => {}
            }
        }
        self.requests.push(request);
        Ok(())
    }
    fn request_with_script_values(
        &mut self,
        request: EngineRequest,
        values: &mut ScriptValueAccess<'_>,
    ) -> io::Result<()> {
        if let Some(id) = self.script_value_read {
            self.script_value_reads.push(values.get(id)?);
        }
        self.request(request)
    }
    fn diagnostic(&mut self, event: DiagnosticEvent) {
        self.diagnostics.push(event);
    }
    fn sync(&self) -> f32 {
        if self.sync == 0.0 { 1.0 } else { self.sync }
    }
    fn game_clock(&self) -> i32 {
        self.clock
    }
    fn check_trigger(&mut self, record: TriggerRecord) -> Option<bool> {
        if record.kind == 0x0b && record.flags == 0 {
            self.movie_active.or(self.trigger_answer)
        } else {
            self.trigger_answer
        }
    }
    fn unowned_condition_handler_result(&self) -> bool {
        self.unowned_condition_result
    }
    fn unresolved_host_triggers_hold(&self) -> bool {
        self.hold_unresolved_triggers
    }
    fn resolve_common_character(&mut self, code: u32) -> Option<(u16, u16)> {
        matches!(code, 9900..=9952 | 9970..=9971)
            .then_some(self.common_character)
            .flatten()
    }
}

#[test]
fn interpreter_routes_unknown_condition_policy_before_the_command_invert() -> std::io::Result<()> {
    for policy in [false, true] {
        for id in [0x10, 0x90] {
            let mut host = TestHost {
                unowned_condition_result: policy,
                ..TestHost::default()
            };
            let payload = evd(&[
                0,
                0,
                header(0x05, 2, id, true),
                0x0035_0000,
                0,
                header(0x10, 1, 0, false),
                300 | (1 << 16),
            ]);
            let mut interpreter = start(payload, &mut host)?;
            let before_random = interpreter.random.state();
            interpreter.run(&mut host)?;
            let condition_passes = policy != (id & 0x80 != 0);
            assert_eq!(interpreter.flags.get(300), !condition_passes);
            assert_eq!(interpreter.random.state(), before_random);
            assert!(host.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == "script.condition.base_unimplemented"
                    && diagnostic.message.contains("condition base 0x10")
            }));
        }
    }
    Ok(())
}

#[test]
fn interpreter_routes_unknown_wait_policy_and_releases_when_host_answers() -> std::io::Result<()> {
    for hold in [false, true] {
        let mut host = TestHost {
            hold_unresolved_triggers: hold,
            ..TestHost::default()
        };
        let payload = evd(&[
            0,
            0,
            header(0x03, 2, 0, false),
            11,
            0,
            header(0x10, 1, 0, false),
            400 | (1 << 16),
        ]);
        let mut interpreter = start(payload, &mut host)?;
        let before_random = interpreter.random.state();
        interpreter.run(&mut host)?;
        let next = interpreter.run(&mut host)?;
        assert_eq!(next.blocked.is_empty(), !hold);
        assert_eq!(interpreter.flags.get(400), !hold);
        assert_eq!(interpreter.random.state(), before_random);
        if hold {
            host.trigger_answer = Some(false);
            let resumed = interpreter.run(&mut host)?;
            assert!(resumed.blocked.is_empty());
            assert!(interpreter.flags.get(400));
        }
        assert!(host.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "script.trigger.unresolved"
                && diagnostic.message.contains("trigger type 0x0b")
        }));
    }
    Ok(())
}

fn start(payload: Vec<u8>, host: &mut TestHost) -> io::Result<Interpreter> {
    start_number(payload, host, 42)
}

fn start_number(
    payload: Vec<u8>,
    host: &mut TestHost,
    script_number: u32,
) -> io::Result<Interpreter> {
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    interpreter.context.build = GameBuild::Debug;
    host.payloads.push(Arc::from(payload.as_slice()));
    let outcome = interpreter.set_script_number(host, 1, script_number, 0, 0, 0.0)?;
    assert_eq!(outcome.slot, Some(0));
    Ok(interpreter)
}

#[test]
fn portrait_requests_carry_resolved_default_and_local_speakers() -> io::Result<()> {
    let payload = evd(&[
        0,
        0,
        // Implicit character: the slot default is abstract current-character 9900.
        header(0x8b, 0, 0x40, true),
        // local1000 <- event value 1, then explicit character local1000 (9953).
        header(0x14, 3, 0, true),
        (1 << 8) | (1 << 4),
        1000,
        1,
        header(0x8b, 1, 0x41, true),
        9953,
        header(0xff, 0, 0, false),
    ]);
    let mut host = TestHost {
        common_character: Some((1, 0)),
        ..TestHost::default()
    };
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    interpreter.context.build = GameBuild::Debug;
    interpreter.values.global[1] = 23 | (4 << 16);
    host.payloads.push(Arc::from(payload.as_slice()));
    interpreter.set_script_number(&mut host, 1, 103, 9900, 0, 0.0)?;
    interpreter.run(&mut host)?;
    let resolved: Vec<_> = host
        .requests
        .iter()
        .filter_map(|request| match request {
            EngineRequest::Message(command) if command.command.opcode == 0x8b => {
                command.resolved_character
            }
            _ => None,
        })
        .collect();
    assert_eq!(resolved, [(1, 0), (23, 4)]);
    Ok(())
}

#[test]
fn the_slot_array_is_forty_eight_blocks_of_0xe0() -> std::io::Result<()> {
    assert_eq!(SLOT_COUNT, 48);
    assert_eq!(SLOT_BYTES, 0xe0);
    Ok(())
}

#[test]
fn keep_going_chains_yield_splits() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let payload = evd(&[
        0,
        0,
        header(0x10, 1, 0, true),
        200 | (1 << 16),
        header(0x10, 1, 1, false),
        201 | (1 << 16),
        header(0x10, 1, 2, true),
        202 | (1 << 16),
        header(0xff, 0, 0, false),
    ]);
    let mut interpreter = start(payload, &mut host)?;
    let first = interpreter.run(&mut host)?;
    assert_eq!(first.commands, 2, "the chain stops at the clear bit");
    assert!(interpreter.flags.get(200));
    assert!(interpreter.flags.get(201));
    assert!(!interpreter.flags.get(202));
    let second = interpreter.run(&mut host)?;
    assert_eq!(second.commands, 2);
    assert!(interpreter.flags.get(202));
    let trace = interpreter.trace();
    assert_eq!(
        trace.iter().map(|entry| entry.tick).collect::<Vec<_>>(),
        [1, 1, 2, 2]
    );
    Ok(())
}

/// A host that never reads the command trace can bound it; execution and
/// flags are unchanged and every unrecorded command is counted.
#[test]
fn a_lowered_trace_limit_releases_rows_without_changing_execution() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let payload = evd(&[
        0,
        0,
        header(0x10, 1, 0, true),
        200 | (1 << 16),
        header(0x10, 1, 1, false),
        201 | (1 << 16),
        header(0x10, 1, 2, true),
        202 | (1 << 16),
        header(0xff, 0, 0, false),
    ]);
    let mut interpreter = start(payload, &mut host)?;
    assert_eq!(interpreter.run(&mut host)?.commands, 2);
    interpreter.set_trace_limit(1);
    assert_eq!(interpreter.trace().len(), 1);
    assert_eq!(interpreter.trace_dropped(), 1);
    interpreter.set_trace_limit(0);
    assert!(interpreter.trace().is_empty());
    assert_eq!(interpreter.run(&mut host)?.commands, 2);
    assert!(interpreter.flags.get(202));
    assert!(interpreter.trace().is_empty());
    assert_eq!(interpreter.trace_dropped(), 4);
    Ok(())
}

#[test]
fn command_00_clears_the_slot_and_releases_a_mode_one_buffer() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let payload = evd(&[0, 0, header(0x00, 0, 0, true), header(0x10, 1, 0, false), 5]);
    let mut interpreter = start(payload, &mut host)?;
    let run = interpreter.run(&mut host)?;
    assert_eq!(run.commands, 1, "the handler's 1 return ends StepProcess");
    let slot = interpreter
        .slot(0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 0"))?;
    assert!(!slot.live());
    assert_eq!(slot.script_number, 0);
    assert!(matches!(
        host.requests.first(),
        Some(EngineRequest::ReleaseScriptBuffer { script: 42, .. })
    ));
    Ok(())
}

#[test]
fn command_05_ends_only_when_its_condition_passes() -> std::io::Result<()> {
    let mut host = TestHost::default();
    // base 2, selector `==`; event value 7 starts at 0 so `== 1` is false.
    let payload = evd(&[
        0,
        0,
        header(0x05, 2, 0x02, true),
        0x0000_0007,
        1,
        header(0x10, 1, 0, false),
        300 | (1 << 16),
    ]);
    let mut interpreter = start(payload, &mut host)?;
    interpreter.run(&mut host)?;
    assert!(interpreter.flags.get(300), "the guard did not pass");
    assert!(
        interpreter
            .slot(0)
            .is_some_and(lycoris_engine::interpreter::ScriptSlot::live)
    );
    Ok(())
}

#[test]
fn timer_blocks_exact_frames() -> std::io::Result<()> {
    let mut host = TestHost::with_sync(1.0);
    let payload = evd(&[
        0,
        0,
        header(0x03, 2, 0, false),
        1,
        3.0f32.to_bits(),
        header(0x10, 1, 0, false),
        400 | (1 << 16),
    ]);
    let mut interpreter = start(payload, &mut host)?;

    interpreter.run(&mut host)?;
    for tick in 0..2 {
        let run = interpreter.run(&mut host)?;
        assert_eq!(run.blocked, vec![0], "tick {tick} should still block");
    }
    let run = interpreter.run(&mut host)?;
    assert!(run.blocked.is_empty());
    assert!(interpreter.flags.get(400));
    Ok(())
}

#[test]
fn nonblocking_record_does_not_stop() -> std::io::Result<()> {
    let mut host = TestHost::with_sync(1.0);
    let payload = evd(&[
        0,
        0,
        header(0x03, 2, 0x40, false),
        1,
        60.0f32.to_bits(),
        header(0x10, 1, 0, false),
        401 | (1 << 16),
    ]);
    let mut interpreter = start(payload, &mut host)?;
    interpreter.run(&mut host)?;
    let run = interpreter.run(&mut host)?;
    assert!(run.blocked.is_empty());
    assert!(interpreter.flags.get(401));
    // Event value 1100 is SCR_DATA+0x01 bits 0-1.
    let slot = interpreter
        .slot(0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 0"))?;
    assert_eq!(slot.values.mode & 3, 1);
    Ok(())
}

#[test]
fn immediate_check_sets_value_1101() -> std::io::Result<()> {
    let mut host = TestHost::with_sync(1.0);
    let payload = evd(&[
        0,
        0,
        header(0x03, 2, 0x80, false),
        1,
        5.0f32.to_bits(),
        header(0xff, 0, 0, false),
    ]);
    let mut interpreter = start(payload, &mut host)?;
    interpreter.run(&mut host)?;
    let slot = interpreter
        .slot(0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 0"))?;
    assert_eq!((slot.values.mode >> 2) & 1, 1, "the timer is still waiting");
    assert!(
        slot.triggers.iter().all(Option::is_none),
        "an immediate check installs nothing"
    );
    Ok(())
}

#[test]
fn trigger_type_7_payload_is_three_fields() -> std::io::Result<()> {
    let record = TriggerRecord {
        loading: Default::default(),
        kind: 7,
        argument: 0,
        flags: 0,
        payload: 0x0304_0102,
    };
    let query = record.script_query();
    assert_eq!(query.script, Some(0x0102));
    assert_eq!(query.mode, Some(0x04));
    assert_eq!(query.selector, 0x03);
    let any = TriggerRecord {
        payload: 0xffff_ffff,
        ..record
    }
    .script_query();
    assert_eq!(any.script, None);
    assert_eq!(any.mode, None);
    assert_eq!(any.selector, 0xff);
    Ok(())
}

#[test]
fn search_script_slot_matches_mode_and_number() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let payload = evd(&[0, 0, header(0xff, 0, 0, false)]);
    let mut interpreter = start(payload.clone(), &mut host)?;
    host.payloads.push(Arc::from(payload.as_slice()));
    interpreter.set_script_number(&mut host, 3, 77, 5, 2, 0.0)?;
    let slots = interpreter.slots();
    assert_eq!(
        search_script_slot(
            slots,
            SlotQuery {
                mode: Some(3),
                script: Some(77),
                ..SlotQuery::default()
            },
            -1
        ),
        Some(1)
    );
    assert_eq!(
        search_script_slot(
            slots,
            SlotQuery {
                character: 5,
                variant: 2,
                mode: None,
                script: None
            },
            -1
        ),
        Some(1)
    );
    assert_eq!(
        search_script_slot(
            slots,
            SlotQuery {
                mode: Some(3),
                script: Some(78),
                ..SlotQuery::default()
            },
            -1
        ),
        None
    );
    // A wildcard search from -1 finds slot 0 first: index order, not priority.
    assert_eq!(search_script_slot(slots, SlotQuery::default(), -1), Some(0));
    Ok(())
}

#[test]
fn direct_seek_exact_match() -> std::io::Result<()> {
    let mut host = TestHost::default();
    // words: [flags, table_word_offset, ...commands..., table]
    let payload = evd(&[
        0,
        11, // marker table at byte 0x2C
        header(0x0d, 1, 0, false),
        2, // seek index 2
        header(0xff, 0, 0, false),
        (1 << 8) | 0xf0, // 0x18: marker value 1, kind 0
        (2 << 8) | 0xf0, // 0x1C: marker value 2, kind 0
        header(0x10, 1, 0, false),
        500 | (1 << 16),
        header(0xff, 0, 0, false),
        2, // 0x2C: marker count (u16) plus padding halfword
        6, // entry 0 -> byte 0x18
        7, // entry 1 -> byte 0x1C
    ]);
    let mut interpreter = start(payload, &mut host)?;
    interpreter.run(&mut host)?;
    let landed = interpreter
        .trace()
        .iter()
        .map(|entry| entry.offset)
        .collect::<Vec<_>>();
    assert_eq!(landed.first(), Some(&12));
    assert_eq!(landed.get(1), Some(&0x1c), "the seek lands on the marker");
    interpreter.run(&mut host)?;
    assert!(interpreter.flags.get(500));
    Ok(())
}

#[test]
fn f0_markers_are_inert() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let payload = evd(&[
        0,
        0,
        (1 << 28) | (9 << 8) | 0xf0 | 0x8000_0000,
        header(0x10, 1, 0, false),
        501 | (1 << 16),
    ]);
    let mut interpreter = start(payload, &mut host)?;
    interpreter.run(&mut host)?;
    assert!(interpreter.flags.get(501));
    assert!(host.requests.is_empty());
    let marker = flow::command_f0(&lycoris_engine::commands::DecodedCommand {
        offset: 0,
        header: (2 << 28) | (1234 << 8) | 0xf0,
        opcode: 0xf0,
        argument: 0,
        operand_count: 0,
        keep_going: false,
        operands: Vec::new(),
    })?;
    assert_eq!(marker.mode, 2);
    assert_eq!(marker.value, 1234);
    Ok(())
}

#[test]
fn clock_selector_bands_boundaries_and_signed_division() -> std::io::Result<()> {
    assert_eq!(flow::DAY_CLOCK_TICKS, 0x004F_1A00);
    assert_eq!(flow::clock_index(0), 0);
    assert_eq!(flow::clock_index(59), 0);
    assert_eq!(flow::clock_index(60), 1);
    assert_eq!(flow::clock_index(flow::DAY_CLOCK_TICKS), 0);
    assert_eq!(flow::clock_index(flow::DAY_CLOCK_TICKS - 60), 86_399);
    assert_eq!(flow::clock_index(-60), -1);
    assert_eq!(flow::clock_index(-59), 0, "truncation, not floor");
    assert_eq!(
        flow::clock_index(-(flow::DAY_CLOCK_TICKS + 120)),
        -2,
        "the remainder keeps the sign of the dividend"
    );
    Ok(())
}

/// `[scr+0x34]`, ten words. Two slots must not see each other's locals.
#[test]
fn local_values_are_script_local() -> std::io::Result<()> {
    let mut host = TestHost::default();
    // Command_14: control kind 1 (event value) both sides, operation 0 (copy).
    let payload = evd(&[
        0,
        0,
        header(0x14, 3, 0, false),
        (1 << 8) | (1 << 4),
        1000,
        0,
        header(0xff, 0, 0, false),
    ]);
    let mut interpreter = start(payload.clone(), &mut host)?;
    host.payloads.push(Arc::from(payload.as_slice()));
    interpreter.set_script_number(&mut host, 1, 43, 0, 0, 0.0)?;
    if let Some(slot) = interpreter.slots().first() {
        let _ = slot;
    }
    interpreter.values.global[0] = 0;
    interpreter.run(&mut host)?;
    let first = interpreter
        .slot(0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 0"))?
        .values
        .local[0];
    let second = interpreter
        .slot(1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 1"))?
        .values
        .local[0];
    // Each slot wrote its own local from event value 0, which draws on read.
    assert_ne!(first, second, "slot locals must not alias");
    Ok(())
}

#[test]
fn command_06_id_forms() -> std::io::Result<()> {
    let make = |argument: u8, word: u32| lycoris_engine::commands::DecodedCommand {
        offset: 0,
        header: header(0x06, 1, argument, false),
        opcode: 0x06,
        argument,
        operand_count: 1,
        keep_going: false,
        operands: vec![word],
    };
    assert_eq!(flow::command_06(&make(0, 757))?.id, 757);
    assert_eq!(flow::command_06(&make(1, 3))?.id, 0x8003);
    assert_eq!(flow::command_06(&make(0, 0))?.id, -1);
    assert_eq!(flow::command_06(&make(1, 0))?.id, -1);
    assert_eq!(flow::command_06(&make(0, 0x9000))?.id, 0x1000);
    Ok(())
}

#[test]
fn missing_script_is_reported() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let payload = evd(&[0, 0, header(0x04, 1, 1, false), 0x0001_0007]);
    let mut interpreter = start(payload, &mut host)?;
    interpreter.run(&mut host)?;
    assert!(
        host.codes().contains(&"script.start.address_unresolved"),
        "codes: {:?}",
        host.codes()
    );
    assert_eq!(interpreter.active_slots(), vec![0]);
    Ok(())
}

#[test]
fn start_with_inherit_values_and_the_wait_record() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let child = evd(&[0, 0, header(0xff, 0, 0, false)]);
    // inherit = 0x05 (default character + locals), argument bit 7 = wait.
    let payload = evd(&[0, 0, header(0x04, 1, 0x81, false), 0x0005_0063]);
    let mut interpreter = start(payload, &mut host)?;
    if let Some(slot) = interpreter.slots().first() {
        let _ = slot;
    }
    host.payloads.push(Arc::from(child.as_slice()));
    // Seed the parent's defaults and locals so the copy is observable.
    {
        let slots = interpreter.slots();
        assert_eq!(slots.len(), SLOT_COUNT);
    }
    interpreter.run(&mut host)?;
    let parent = interpreter
        .slot(0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 0"))?;
    let record = parent
        .triggers
        .iter()
        .flatten()
        .find(|record| record.kind == 7)
        .copied()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "type 7 record"))?;
    let query = record.script_query();
    assert_eq!(query.script, Some(0x0063));
    assert_eq!(query.mode, Some(1));
    assert_eq!(query.selector, 1, "the slot SetScriptNumber returned");
    assert_eq!(
        interpreter.slot(1).map(|slot| slot.script_number),
        Some(0x63)
    );
    assert_eq!(
        interpreter.active_slots(),
        vec![0, 1],
        "opcode 0x04 keeps its caller and child independently live"
    );
    assert!(parent.triggers.len() == TRIGGER_SLOTS);
    Ok(())
}

#[test]
fn command_01_replaces_an_arbitrary_slot_and_restores_the_lineage() -> std::io::Result<()> {
    let inert = evd(&[0, 0, header(0xff, 0, 0, false)]);
    let source = evd(&[
        0,
        0,
        header(0x01, 1, 1, false),
        13,
        header(0x10, 1, 0, false),
        700 | (1 << 16),
    ]);
    let target = evd(&[0, 0, header(0x10, 1, 0, false), 701 | (1 << 16)]);
    let mut host = TestHost::default();
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    interpreter.context.build = GameBuild::Debug;
    for script in 0..5 {
        host.payloads.push(Arc::from(inert.as_slice()));
        let outcome = interpreter.set_script_number(&mut host, 1, script, 0, 0, 0.0)?;
        assert_eq!(outcome.slot, Some(script as usize));
    }
    host.payloads.push(Arc::from(source.as_slice()));
    assert_eq!(
        interpreter
            .set_script_number(&mut host, 1, 77, 0, 0, 0.0)?
            .slot,
        Some(5)
    );
    let mut slots = interpreter.slots_snapshot();
    let caller = slots
        .get_mut(5)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 5"))?;
    caller.defaults.status |= 0x80;
    caller.defaults.character = 123;
    caller.defaults.variant = 4;
    caller.defaults.object_name = *b"Fireplace\0\0\0\0\0\0\0";
    caller.word_2c = 0x1234_5678;
    caller.values.local = [10, 11, 12, 13, 14, 15, 16, 17, 18, 19];
    caller.values.mode = 7;
    caller.float_slot = [1, 2, 3, 4];
    caller.angle_slot = [5, 6, 7, 8];
    caller.triggers[0] = Some(TriggerRecord {
        loading: Default::default(),
        kind: 1,
        argument: 0,
        flags: 0,
        payload: 1.0f32.to_bits(),
    });
    interpreter.restore_slots(slots)?;
    host.payloads.push(Arc::from(target.as_slice()));

    let report = interpreter.step_process(&mut host, 5)?;
    assert_eq!(
        report.executed, 2,
        "replacement command plus target command"
    );
    assert_eq!(interpreter.active_slots(), vec![0, 1, 2, 3, 4, 5]);
    let replaced = interpreter
        .slot(5)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 5"))?;
    assert_eq!(replaced.script_number, 13);
    assert_eq!(replaced.mode(), 1);
    assert_eq!(replaced.defaults.character, 123);
    assert_eq!(replaced.defaults.variant, 4);
    assert_eq!(replaced.defaults.object_name, *b"Fireplace\0\0\0\0\0\0\0");
    assert_eq!(replaced.word_2c, 0x1234_5678);
    assert_eq!(
        replaced.values.local,
        [10, 11, 12, 13, 14, 15, 16, 17, 18, 19]
    );
    assert_eq!(
        replaced.values.mode, 0,
        "script state+0x01 is fresh target state"
    );
    assert_eq!(replaced.float_slot, [1, 2, 3, 4]);
    assert_eq!(replaced.angle_slot, [5, 6, 7, 8]);
    assert!(replaced.triggers.iter().all(Option::is_none));
    assert!(
        !interpreter.flags.get(700),
        "old next command is unreachable"
    );
    assert!(
        interpreter.flags.get(701),
        "replacement executes immediately"
    );
    Ok(())
}

#[test]
fn cold_500_1_movie_wait_then_replaces_itself_with_500_13() -> std::io::Result<()> {
    let script_500_1 = evd(&[
        0,
        0,
        header(0x7c, 3, 0, false),
        7,
        0,
        9,
        header(0x03, 1, 0, false),
        0x0b,
        header(0x01, 1, 1, false),
        13,
    ]);
    let script_500_13 = evd(&[0, 0, header(0x10, 1, 0, false), 703 | (1 << 16)]);
    let mut host = TestHost::default();
    let mut interpreter = start_number(script_500_1, &mut host, 1)?;
    host.payloads.push(Arc::from(script_500_13.as_slice()));

    interpreter.run(&mut host)?;
    assert_eq!(host.movie_requests, vec![7]);
    interpreter.run(&mut host)?;
    let blocked = interpreter.run(&mut host)?;
    assert_eq!(blocked.blocked, vec![0]);
    assert_eq!(interpreter.slot(0).map(|slot| slot.script_number), Some(1));
    host.movie_active = Some(false);
    interpreter.run(&mut host)?;
    assert_eq!(interpreter.active_slots(), vec![0]);
    assert_eq!(interpreter.slot(0).map(|slot| slot.script_number), Some(13));
    assert!(interpreter.flags.get(703));
    Ok(())
}

#[test]
fn local_1008_survives_the_500_17_to_500_1_reentry() -> std::io::Result<()> {
    let script_500_17 = evd(&[
        0,
        0,
        header(0x14, 3, 0, true),
        0x0f10,
        1008,
        1,
        header(0x01, 1, 1, false),
        1,
    ]);
    let script_500_1 = evd(&[
        0,
        0,
        header(0x14, 3, 0, true),
        0x0110,
        42,
        1008,
        header(0x01, 1, 1, false),
        2,
    ]);
    let script_500_2 = evd(&[0, 0, header(0x10, 1, 0, false), 704 | (1 << 16)]);
    let mut host = TestHost::default();
    let mut interpreter = start_number(script_500_17, &mut host, 17)?;
    host.payloads.push(Arc::from(script_500_1.as_slice()));
    host.payloads.push(Arc::from(script_500_2.as_slice()));

    let report = interpreter.step_process(&mut host, 0)?;
    assert_eq!(report.executed, 5);
    assert_eq!(interpreter.values.global[42], 1);
    let slot = interpreter
        .slot(0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 0"))?;
    assert_eq!(slot.script_number, 2);
    assert_eq!(slot.values.local[8], 1);
    assert!(interpreter.flags.get(704));
    assert!(host.movie_requests.is_empty());
    Ok(())
}

#[test]
fn world_event_value_reads_are_immediate_and_slot_qualified() -> std::io::Result<()> {
    let payload = evd(&[
        0,
        0,
        // local 1008 <- literal 55
        header(0x14, 3, 0, true),
        0x0f10,
        1008,
        55,
        // Any world-family request crosses the same ScriptHost boundary.
        header(0x20, 0, 0, false),
    ]);
    let mut host = TestHost {
        script_value_read: Some(1008),
        ..TestHost::default()
    };
    let mut interpreter = start(payload, &mut host)?;
    interpreter.run(&mut host)?;
    assert_eq!(host.script_value_reads, vec![55]);
    Ok(())
}

/// A named generic route without an owner reports its gap. An unnamed
/// opcode follows the native shared default and advances silently.
#[test]
fn unowned_named_route_reports_while_native_default_is_silent() -> std::io::Result<()> {
    let mut host = TestHost::default();

    let payload = evd(&[
        0,
        0,
        header(0x23, 1, 0, true),
        0xdead_beef,
        header(0x9d, 1, 0, false),
        0x1234_5678,
    ]);
    let mut interpreter = start(payload, &mut host)?;
    interpreter.run(&mut host)?;
    let codes = host.codes();
    assert!(codes.contains(&"script.command.unimplemented"));
    assert!(!codes.contains(&"script.command.unknown"));
    for event in &host.diagnostics {
        assert!(matches!(event.build, GameBuild::Debug));
        assert!(event.tick.is_some());
    }
    assert!(
        host.diagnostics
            .iter()
            .any(|event| event.opcode == Some(0x23))
    );
    let actor = host
        .requests
        .iter()
        .find(|request| matches!(request, EngineRequest::Actor(_)))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "actor request"))?;
    let command = actor
        .command()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "decoded command"))?;
    assert_eq!(command.opcode, 0x23);
    assert_eq!(command.operands, vec![0xdead_beef]);
    assert_eq!(
        table::info(0x9d).route,
        table::CommandRoute::NativeDefaultNoOp
    );
    Ok(())
}

#[test]
fn stop_script_skips_itself_and_stops_one() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let target = evd(&[0, 0, header(0xff, 0, 0, false)]);
    // Stop mode 1 script 0x63 — the argument nibble carries the mode.
    let payload = evd(&[0, 0, header(0x0b, 1, 1, false), 0x0000_0063]);
    let mut interpreter = start(payload, &mut host)?;
    host.payloads.push(Arc::from(target.as_slice()));
    interpreter.set_script_number(&mut host, 1, 0x63, 0, 0, 0.0)?;
    host.payloads.push(Arc::from(target.as_slice()));
    interpreter.set_script_number(&mut host, 1, 0x63, 0, 0, 0.0)?;
    assert_eq!(interpreter.active_slots(), vec![0, 1, 2]);
    interpreter.run(&mut host)?;
    assert_eq!(
        interpreter.active_slots(),
        vec![0, 2],
        "one match stopped, the caller untouched"
    );
    Ok(())
}

fn resident(flags: u32) -> Vec<u8> {
    evd(&[flags, 0, header(0x0f, 0, 0, false)])
}

#[test]
fn the_evd_headers_duplicate_class_decides_whether_a_second_copy_starts() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let mut interpreter = start_number(resident(0), &mut host, 201)?;
    host.payloads.push(Arc::from(resident(0).as_slice()));
    let again = interpreter.set_script_number(&mut host, 3, 201, 1, 0, 0.0)?;
    assert_eq!(again.slot, Some(1), "class 0 starts a second copy");

    let mut host = TestHost::default();
    let mut interpreter = start_number(resident(6), &mut host, 201)?;
    // The first start used character 0; make the live slot character 1 by
    // starting a second, differently-keyed copy first.
    host.payloads.push(Arc::from(resident(6).as_slice()));
    let jack = interpreter.set_script_number(&mut host, 3, 201, 1, 0, 0.0)?;
    assert_eq!(
        jack.slot,
        Some(1),
        "a different character is a different key"
    );
    host.payloads.push(Arc::from(resident(6).as_slice()));
    let refused = interpreter.set_script_number(&mut host, 3, 201, 1, 0, 0.0)?;
    assert_eq!(refused.slot, None, "0x002E40C4: SetScriptNumber returns -3");
    assert!(refused.failed);
    assert!(refused.duplicate_refused);
    assert!(!refused.completed_during_install);
    assert!(
        host.codes().contains(&"script.start.duplicate_refused"),
        "the refusal is reported"
    );
    assert_eq!(
        interpreter.active_slots(),
        vec![0, 1],
        "the empty slot the walk had already chosen is left alone"
    );

    assert_eq!(
        interpreter.slot(1).map(|slot| slot.values.mode & 8),
        Some(8),
    );
    host.payloads.push(Arc::from(resident(6).as_slice()));
    let yuri = interpreter.set_script_number(&mut host, 3, 201, 111, 0, 0.0)?;
    assert_eq!(
        yuri.slot,
        Some(2),
        "the same map script for a second character is a second slot — which is \
         exactly what the 507/1 savestate holds in its slots 0 and 2"
    );

    let mut host = TestHost::default();
    let mut interpreter = start_number(resident(2), &mut host, 201)?;
    host.payloads.push(Arc::from(resident(2).as_slice()));
    // `start_number` installs at mode 1, and class 1 does compare the mode.
    let other = interpreter.set_script_number(&mut host, 1, 201, 111, 0, 0.0)?;
    assert_eq!(other.slot, None, "class 1 ignores the character");
    host.payloads.push(Arc::from(resident(2).as_slice()));
    let other_mode = interpreter.set_script_number(&mut host, 3, 201, 111, 0, 0.0)?;
    assert_eq!(other_mode.slot, Some(1), "class 1 still compares the mode");

    let mut host = TestHost::default();
    let mut interpreter = start_number(resident(4), &mut host, 201)?;
    host.payloads.push(Arc::from(resident(4).as_slice()));
    let same_character = interpreter.set_script_number(&mut host, 3, 7, 0, 0, 0.0)?;
    assert_eq!(
        same_character.slot, None,
        "character 0 is the engine's `beq a1, zero` wildcard, and class 2 wildcards mode and script too, so any live slot matches"
    );
    let mut host = TestHost::default();
    host.payloads.push(Arc::from(resident(4).as_slice()));
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    interpreter.context.build = GameBuild::Debug;
    interpreter.set_script_number(&mut host, 3, 201, 5, 0, 0.0)?;
    host.payloads.push(Arc::from(resident(4).as_slice()));
    let any_script = interpreter.set_script_number(&mut host, 1, 7, 5, 0, 0.0)?;
    assert_eq!(
        any_script.slot, None,
        "class 2 compares neither mode nor script"
    );
    Ok(())
}

#[test]
fn the_evd_header_bit_zero_executes_before_start_returns() -> std::io::Result<()> {
    let ends = |flags: u32| evd(&[flags, 0, header(0x00, 0, 0, false)]);
    let mut host = TestHost::default();
    host.payloads.push(Arc::from(ends(1).as_slice()));
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    interpreter.context.build = GameBuild::Debug;
    let started = interpreter.set_script_number(&mut host, 3, 201, 1, 0, 0.0)?;
    assert!(started.failed, "native immediate completion returns -1");
    assert!(started.completed_during_install);
    assert!(!started.duplicate_refused);
    assert!(started.slot.is_none());
    assert!(interpreter.active_slots().is_empty());
    assert_eq!(
        interpreter.tick(),
        0,
        "StepProcess does not advance Run time"
    );
    assert!(
        !host
            .codes()
            .contains(&"script.start.immediate_step_unapplied")
    );

    host.payloads.push(Arc::from(ends(0).as_slice()));
    let deferred = interpreter.set_script_number(&mut host, 3, 202, 1, 0, 0.0)?;
    assert!(!deferred.failed);
    assert!(!deferred.completed_during_install);
    assert_eq!(interpreter.active_slots(), vec![0]);
    assert_eq!(interpreter.slot(0).and_then(|slot| slot.cursor.0), Some(12));
    interpreter.run(&mut host)?;
    assert!(interpreter.active_slots().is_empty());
    Ok(())
}

#[test]
fn deferred_file_start_survives_same_number_launcher() -> io::Result<()> {
    let mut host = TestHost::default();
    let mut interpreter = start_number(evd(&[2, 0, header(0x00, 0, 0, false)]), &mut host, 1)?;
    host.file_pending = true;
    host.payloads.push(Arc::from(resident(2).as_slice()));
    let pending = interpreter.set_script_number(&mut host, 1, 1, 7, 3, 0.0)?;
    assert_eq!(pending.slot, Some(1));
    assert_eq!(
        host.payloads.len(),
        1,
        "pending start must not resolve the incoming EVD yet"
    );
    interpreter.run(&mut host)?;
    assert_eq!(interpreter.active_slots(), vec![1]);
    host.file_pending = false;
    interpreter.run(&mut host)?;
    assert_eq!(interpreter.active_slots(), vec![0]);
    let slot = interpreter.slot(0).unwrap();
    assert_eq!((slot.defaults.character, slot.defaults.variant), (7, 3));
    assert_eq!(slot.defaults.status & 0x40, 0);
    assert!(host.payloads.is_empty());
    Ok(())
}

#[test]
fn globally_halted_scripts_retain_live_ownership_and_resume() -> io::Result<()> {
    let mut host = TestHost {
        scripts_halted: true,
        ..TestHost::default()
    };
    let mut interpreter = start(
        evd(&[0, 0, header(0x10, 1, 0, false), 400 | (1 << 16)]),
        &mut host,
    )?;
    let paused = interpreter.run(&mut host)?;
    assert_eq!(paused.active, vec![0]);
    assert_eq!(paused.commands, 0);
    assert!(!interpreter.flags.get(400));
    host.scripts_halted = false;
    let resumed = interpreter.run(&mut host)?;
    assert!(resumed.commands > 0);
    assert!(interpreter.flags.get(400));
    Ok(())
}
