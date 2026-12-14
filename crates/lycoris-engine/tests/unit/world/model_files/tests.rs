use super::*;
use std::sync::Arc;
struct Source {
    bytes: Arc<[u8]>,
}
impl EventAssets for Source {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        _: u16,
        kind: u8,
        _: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        Ok(
            matches!(kind, 0 | 2 | 6).then_some(crate::character_files::SourceSpan {
                disk: 2038,
                offset: 0,
                length: self.bytes.len() as u64,
            }),
        )
    }
    fn prepare_character_file(
        &mut self,
        _: crate::character_files::SourceSpan,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(Some(self.bytes.clone()))
    }
}
fn source() -> Source {
    let mut packet = b"Kods".to_vec();
    packet.extend_from_slice(&8u32.to_le_bytes());
    packet.resize(40, 255);
    for (member, data) in [
        (0, b"attributes".as_slice()),
        (1, b"model".as_slice()),
        (7, b"Kods\0\0\0\0".as_slice()),
    ] {
        let offset = (packet.len() - 40) as u32;
        packet[8 + member * 4..12 + member * 4].copy_from_slice(&offset.to_le_bytes());
        packet.extend_from_slice(b"SLZ\0");
        packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
        packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
        packet.extend_from_slice(&0u32.to_le_bytes());
        packet.extend_from_slice(data);
    }
    Source {
        bytes: packet.into(),
    }
}
fn actor(world: &mut World, variant: u32) -> ActorId {
    let crate::actors::CreateOutcome::Created(id) =
        world.actors.create(3001, variant, None, 0).unwrap()
    else {
        panic!("not created")
    };
    id
}
#[test]
fn pending_model_cancellation_retains_null_handler_selectors() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let mut source = source();
    let id = actor(&mut world, 0);
    assert_eq!(
        world.load_shared_actor_model_with_scripts(&mut source, None, id, 1, 0, false)?,
        0
    );
    world
        .actors
        .get_mut(id)
        .unwrap()
        .set_animation_slot(7, 0x1801);
    assert!(!world.actors.get(id).unwrap().data_attached);
    assert!(world.actors.get(id).unwrap().animation.loaded_sources[7].is_none());
    assert_eq!(
        world.load_shared_actor_model_with_scripts(&mut source, None, id, 0, 0, false)?,
        1
    );
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.modelling_selector, Some(1));
    assert_eq!(actor.animation_slot(7), Some(0x1801));
    assert_eq!(actor.shared_model_load.unwrap() & 0xa01, 0);
    Ok(())
}

#[test]
fn shared_actor_pending_counts_ready_branch_and_independent_deletion() -> io::Result<()> {
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let mut source = source();
    let a = actor(&mut world, 0);
    let b = actor(&mut world, 1);
    for id in [a, b] {
        assert_eq!(
            world.load_shared_actor_model_with_scripts(&mut source, None, id, 1, 0, false)?,
            0
        );
    }
    let key = Key {
        character: 3001,
        selector: 1,
    };
    let linked = Key {
        character: 3001,
        selector: 0x1801,
    };
    assert_eq!(
        world.load_shared_actor_model_with_scripts(&mut source, None, a, 1, 0, true)?,
        1
    );
    assert_eq!(world.model_resources.model(key).unwrap().references, 2);
    assert_eq!(world.actors.get(a).unwrap().shared_model_load, Some(1));
    world.prepare_pending_shared_model_reads(&mut source)?;
    world.shared_model_load_check_stage(&mut source)?;
    assert_eq!(
        world.actors.get(a).unwrap().model_load,
        ModelLoadState::Requested
    );
    world.model_resources.set_fast(true);
    world.run_shared_model_resources(&mut source)?;
    assert_eq!(
        world.actors.get(a).unwrap().model_load,
        ModelLoadState::Requested
    );
    world.shared_model_load_check_stage(&mut source)?;
    assert_eq!(world.actors.get(a).unwrap().shared_model_load, Some(0));
    assert!(!world.actors.get(a).unwrap().data_attached);
    let c = actor(&mut world, 2);
    assert_eq!(
        world.load_shared_actor_model_with_scripts(&mut source, None, c, 1, 0, true)?,
        1
    );
    assert_eq!(world.actors.get(c).unwrap().shared_model_load, Some(0));
    assert_eq!(world.actors.get(c).unwrap().animation_slot(7), None);
    world.remove_actor_with_scripts(&mut source, Some(&mut interpreter), a)?;
    assert_eq!(world.model_resources.model(key).unwrap().references, 2);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        2
    );
    world.remove_actor_with_scripts(&mut source, Some(&mut interpreter), b)?;
    assert_eq!(world.model_resources.model(key).unwrap().references, 1);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        1
    );
    Ok(())
}

