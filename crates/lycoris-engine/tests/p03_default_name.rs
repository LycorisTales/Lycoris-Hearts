use super::common::{evd, header};
use lycoris_core::{DiagnosticEvent, GameBuild};
use lycoris_engine::{
    commands::request::EngineRequest,
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
    wait::TriggerRecord,
};
use std::{io, sync::Arc};

#[derive(Default)]
struct Host {
    scripts: Vec<Arc<[u8]>>,
    file_pending: bool,
    lookups: Vec<Option<Vec<u8>>>,
    checked: Vec<TriggerRecord>,
    diagnostics: Vec<DiagnosticEvent>,
}

impl ScriptHost for Host {
    fn script_address(
        &mut self,
        _mode: u8,
        _script: u32,
        _character: u16,
        _variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok((!self.scripts.is_empty()).then(|| self.scripts.remove(0)))
    }

    fn load_script_file(&mut self, _id: i32) -> io::Result<()> {
        Ok(())
    }
    fn script_file_pending(&self) -> bool {
        self.file_pending
    }
    fn request(&mut self, _request: EngineRequest) -> io::Result<()> {
        Ok(())
    }
    fn diagnostic(&mut self, event: DiagnosticEvent) {
        self.diagnostics.push(event);
    }

    fn resolve_background_object(&mut self, name: Option<&[u8]>) -> Option<u32> {
        self.lookups.push(name.map(<[u8]>::to_vec));
        Some(match name {
            None => 1,
            Some(bytes) if bytes == b"Root" => 1,
            Some(bytes) if bytes == b"Door" => 2,
            Some(bytes) if bytes == b"abcdefghijklmnop" => 3,
            _ => 0,
        })
    }

    fn check_trigger(&mut self, record: TriggerRecord) -> Option<bool> {
        self.checked.push(record);
        Some(record.payload == 2)
    }
}

fn name_words(name: &[u8]) -> [u32; 4] {
    let mut bytes = [0; 16];
    bytes[..name.len()].copy_from_slice(name);
    std::array::from_fn(|index| {
        u32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap())
    })
}

fn command(words: &mut Vec<u32>, opcode: u8, argument: u8, operands: &[u32]) {
    words.push(header(opcode, operands.len() as u8, argument, false));
    words.extend_from_slice(operands);
}

fn script(commands: impl FnOnce(&mut Vec<u32>)) -> Vec<u8> {
    let mut words = vec![0, 0];
    commands(&mut words);
    evd(&words)
}

fn set_name(words: &mut Vec<u32>, name: &[u8]) {
    command(words, 0x15, 2, &name_words(name));
}

fn wait(words: &mut Vec<u32>, argument: u8) {
    command(words, 0x03, argument, &[0x0001_000a]);
}

fn start(host: &mut Host, payload: Vec<u8>) -> io::Result<Interpreter> {
    host.scripts.push(Arc::from(payload));
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    interpreter.context.build = GameBuild::Debug;
    assert_eq!(
        interpreter.set_script_number(host, 1, 42, 0, 0, 0.0)?.slot,
        Some(0)
    );
    Ok(interpreter)
}

fn record(interpreter: &Interpreter, slot: usize) -> TriggerRecord {
    interpreter
        .slot(slot)
        .unwrap()
        .triggers
        .iter()
        .flatten()
        .copied()
        .next()
        .unwrap()
}

#[test]
fn command_15_default_and_inline_wait_resolve_the_same_child() -> io::Result<()> {
    let mut default_host = Host::default();
    let default_script = script(|words| {
        set_name(words, b"Door");
        wait(words, 2);
    });
    let mut default = start(&mut default_host, default_script)?;
    default.run(&mut default_host)?;
    assert_eq!(default.slot(0).unwrap().defaults.status & 0x80, 0x80);
    default.run(&mut default_host)?;
    assert_eq!(default_host.lookups, [Some(b"Door".to_vec())]);
    assert_eq!(record(&default, 0).payload, 2);

    let mut inline_host = Host::default();
    let inline_script = script(|words| {
        let mut operands = vec![0x0001_000a];
        operands.extend(name_words(b"Door"));
        command(words, 0x03, 1, &operands);
    });
    let mut inline = start(&mut inline_host, inline_script)?;
    inline.run(&mut inline_host)?;
    assert_eq!(inline_host.lookups, default_host.lookups);
    assert_eq!(record(&inline, 0).payload, record(&default, 0).payload);
    // The host predicate holds only for the child node, not for Root.
    assert!(default.run(&mut default_host)?.blocked.contains(&0));
    assert!(inline.run(&mut inline_host)?.blocked.contains(&0));
    Ok(())
}

#[test]
fn cleared_and_unset_default_take_native_root_arm() -> io::Result<()> {
    for clear_after_set in [false, true] {
        let payload = script(|words| {
            if clear_after_set {
                set_name(words, b"Door");
                command(words, 0x15, 2, &[0]);
            }
            wait(words, 2);
        });
        let mut host = Host::default();
        let mut interpreter = start(&mut host, payload)?;
        let runs = if clear_after_set { 3 } else { 1 };
        for _ in 0..runs {
            interpreter.run(&mut host)?;
        }
        assert_eq!(host.lookups, [None]);
        assert_eq!(record(&interpreter, 0).payload, 1);
        assert_eq!(interpreter.slot(0).unwrap().defaults.status & 0x80, 0);
    }
    Ok(())
}

#[test]
fn deferred_child_keeps_inherited_default_through_activation() -> io::Result<()> {
    let parent = script(|words| {
        set_name(words, b"Door");
        command(words, 0x04, 1, &[(2 << 16) | 99]);
        command(words, 0x00, 0, &[]);
    });
    let child = script(|words| wait(words, 2));
    let mut host = Host::default();
    let mut interpreter = start(&mut host, parent)?;
    host.scripts.push(Arc::from(child));
    interpreter.run(&mut host)?;
    host.file_pending = true;
    interpreter.run(&mut host)?;
    let pending = interpreter.slot(1).unwrap();
    assert_eq!(pending.defaults.status & 0xc0, 0xc0);
    assert_eq!(&pending.defaults.object_name[..4], b"Door");
    interpreter.run(&mut host)?;
    host.file_pending = false;
    interpreter.run(&mut host)?;
    let activated = interpreter.slot(0).unwrap();
    assert_eq!(activated.defaults.status & 0x80, 0x80);
    assert_eq!(&activated.defaults.object_name[..4], b"Door");
    interpreter.run(&mut host)?;
    assert_eq!(host.lookups, [Some(b"Door".to_vec())]);
    assert_eq!(record(&interpreter, 0).payload, 2);
    Ok(())
}
