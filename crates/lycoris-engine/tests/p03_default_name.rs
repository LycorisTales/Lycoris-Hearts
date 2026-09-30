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
fn inherited_default_is_used_by_child_wait() -> io::Result<()> {
    let parent = script(|words| {
        set_name(words, b"Door");
        command(words, 0x04, 1, &[(2 << 16) | 99]);
    });
    let child = script(|words| wait(words, 2));
    let mut host = Host::default();
    let mut interpreter = start(&mut host, parent)?;
    host.scripts.push(Arc::from(child));
    interpreter.run(&mut host)?;
    interpreter.run(&mut host)?;
    if interpreter
        .slot(1)
        .unwrap()
        .triggers
        .iter()
        .all(Option::is_none)
    {
        interpreter.run(&mut host)?;
    }
    assert_eq!(
        &interpreter.slot(1).unwrap().defaults.object_name[..4],
        b"Door"
    );
    assert_eq!(record(&interpreter, 1).payload, 2);
    assert!(host.lookups.contains(&Some(b"Door".to_vec())));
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
fn unresolved_default_installs_no_record() -> io::Result<()> {
    let payload = script(|words| {
        set_name(words, b"Missing");
        wait(words, 2);
    });
    let mut host = Host::default();
    let mut interpreter = start(&mut host, payload)?;
    interpreter.run(&mut host)?;
    interpreter.run(&mut host)?;
    assert_eq!(host.lookups, [Some(b"Missing".to_vec())]);
    assert!(
        interpreter
            .slot(0)
            .unwrap()
            .triggers
            .iter()
            .all(Option::is_none)
    );
    assert!(
        host.diagnostics
            .iter()
            .any(|d| d.code == "script.trigger.object_unresolved")
    );
    Ok(())
}

#[test]
fn check_now_and_clear_forms_use_default_name_lookup() -> io::Result<()> {
    let payload = script(|words| {
        set_name(words, b"Door");
        wait(words, 0x42);
        wait(words, 0x82);
        wait(words, 0xc2);
    });
    let mut host = Host::default();
    let mut interpreter = start(&mut host, payload)?;
    interpreter.run(&mut host)?;
    interpreter.run(&mut host)?;
    assert_eq!(record(&interpreter, 0).payload, 2);
    interpreter.run(&mut host)?;
    assert_eq!(host.checked.last().unwrap().payload, 2);
    assert_eq!(interpreter.slot(0).unwrap().values.mode & 4, 4);
    interpreter.run(&mut host)?;
    assert_eq!(host.lookups, vec![Some(b"Door".to_vec()); 3]);
    assert!(
        interpreter
            .slot(0)
            .unwrap()
            .triggers
            .iter()
            .all(Option::is_none)
    );
    Ok(())
}

struct NoAssets;
impl lycoris_engine::world::EventAssets for NoAssets {}

struct WorldScriptHost {
    world: lycoris_engine::world::World,
    scripts: Vec<Arc<[u8]>>,
}

impl ScriptHost for WorldScriptHost {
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
    fn request(&mut self, _request: EngineRequest) -> io::Result<()> {
        Ok(())
    }
    fn diagnostic(&mut self, _event: DiagnosticEvent) {}

    fn resolve_background_object(&mut self, name: Option<&[u8]>) -> Option<u32> {
        let mut assets = NoAssets;
        let mut host = lycoris_engine::world::WorldHost {
            world: &mut self.world,
            assets: &mut assets,
        };
        host.resolve_background_object(name)
    }

    fn check_trigger_mut(&mut self, record: &mut TriggerRecord) -> Option<bool> {
        let mut assets = NoAssets;
        let mut host = lycoris_engine::world::WorldHost {
            world: &mut self.world,
            assets: &mut assets,
        };
        host.check_trigger_mut(record)
    }
}

fn animated_world() -> lycoris_engine::world::World {
    use lycoris_engine::{
        accuracy::AccuracyPolicy,
        world::{
            PlaybackPolicy,
            map_object_animation::{Object, Pack},
        },
    };
    let named = |name: &[u8]| {
        let mut fixed = [0; 16];
        fixed[..name.len()].copy_from_slice(name);
        fixed
    };
    let pack = Arc::new(Pack {
        map: 754,
        duration: 2.0,
        objects: vec![
            Object {
                name: named(b"Root"),
                eligible: false,
                children: vec![1],
                sections: Vec::new(),
            },
            Object {
                name: named(b"Door"),
                eligible: true,
                children: Vec::new(),
                sections: Vec::new(),
            },
        ],
    });
    let mut world = lycoris_engine::world::World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Preview,
            ..PlaybackPolicy::default()
        },
    );
    world.map.displayed = Some(754);
    world.map.object_animation.attach(pack);
    world
        .map
        .object_animation
        .play(b"Door", 0, 0.0, 2.0, 1.0, 0)
        .unwrap();
    world
}

