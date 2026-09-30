use crate::common;
use lycoris_core::DiagnosticEvent;
use lycoris_engine::{
    commands::request::EngineRequest,
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost, ScriptValueAccess},
    rng::EngineRandom,
};
use std::{collections::BTreeMap, io, sync::Arc};
#[derive(Default)]
struct Host {
    pending: bool,
    scripts: BTreeMap<(u8, u32), Arc<[u8]>>,
    seen_local: Vec<u32>,
}
impl ScriptHost for Host {
    fn script_file_pending(&self) -> bool {
        self.pending
    }
    fn script_address(
        &mut self,
        mode: u8,
        script: u32,
        _character: u16,
        _variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(self.scripts.get(&(mode, script)).cloned())
    }
    fn load_script_file(&mut self, _: i32) -> io::Result<()> {
        Ok(())
    }
    fn request(&mut self, _: EngineRequest) -> io::Result<()> {
        Ok(())
    }
    fn request_with_script_values(
        &mut self,
        _: EngineRequest,
        values: &mut ScriptValueAccess<'_>,
    ) -> io::Result<()> {
        self.seen_local.push(values.get(1000)?);
        Ok(())
    }
    fn diagnostic(&mut self, _: DiagnosticEvent) {}
}
fn machine() -> Interpreter {
    Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0))
}
fn percentage_script() -> Arc<[u8]> {
    Arc::from(common::evd(&[
        1,
        11,
        common::header(0x10, 1, 0, false),
        22 | 0x10000,
        common::header(0x10, 1, 0, false),
        23 | 0x10000,
        (2 << 28) | (5000 << 8) | 0xf0,
        common::header(0x10, 1, 0, false),
        24 | 0x10000,
        0,
        1,
        7,
    ]))
}
#[test]
fn header_prologue_precedes_percentage_walk_and_preserves_unmatched_cursor() -> io::Result<()> {
    for percent in [0.0, 25.0, 50.0] {
        let mut host = Host::default();
        host.scripts.insert((4, 1), percentage_script());
        let mut machine = machine();
        let result = machine.set_script_number(&mut host, 4, 1, 20, 0, percent)?;
        let slot = result.slot.unwrap();
        assert!(machine.flags.get(22));
        assert!(!machine.flags.get(23));
        assert!(!machine.flags.get(24));
        assert_eq!(
            machine.slot(slot).unwrap().cursor.0,
            Some(if percent == 50.0 { 32 } else { 20 })
        );
        assert_eq!(machine.slot(slot).unwrap().defaults.status & 0x10, 0);
    }
    Ok(())
}
#[test]
fn immediate_completion_reports_failed_start_after_its_side_effects() -> io::Result<()> {
    let mut host = Host::default();
    host.scripts.insert(
        (3, 1),
        Arc::from(common::evd(&[
            1,
            0,
            common::header(0x10, 1, 0, true),
            22 | 0x10000,
            0,
        ])),
    );
    let mut machine = machine();
    let result = machine.set_script_number(&mut host, 3, 1, 1, 0, 0.0)?;
    assert!(result.failed);
    assert_eq!(result.slot, None);
    assert!(machine.flags.get(22));
    assert!(machine.active_slots().is_empty());
    Ok(())
}
#[test]
fn child_header_prologue_runs_before_parent_local_inheritance() -> io::Result<()> {
    let mut host = Host::default();
    host.scripts.insert(
        (1, 1),
        Arc::from(common::evd(&[
            0,
            0,
            common::header(4, 1, 13, false),
            (4 << 16) | 1,
            0,
        ])),
    );
    host.scripts.insert(
        (13, 1),
        Arc::from(common::evd(&[1, 0, common::header(0xc3, 0, 0, false), 0])),
    );
    let mut machine = machine();
    let parent = machine
        .set_script_number(&mut host, 1, 1, 20, 0, 0.0)?
        .slot
        .unwrap();
    let mut slots = machine.slots_snapshot();
    slots[parent].values.local[0] = 77;
    machine.restore_slots(slots)?;
    machine.step_process(&mut host, parent)?;
    assert_eq!(host.seen_local, vec![0]);
    assert_eq!(
        machine
            .slots()
            .iter()
            .find(|s| s.mode() == 13)
            .unwrap()
            .values
            .local[0],
        77
    );
    Ok(())
}

#[test]
fn mode_two_header_bit_three_controls_default_resampling() -> io::Result<()> {
    for flags in [0u32, 8] {
        let mut host = Host::default();
        host.scripts
            .insert((2, 1), Arc::from(common::evd(&[flags, 0, 0])));
        let mut machine = machine();
        let slot = machine
            .set_script_number(&mut host, 2, 1, 20, 0, 0.0)?
            .slot
            .unwrap();
        assert_eq!(
            machine.slot(slot).unwrap().values.mode & 16,
            if flags == 0 { 16 } else { 0 }
        );
    }
    Ok(())
}

#[test]
fn prepared_entry_keeps_real_host_for_prologue_and_nested_starts() -> io::Result<()> {
    let mut host = Host {
        pending: true,
        ..Host::default()
    };
    host.scripts.insert(
        (13, 1),
        Arc::from(common::evd(&[1, 0, common::header(0xc3, 0, 0, false), 0])),
    );
    let entry = Arc::from(common::evd(&[1, 0, common::header(4, 1, 13, false), 1, 0]));
    let mut machine = machine();
    let result = machine.set_prepared_script_number(&mut host, entry, 1, 999, 20, 0, 0.0)?;
    assert!(!result.failed);
    assert!(!result.completed_during_install);
    assert!(!result.duplicate_refused);
    assert_eq!(host.seen_local, vec![0]);
    assert!(machine.script_running(13, 1));
    assert_eq!(
        machine.slot(result.slot.unwrap()).unwrap().defaults.status & 0x40,
        0
    );
    let done = machine.set_prepared_script_number(
        &mut host,
        Arc::from(common::evd(&[1, 0, 0])),
        1,
        998,
        20,
        0,
        0.0,
    )?;
    assert!(done.failed && done.completed_during_install && !done.duplicate_refused);
    let missing = machine.set_script_number(&mut host, 4, 999, 20, 0, 0.0)?;
    assert!(missing.failed && !missing.completed_during_install && !missing.duplicate_refused);
    Ok(())
}
