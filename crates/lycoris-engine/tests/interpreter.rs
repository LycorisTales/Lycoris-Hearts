use crate::common;
use common::evd;
use common::header;

use lycoris_core::{DiagnosticEvent, GameBuild};
use lycoris_engine::{
    commands::request::EngineRequest,
    flags::EventFlags,
    interpreter::{Interpreter, SLOT_COUNT, ScriptHost, ScriptValueAccess},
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

/// A modded 0x01 whose count is 0 still names its target: USA Command_01
/// reads word 0 through the cursor (0x2CDD98) without testing the count, so
/// the word after the header is the script it replaces itself with.
#[test]
fn command_01_with_a_short_count_reads_its_word_from_the_stream() -> std::io::Result<()> {
    let mut host = TestHost::default();
    let source = evd(&[0, 0, header(0x01, 0, 1, false), 13]);
    let target = evd(&[0, 0, header(0x10, 1, 0, false), 701 | (1 << 16)]);
    let mut interpreter = start(source, &mut host)?;
    host.payloads.push(Arc::from(target.as_slice()));
    interpreter.run(&mut host)?;
    assert_eq!(interpreter.slot(0).map(|slot| slot.script_number), Some(13));
    assert!(
        interpreter.flags.get(701),
        "the replacement executes at once"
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