fn run_world_wait(inline: bool) -> io::Result<(u32, usize)> {
    let payload = script(|words| {
        if inline {
            let mut operands = vec![0x0001_000a];
            operands.extend(name_words(b"Door"));
            command(words, 0x03, 1, &operands);
        } else {
            set_name(words, b"Door");
            wait(words, 2);
        }
        command(words, 0x00, 0, &[]);
    });
    let mut host = WorldScriptHost {
        world: animated_world(),
        scripts: vec![Arc::from(payload)],
    };
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    interpreter.context.build = GameBuild::Usa;
    assert_eq!(
        interpreter
            .set_script_number(&mut host, 1, 42, 0, 0, 0.0)?
            .slot,
        Some(0)
    );
    if !inline {
        interpreter.run(&mut host)?;
    }
    interpreter.run(&mut host)?;
    let node = record(&interpreter, 0).payload;
    assert_eq!(node, 2, "the child node is selected while Root is idle");

    let slots = interpreter.slots_snapshot();
    interpreter.restore_slots(slots)?;
    let mut held = 0;
    for _ in 0..8 {
        let report = interpreter.run(&mut host)?;
        if report.blocked.contains(&0) {
            held += 1;
            host.world.map.object_animation.run(1.0, true);
        } else {
            break;
        }
    }
    assert_eq!(
        interpreter
            .slot(0)
            .unwrap()
            .triggers
            .iter()
            .flatten()
            .count(),
        0
    );
    Ok((node, held))
}

#[test]
fn world_background_child_wait_holds_and_releases_for_default_and_inline_name() -> io::Result<()> {
    let named = run_world_wait(false)?;
    let inline = run_world_wait(true)?;
    assert_eq!(named, inline);
    assert!(named.1 >= 2, "the animated child holds across Runs");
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

#[test]
fn nonnull_empty_name_and_sixteen_byte_name_keep_their_pointer() -> io::Result<()> {
    let inline_empty = script(|words| command(words, 0x03, 1, &[0x0001_000a, 0]));
    let mut host = Host::default();
    let mut interpreter = start(&mut host, inline_empty)?;
    interpreter.run(&mut host)?;
    assert_eq!(host.lookups, [Some(Vec::new())]);
    assert!(
        interpreter
            .slot(0)
            .unwrap()
            .triggers
            .iter()
            .all(Option::is_none)
    );

    // A restored bit-7-set slot also carries a nonnull pointer to its empty
    // buffer, unlike a cleared default whose pointer is null.
    let mut host = Host::default();
    let mut interpreter = start(&mut host, script(|words| wait(words, 2)))?;
    let mut slots = interpreter.slots_snapshot();
    slots[0].defaults.status |= 0x80;
    interpreter.restore_slots(slots)?;
    interpreter.run(&mut host)?;
    assert_eq!(host.lookups, [Some(Vec::new())]);
    assert!(
        interpreter
            .slot(0)
            .unwrap()
            .triggers
            .iter()
            .all(Option::is_none)
    );

    let mut host = Host::default();
    let mut interpreter = start(
        &mut host,
        script(|words| {
            set_name(words, b"abcdefghijklmnop");
            wait(words, 2);
        }),
    )?;
    interpreter.run(&mut host)?;
    interpreter.run(&mut host)?;
    assert_eq!(host.lookups, [Some(b"abcdefghijklmnop".to_vec())]);
    assert_eq!(record(&interpreter, 0).payload, 3);
    Ok(())
}
