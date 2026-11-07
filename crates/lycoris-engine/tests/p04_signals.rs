use crate::common::{command, evd, header};
use lycoris_engine::{
    commands::request::{EngineRequest, RequestOrigin},
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost, ScriptSignalDescriptor},
    rng::EngineRandom,
};
use std::{collections::VecDeque, io, sync::Arc};
#[derive(Default)]
struct Host {
    payloads: VecDeque<Arc<[u8]>>,
    notifications: Vec<(u32, usize, ScriptSignalDescriptor, Vec<u32>)>,
}
impl ScriptHost for Host {
    fn load_script_file(&mut self, _: i32) -> io::Result<()> {
        Ok(())
    }
    fn diagnostic(&mut self, _: lycoris_core::DiagnosticEvent) {}
    fn script_address(&mut self, _: u8, _: u32, _: u16, _: u16) -> io::Result<Option<Arc<[u8]>>> {
        Ok(self.payloads.pop_front())
    }
    fn request(&mut self, _: EngineRequest) -> io::Result<()> {
        Ok(())
    }
    fn script_signal(
        &mut self,
        callback: u32,
        origin: RequestOrigin,
        signal: ScriptSignalDescriptor,
        words: &[u32],
    ) -> io::Result<()> {
        self.notifications
            .push((callback, origin.slot, signal, words.to_vec()));
        Ok(())
    }
}
fn setup(commands: &[u32]) -> io::Result<(Interpreter, Host)> {
    let mut words = vec![0, 0];
    words.extend_from_slice(commands);
    let mut host = Host::default();
    host.payloads.push_back(Arc::from(evd(&words)));
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    interpreter.set_script_number(&mut host, 1, 12, 0, 0, 0.0)?;
    Ok((interpreter, host))
}
#[test]
fn notification_uses_native_slot_count_argument_payload_order_and_latest_descriptor()
-> io::Result<()> {
    let mut words = command(0x0e, 7, &[11, 22]);
    words.extend(command(0x0e, 9, &[]));
    let (mut interpreter, mut host) = setup(&words)?;
    interpreter.slot_mut(0).unwrap().word_2c = 0x1234;
    interpreter.run(&mut host)?;
    assert_eq!(
        host.notifications[0],
        (
            0x1234,
            0,
            ScriptSignalDescriptor {
                argument: 7,
                count: 2,
                operand_offset: 16
            },
            vec![11, 22]
        )
    );
    let snapshot = interpreter.slots_snapshot();
    let digest = interpreter.signal_digest("base".into());
    interpreter.run(&mut host)?;
    assert_eq!(host.notifications[1].2.argument, 9);
    assert_eq!(host.notifications[1].2.count, 0);
    assert_ne!(interpreter.signal_digest("base".into()), digest);
    interpreter.restore_slots(snapshot)?;
    assert_eq!(interpreter.signal_digest("base".into()), digest);
    assert_eq!(
        interpreter.slot(0).unwrap().last_signal_bytes().unwrap(),
        [11u32.to_le_bytes(), 22u32.to_le_bytes()].concat()
    );
    interpreter.stop_slot(&mut host, 0);
    assert_eq!(interpreter.slot(0).unwrap().last_signal, None);
    assert_eq!(interpreter.slot(0).unwrap().word_2c, 0);
    Ok(())
}

#[test]
fn session_signal_descriptor_rolls_back_with_a_later_strict_failure() -> io::Result<()> {
    use lycoris_engine::{
        session::PlaybackSession,
        world::{NoAssets, PlaybackPolicy},
    };
    let mut words = vec![0, 0, header(0x0e, 1, 0x57, true), 0x12345678];
    words.extend(command(0x14, 0, &[0x310, 7, 1]));
    let mut options = crate::common::session_options();
    options.policy = PlaybackPolicy::default();
    let mut session = PlaybackSession::start(
        crate::common::prepared(evd(&words)),
        Box::new(NoAssets),
        options,
    )?;
    let error = session
        .run()
        .expect_err("unowned BIOS stops the entire Run");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(session.tick(), lycoris_core::Tick(0));
    assert!(
        session
            .interpreter()
            .slots_snapshot()
            .iter()
            .all(|slot| slot.last_signal.is_none())
    );
    Ok(())
}

#[test]
fn session_signal_descriptor_and_payload_survive_seek() -> io::Result<()> {
    use lycoris_engine::{
        session::PlaybackSession,
        world::{NoAssets, PlaybackPolicy},
    };
    let mut words = vec![0, 0, header(0x0e, 2, 0x57, true), 0x12345678, 99];
    words.extend(command(0x03, 0, &[1, 180f32.to_bits()]));
    words.extend(command(0x00, 0, &[]));
    let start = || {
        let mut options = crate::common::session_options();
        options.policy = PlaybackPolicy::default();
        PlaybackSession::start(
            crate::common::prepared(evd(&words)),
            Box::new(NoAssets),
            options,
        )
    };
    let mut session = start()?;
    session.advance(125)?;
    let saved = crate::common::save(&mut session)?;
    let slot = session
        .interpreter()
        .slots_snapshot()
        .into_iter()
        .find(|slot| slot.last_signal.is_some())
        .unwrap();
    let expected = slot.last_signal_bytes().unwrap().to_vec();
    session.advance(10)?;
    let session = crate::common::restore(start()?, &saved)?;
    let restored = session
        .interpreter()
        .slots_snapshot()
        .into_iter()
        .find(|slot| slot.last_signal.is_some())
        .unwrap();
    assert_eq!(restored.last_signal, slot.last_signal);
    assert_eq!(restored.last_signal_bytes().unwrap(), expected);
    Ok(())
}
