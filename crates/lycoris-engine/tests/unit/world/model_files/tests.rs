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
        world.load_shared_actor_model(&mut source, id, 1, 0, false)?,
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
        world.load_shared_actor_model(&mut source, id, 0, 0, false)?,
        1
    );
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.modelling_selector, Some(1));
    assert_eq!(actor.animation_slot(7), Some(0x1801));
    assert_eq!(actor.shared_model_load.unwrap() & 0xa01, 0);
    Ok(())
}

#[test]
fn model_clone_guard_survives_animation_clone_unlink() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let source_id = actor(&mut world, 0);
    let id = actor(&mut world, 1);
    world.actors.get_mut(id).unwrap().clone_of = Some(source_id);
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .clone_source
            .is_none()
    );
    assert_eq!(
        world.load_shared_actor_model(&mut source(), id, 1, 0, false)?,
        -2
    );
    assert_eq!(world.actors.get(id).unwrap().modelling_selector, None);
    Ok(())
}

#[test]
fn shared_actor_direct_animation_keeps_raw_file_and_counted_decoded_owners() -> io::Result<()> {
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let mut bytes = b"SLZ\0".to_vec();
    bytes.extend_from_slice(&9u32.to_le_bytes());
    bytes.extend_from_slice(&9u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(b"animation");
    let mut source = Source {
        bytes: bytes.into(),
    };
    let a = actor(&mut world, 0);
    let b = actor(&mut world, 1);
    for id in [a, b] {
        world.actors.get_mut(id).unwrap().shared_model_load = Some(0);
    }
    let key = Key {
        character: 3001,
        selector: 0x801,
    };
    assert!(world.load_shared_actor_animation(&mut source, a, 0, key.selector)?);
    assert_eq!(world.actors.get(a).unwrap().shared_model_load, Some(4));
    assert!(world.actors.get(a).unwrap().animation.loaded_sources[0].is_none());
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.prepare_pending_shared_model_reads(&mut source)?;
    let node = world.model_resources.animation(key).unwrap();
    assert_eq!(node.file.status, 4);
    assert_eq!(node.file.data.as_deref(), Some(source.bytes.as_ref()));
    world.shared_model_load_check_stage(&mut source)?;
    assert_eq!(
        world.actors.get(a).unwrap().animation.loaded_sources[0].as_deref(),
        Some(b"animation".as_slice())
    );
    assert_eq!(world.actors.get(a).unwrap().shared_model_load, Some(0));
    assert!(world.load_shared_actor_animation(&mut source, b, 0, key.selector)?);
    assert_eq!(world.actors.get(b).unwrap().shared_model_load, Some(0));
    assert_eq!(
        world.actors.get(b).unwrap().animation.loaded_sources[0].as_deref(),
        Some(b"animation".as_slice())
    );
    assert!(world.load_shared_actor_animation(&mut source, a, 0, key.selector)?);
    assert_eq!(world.model_resources.animation(key).unwrap().references, 2);
    assert!(world.load_shared_actor_animation(&mut source, a, 0, 0)?);
    assert_eq!(world.model_resources.animation(key).unwrap().references, 1);
    world.remove_actor_with_scripts(&mut source, Some(&mut interpreter), b)?;
    assert!(world.model_resources.animation(key).is_none());
    checkpoint.restore(&mut world)?;
    assert_eq!(world.model_resources.animation(key).unwrap().file.status, 2);
    assert_eq!(world.actors.get(a).unwrap().shared_model_load, Some(4));
    world.prepare_pending_shared_model_reads(&mut source)?;
    world.shared_model_load_check_stage(&mut source)?;
    assert_eq!(
        world.actors.get(a).unwrap().animation.loaded_sources[0].as_deref(),
        Some(b"animation".as_slice())
    );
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
            world.load_shared_actor_model(&mut source, id, 1, 0, false)?,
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
        world.load_shared_actor_model(&mut source, a, 1, 0, true)?,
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
        world.load_shared_actor_model(&mut source, c, 1, 0, true)?,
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
#[test]
fn shared_actor_missing_status_clears_autoattach_and_restore_retains_pending() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let mut source = source();
    let id = actor(&mut world, 0);
    world.load_shared_actor_model(&mut source, id, 1, 0, true)?;
    assert_eq!(world.actors.get(id).unwrap().shared_model_load, Some(0x801));
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let digest = world.seeded_digest("pending-actor".into());
    world.model_resources.release_model(
        Key {
            character: 3001,
            selector: 1,
        },
        u32::MAX,
    );
    world.shared_model_load_check_stage(&mut source)?;
    assert_eq!(world.actors.get(id).unwrap().shared_model_load, Some(0));
    assert!(!world.actors.get(id).unwrap().data_attached);
    checkpoint.restore(&mut world)?;
    assert_eq!(world.actors.get(id).unwrap().shared_model_load, Some(0x801));
    assert_eq!(world.seeded_digest("pending-actor".into()), digest);
    Ok(())
}

struct RendererSource {
    inner: Source,
    metadata: bool,
}
impl EventAssets for RendererSource {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        character: u16,
        kind: u8,
        list: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        self.inner.character_file_span(character, kind, list)
    }
    fn prepare_character_file(
        &mut self,
        span: crate::character_files::SourceSpan,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.inner.prepare_character_file(span)
    }
    fn package_facts_for(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<PackageFacts>> {
        Ok(Some(PackageFacts {
            present: true,
            attributes: AttributeFacts {
                attach_flag: true,
                ..AttributeFacts::default()
            },
        }))
    }
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_colour::ColourModelLayout>>> {
        use crate::animation_colour::*;
        if !self.metadata {
            return Ok(None);
        }
        let nodes = [0, 0x80, 0x4000]
            .into_iter()
            .enumerate()
            .map(|(node, flags)| {
                let object = ColourObjectId {
                    tree_offset: 0,
                    node,
                };
                ColourModelNode {
                    source_node_type: 1,
                    source_group_shadow_volume: false,
                    render_flags: flags,
                    name_hash: 0,
                    name: [0; 16],
                    object,
                    destination: ColourDestination::Mesh(object),
                }
            })
            .collect();
        Ok(Some(Arc::new(ColourModelLayout { nodes })))
    }
}

#[test]
fn retail_delayed_attach_captures_renderer_birth_before_late_colour_metadata() -> io::Result<()> {
    use crate::world::global_visual::{ORDINARY_USA_VIRTUAL_GS, persistence::PersistenceState};
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(world.global_visual.renderer_constructor_flags(), 0x0b);
    let mut source = RendererSource {
        inner: source(),
        metadata: false,
    };
    let id = actor(&mut world, 0);
    world.actors.get_mut(id).unwrap().file =
        crate::placement::character_file(3001, lycoris_core::GameBuild::Usa);
    assert_eq!(
        world.load_shared_actor_model(&mut source, id, 1, 0, false)?,
        0
    );
    world.prepare_pending_shared_model_reads(&mut source)?;
    world.model_resources.set_fast(true);
    world.run_shared_model_resources(&mut source)?;
    world.shared_model_load_check_stage(&mut source)?;
    assert!(!world.actors.get(id).unwrap().data_attached);
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .renderer_constructors
            .is_none()
    );
    // GPU qualification is unrelated to file readiness. Turn off the sourced
    // constructor global before genuine AttachData; colour metadata is late.
    world
        .global_visual
        .install_virtual_gs(ORDINARY_USA_VIRTUAL_GS)?;
    world.global_visual.persistence = Some(PersistenceState {
        alpha_cap_enabled: false,
        ..PersistenceState::ordinary_main_loop()
    });
    assert!(world.attach_actor_model_handler(&mut source, id, false)?);
    let birth = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .renderer_constructors
        .unwrap();
    assert_eq!(birth.flags_59d, 0x09);
    assert!(birth.force_shadow_volume);
    assert!(world.actors.get(id).unwrap().animation.colours.is_none());
    let saved = crate::checkpoint::WorldState::capture(&world);
    let digest = world.seeded_digest(String::new());
    world
        .global_visual
        .persistence
        .as_mut()
        .unwrap()
        .alpha_cap_enabled = true;
    source.metadata = true;
    world.prepare_actor_renderer_constructors(&mut source, id)?;
    let flags = &world
        .actors
        .get(id)
        .unwrap()
        .animation
        .colours
        .as_ref()
        .unwrap()
        .persistence_flags;
    assert_eq!(flags, &vec![Some(0x0b), Some(0x09), Some(0x09)]);
    // Clone21928C..2192CC copies the source bit1, rather than rereading global.
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .colours
        .as_mut()
        .unwrap()
        .set_persistence_all(true);
    let crate::actors::CloneOutcome::Created(clone) =
        world.actors.create_clone(id, 0, 0x4000_00f0, 1)?
    else {
        panic!("clone was not admitted");
    };
    assert_eq!(
        world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .persistence_flags,
        vec![Some(0x09), Some(0x09), Some(0x09)]
    );
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest(String::new()), digest);
    source.metadata = true;
    world.prepare_actor_renderer_constructors(&mut source, id)?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .renderer_constructors,
        Some(birth)
    );
    assert!(world.detach_actor_model(id)?);
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .renderer_constructors
            .is_none()
    );
    world
        .global_visual
        .persistence
        .as_mut()
        .unwrap()
        .alpha_cap_enabled = true;
    assert!(world.attach_actor_model_handler(&mut source, id, false)?);
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .renderer_constructors
            .unwrap()
            .flags_59d,
        0x0b
    );
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .persistence_flags,
        vec![Some(0x0b), Some(0x0b), Some(0x0b)]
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
    // host request still owns this command, as for SC20 mode2 DataCentre calls.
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
    // Retail Elwen and Ridley15 both execute mode2/model1/animation1401,
    // wait for loading, then their private motion creates and attaches these.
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
fn source_command20_preload_preserves_raw_model_flags_and_permanent_references() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = VoltyPreloadSource::new();
    let mut interpreter = volty_preload_interpreter();
    let key = Key {
        character: 4176,
        selector: 1,
    };
    volty_preload_command(
        &mut world,
        &mut assets,
        &mut interpreter,
        0x20,
        0x81,
        vec![4176, 1, 0x80000601],
    )?;
    assert_eq!(
        world.model_resources.model(key).unwrap().references,
        0x80000000
    );
    // SC20's byte6 is raw bits1|2, not manager animation-kind ordinal6.
    assert!(
        world
            .model_resources
            .animation(Key {
                selector: 0x401,
                ..key
            })
            .is_none()
    );
    for selector in [0xc01, 0x1401, 0x1801] {
        assert_eq!(
            world
                .model_resources
                .animation(Key { selector, ..key })
                .unwrap()
                .references,
            0x80000000
        );
    }
    volty_preload_command(
        &mut world,
        &mut assets,
        &mut interpreter,
        0x20,
        0x81,
        vec![4176, 1, 0x00010001],
    )?;
    assert_eq!(
        world.model_resources.model(key).unwrap().references,
        0x80000001
    );
    volty_preload_command(
        &mut world,
        &mut assets,
        &mut interpreter,
        0x20,
        0x81,
        vec![4176, 1, 0xffff0001],
    )?;
    assert_eq!(
        world.model_resources.model(key).unwrap().references,
        0x80000000
    );
    assert_eq!(
        world
            .model_resources
            .animation(Key {
                selector: 0x1801,
                ..key
            })
            .unwrap()
            .references,
        0x80000000
    );
    volty_preload_command(
        &mut world,
        &mut assets,
        &mut interpreter,
        0x20,
        0x81,
        vec![4176, 1, 0x00000001],
    )?;
    assert!(world.model_resources.model(key).is_none());
    assert!(
        world
            .model_resources
            .animation(Key {
                selector: 0x1801,
                ..key
            })
            .is_none()
    );
    for selector in [0xc01, 0x1401] {
        assert_eq!(
            world
                .model_resources
                .animation(Key { selector, ..key })
                .unwrap()
                .references,
            0x80000000
        );
    }
    volty_preload_command(
        &mut world,
        &mut assets,
        &mut interpreter,
        0x20,
        0x81,
        vec![4176, 0x0c, 0x00000c01, 0x00001401],
    )?;
    for selector in [0xc01, 0x1401] {
        assert!(
            world
                .model_resources
                .animation(Key { selector, ..key })
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn source_command20_refused_preload_stops_later_loads_and_retains_earlier_owners() -> io::Result<()>
{
    use crate::commands::{DecodedCommand, request::RequestOrigin};
    // Exercise both ordered-mutation owners. Kind0 refuses the first model;
    // kind3 refuses animation0c01 after a model has already been retained.
    for with_scripts in [false, true] {
        for missing_kind in [0, 3] {
            let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
            let mut assets = VoltyPreloadSource::new();
            assets.missing_kind = Some(missing_kind);
            let mut interpreter = volty_preload_interpreter();
            let operands = if missing_kind == 0 {
                vec![4176, 0x11, 0x00010001, 0x00011401]
            } else {
                vec![4176, 0x19, 0x00010001, 0x00010c01, 0x00011401]
            };
            let command = DecodedCommand {
                offset: 12,
                header: 0,
                opcode: 0x20,
                argument: 0x81,
                operand_count: operands.len() as u8,
                keep_going: true,
                operands,
            };
            let origin = RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 2,
                script: 15,
            };
            let mutation = world.decode_actor_mutation(&command, None).unwrap();
            if with_scripts {
                world.apply_mutation_with_scripts(
                    &mut assets,
                    origin,
                    0x20,
                    mutation,
                    &mut interpreter,
                )?;
            } else {
                world.apply_mutation(&mut assets, origin, 0x20, mutation, None)?;
            }
            let key = Key {
                character: 4176,
                selector: 1,
            };
            assert_eq!(world.actors.live(), 0);
            assert_eq!(
                world.model_resources.model(key).map(|node| node.references),
                (missing_kind != 0).then_some(1)
            );
            assert_eq!(
                world
                    .model_resources
                    .animation(Key {
                        selector: 0x1801,
                        ..key
                    })
                    .map(|node| node.references),
                (missing_kind != 0).then_some(1)
            );
            for selector in [0x0c01, 0x1401] {
                assert!(
                    world
                        .model_resources
                        .animation(Key { selector, ..key })
                        .is_none(),
                    "later source admission must stop at the refused load: scripts={with_scripts}, missing={missing_kind}"
                );
            }
            // This later file exists and independently admits: its absence
            // above is command control flow, not a fixture-wide source refusal.
            volty_preload_command(
                &mut world,
                &mut assets,
                &mut interpreter,
                0x20,
                0x81,
                vec![4176, 0x10, 0x00011401],
            )?;
            assert_eq!(
                world
                    .model_resources
                    .animation(Key {
                        selector: 0x1401,
                        ..key
                    })
                    .unwrap()
                    .references,
                1
            );
        }
    }
    Ok(())
}