struct VoltyPreloadSource {
    model: Source,
    animation: Arc<[u8]>,
    missing_kind: Option<u8>,
}
impl VoltyPreloadSource {
    fn new() -> Self {
        Self {
            model: source(),
            animation: Arc::from(b"Kods\0\0\0\0".as_slice()),
            missing_kind: None,
        }
    }
}
impl EventAssets for VoltyPreloadSource {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        _: u16,
        kind: u8,
        _: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        if self.missing_kind == Some(kind) {
            return Ok(None);
        }
        Ok(match kind {
            0 => Some(crate::character_files::SourceSpan {
                disk: 2302,
                offset: 0,
                length: self.model.bytes.len() as u64,
            }),
            1 | 3 | 5 | 6 => Some(crate::character_files::SourceSpan {
                disk: 2302,
                offset: 1024,
                length: self.animation.len() as u64,
            }),
            _ => None,
        })
    }
    fn prepare_character_file(
        &mut self,
        span: crate::character_files::SourceSpan,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(Some(if span.offset == 0 {
            self.model.bytes.clone()
        } else {
            self.animation.clone()
        }))
    }
}
fn volty_preload_command(
    world: &mut World,
    assets: &mut VoltyPreloadSource,
    interpreter: &mut crate::interpreter::Interpreter,
    opcode: u8,
    argument: u8,
    operands: Vec<u32>,
) -> io::Result<()> {
    use crate::commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    };
    let count = operands.len() as u8;
    let command = EngineRequest::Actor(ActorCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 2,
            script: 15,
        },
        command: DecodedCommand {
            offset: 12,
            header: 0x80000000
                | (u32::from(argument) << 16)
                | (u32::from(count) << 8)
                | u32::from(opcode),
            opcode,
            argument,
            operand_count: count,
            keep_going: true,
            operands,
        },
    });
    use crate::interpreter::ScriptHost;
    let mut host = WorldHost { world, assets };
    // Match Interpreter::request_with_script_values: false means the ordinary
    // host request still owns this command, as for command 0x20 mode 2 data
    // centre calls.
    let handled = host.prepare_script_request(&command, interpreter)?;
    if let Some(slot) = interpreter.slot(0) {
        host.slot_defaults(slot.defaults.character, slot.defaults.variant);
    }
    if !handled {
        interpreter.with_script_value_access(0, |values| match values {
            Some(values) => host.request_with_script_values(command, values),
            None => host.request(command),
        })?;
    }
    host.flush_script_side_effects(interpreter)
}
fn volty_preload_interpreter() -> crate::interpreter::Interpreter {
    crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    )
}
fn volty_preload_holds(world: &mut World, assets: &mut VoltyPreloadSource) -> bool {
    let mut record = crate::wait::TriggerRecord {
        kind: 2,
        flags: 0x18,
        ..Default::default()
    };
    super::super::triggers::check_trigger(&mut WorldHost { world, assets }, &mut record)
        .expect("model/animation loading predicate is owned")
}

