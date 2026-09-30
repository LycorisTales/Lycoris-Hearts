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
