use crate::common;

use lycoris_core::DiagnosticEvent;
use lycoris_engine::{
    commands::request::EngineRequest,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
};
use std::{collections::BTreeMap, io, sync::Arc};

#[derive(Default)]
struct Scripts {
    payloads: BTreeMap<(u8, u32), Arc<[u8]>>,
    requests: Vec<EngineRequest>,
}

impl ScriptHost for Scripts {
    fn script_address(
        &mut self,
        mode: u8,
        script: u32,
        _character: u16,
        _variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(self.payloads.get(&(mode, script)).cloned())
    }

    fn load_script_file(&mut self, _id: i32) -> io::Result<()> {
        Ok(())
    }

    fn request(&mut self, request: EngineRequest) -> io::Result<()> {
        self.requests.push(request);
        Ok(())
    }

    fn diagnostic(&mut self, _event: DiagnosticEvent) {}
}

fn endless() -> Arc<[u8]> {
    let mut words = vec![0, 0];
    words.extend(common::command(0x02, 0, &[0x00ff_fffe]));
    Arc::from(common::evd(&words))
}

fn cleanup_flag_22() -> Arc<[u8]> {
    Arc::from(common::evd(&[
        0,
        9, // marker table at file word 9 / byte 0x24
        common::header(0x02, 1, 0, false),
        0x00ff_fffe, // ordinary body loops forever
        common::header(0xf0, 0, 0, true) | (7 << 28),
        common::header(0x10, 1, 0, false),
        22, // clear flag 22
        common::header(0x00, 0, 0, false),
        1, // one marker
        5, // cleanup marker at file word 5 / byte 0x14
    ]))
}

#[test]
fn detach_stop_runs_mode_3_cleanup_and_preserves_native_slot_gates() -> io::Result<()> {
    let payload = endless();
    let mut host = Scripts::default();
    for key in [(1, 1), (3, 23), (3, 257), (3, 297), (3, 298)] {
        host.payloads.insert(key, Arc::clone(&payload));
    }
    host.payloads.insert((3, 23), cleanup_flag_22());
    let mut interpreter = Interpreter::new(
        lycoris_engine::flags::EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(1),
    );
    for (mode, script) in [(1, 1), (3, 23), (3, 257), (3, 297), (3, 298)] {
        assert!(
            !interpreter
                .set_script_number(&mut host, mode, script, 0, 0, 0.0)?
                .failed
        );
    }

    interpreter.flags.set(22, true);

    let mut slots = interpreter.slots_snapshot();
    let dormant = slots
        .iter_mut()
        .find(|slot| slot.mode() == 3 && slot.script_number == 257)
        .ok_or_else(|| io::Error::other("mode-3 fixture slot missing"))?;
    dormant.cursor.0 = None;
    dormant.defaults.status &= !0x40;
    assert!(!dormant.live());
    interpreter.restore_slots(slots)?;

    interpreter.stop_mode(&mut host, 3)?;

    assert!(!interpreter.flags.get(22));
    assert!(
        interpreter
            .slots()
            .iter()
            .all(|slot| slot.mode() != 3 || !slot.live())
    );
    assert!(
        interpreter
            .slots()
            .iter()
            .any(|slot| !slot.live() && slot.mode() == 3 && slot.script_number == 257)
    );
    assert!(
        interpreter
            .slots()
            .iter()
            .any(|slot| slot.live() && slot.mode() == 1 && slot.script_number == 1)
    );
    Ok(())
}