#[test]
fn source_command20_volty_preload_admits_before_spawn_and_releases_counted_owners() -> io::Result<()>
{
    // Elwen and Ridley 15 both execute mode 2/model 1/animation 1401, wait for
    // loading, then their private motion creates and attaches these.
    const EFFECTS: [u32; 4] = [4176, 4177, 4188, 4189];
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.model_reads_idle = Some(true);
    let mut assets = VoltyPreloadSource::new();
    let mut interpreter = volty_preload_interpreter();
    for character in EFFECTS {
        volty_preload_command(
            &mut world,
            &mut assets,
            &mut interpreter,
            0x20,
            0x81,
            vec![character, 0x11, 0x00010001, 0x00011401],
        )?;
        let key = Key {
            character: character as u16,
            selector: 1,
        };
        assert_eq!(world.model_resources.model(key).unwrap().references, 1);
        assert_eq!(world.model_resources.model(key).unwrap().file.status, 2);
        for selector in [0x1401, 0x1801] {
            assert_eq!(
                world
                    .model_resources
                    .animation(Key { selector, ..key })
                    .unwrap()
                    .references,
                1
            );
        }
    }
    assert_eq!(
        world.actors.live(),
        0,
        "preload owns files without allocating effects"
    );
    assert!(volty_preload_holds(&mut world, &mut assets));
    let saved = crate::checkpoint::WorldState::capture(&world);
    let before = world.seeded_digest("volty-preload-pending".into());
    let mut completed = None;
    for _ in 0..2 {
        saved.restore(&mut world)?;
        assert_eq!(world.seeded_digest("volty-preload-pending".into()), before);
        let mut interpreter = volty_preload_interpreter();
        world.prepare_pending_shared_model_reads(&mut assets)?;
        assert!(
            volty_preload_holds(&mut world, &mut assets),
            "raw reads do not finish model development"
        );
        world.model_resources.set_fast(true);
        world.run_shared_model_resources(&mut assets)?;
        assert!(!volty_preload_holds(&mut world, &mut assets));
        for character in EFFECTS {
            volty_preload_command(
                &mut world,
                &mut assets,
                &mut interpreter,
                0x20,
                0x41,
                vec![character, 0x11, 0x00010001, 0x00011401],
            )?;
            let id = world.actors.find(character, 0).unwrap();
            assert!(
                !world.actors.get(id).unwrap().data_attached,
                "SC20 still does not attach"
            );
            volty_preload_command(
                &mut world,
                &mut assets,
                &mut interpreter,
                0x22,
                1,
                vec![character],
            )?;
            let actor = world.actors.get(id).unwrap();
            assert!(
                actor.data_attached && actor.anim.data_attached(),
                "the authored one-time SC22 succeeds"
            );
            assert!(!actor.render.no_render);
            assert_eq!(actor.animation_slot(2), Some(0x1401));
            assert_eq!(
                actor.animation.loaded_sources[2].as_deref(),
                Some(assets.animation.as_ref())
            );
            let key = Key {
                character: character as u16,
                selector: 1,
            };
            assert_eq!(world.model_resources.model(key).unwrap().references, 2);
            for selector in [0x1401, 0x1801] {
                assert_eq!(
                    world
                        .model_resources
                        .animation(Key { selector, ..key })
                        .unwrap()
                        .references,
                    2
                );
            }
            // The authored mode2 release drops only the preload ownership;
            // live actor model and both animation sources remain valid.
            volty_preload_command(
                &mut world,
                &mut assets,
                &mut interpreter,
                0x20,
                0x81,
                vec![character, 0x11, 0xffff0001, 0xffff1401],
            )?;
            assert!(world.actors.get(id).unwrap().data_attached);
            assert_eq!(world.model_resources.model(key).unwrap().references, 1);
            for selector in [0x1401, 0x1801] {
                assert_eq!(
                    world
                        .model_resources
                        .animation(Key { selector, ..key })
                        .unwrap()
                        .references,
                    1
                );
            }
            volty_preload_command(
                &mut world,
                &mut assets,
                &mut interpreter,
                0x21,
                0x81,
                vec![character, 1],
            )?;
            assert!(world.actors.get(id).is_none());
            assert!(world.model_resources.model(key).is_none());
            for selector in [0x1401, 0x1801] {
                assert!(
                    world
                        .model_resources
                        .animation(Key { selector, ..key })
                        .is_none()
                );
            }
        }
        let digest = world.seeded_digest("volty-preload-completed".into());
        if let Some(expected) = &completed {
            assert_eq!(&digest, expected);
        }
        completed = Some(digest);
    }
    Ok(())
}

#[test]
fn held_load_pass_clears_ready_bits_without_advancing_character_rates() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Debug, PlaybackPolicy::default());
    let mut source = source();
    let id = actor(&mut world, 0);
    world.load_shared_actor_model_with_scripts(&mut source, None, id, 1, 0, false)?;
    world.prepare_pending_shared_model_reads(&mut source)?;
    world.model_resources.set_fast(true);
    world.run_shared_model_resources(&mut source)?;
    let entry = world.actors.get_mut(id).unwrap();
    entry.halt_mask = 1;
    entry.auto_rate.play_transparency(0, 2, 12., None, 0.);
    let rates = entry.auto_rate.clone();
    assert_ne!(entry.shared_model_load, Some(0));
    world.poll_character_loads(&mut source, None)?;
    let entry = world.actors.get(id).unwrap();
    assert_eq!(entry.shared_model_load, Some(0));
    assert_eq!(entry.auto_rate, rates);
    assert_eq!(entry.halt_mask, 1);
    Ok(())
}
