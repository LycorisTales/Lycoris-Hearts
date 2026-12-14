use super::*;
use crate::actors::CreateOutcome;

struct Assets;
impl EventAssets for Assets {}

#[test]
fn repeated_script_portrait_create_reuses_actor_and_erase_leaves_no_orphans() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        panic!("hero")
    };
    world.actors.get_mut(hero).unwrap().data_attached = true;
    let mut assets = Assets;
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 3,
        script: 103,
    };
    let command = |argument: u8| DecodedCommand {
        offset: 0,
        header: (u32::from(argument) << 16) | 0x8b,
        opcode: 0x8b,
        argument,
        operand_count: 0,
        keep_going: false,
        operands: vec![],
    };
    // Script103 repeats Create when a list closes back to its top-level menu.
    for argument in [0x40, 0x40, 0x42, 0x40] {
        world.message_command(&mut assets, origin, &command(argument), Some((1, 0)), None)?;
        assert_eq!(world.messages.bustup.live(), 1);
        assert_eq!(
            world
                .actors
                .iter()
                .filter(|a| a.clone_of == Some(hero))
                .count(),
            1,
            "same-speaker Create, including slot changes, must not leak clones"
        );
    }
    world.message_command(&mut assets, origin, &command(0x80), Some((1, 0)), None)?;
    for _ in 0..8 {
        world.run_bustup(1.0);
    }
    assert_eq!(world.messages.bustup.live(), 0);
    assert_eq!(
        world.actors.iter().count(),
        1,
        "erase must leave only the real hero"
    );
    world.messages.bustup.suspended = true;
    world.message_command(&mut assets, origin, &command(0x40), Some((1, 0)), None)?;
    assert_eq!(
        world.actors.iter().count(),
        1,
        "a refused create must not allocate a clone"
    );
    Ok(())
}

/// Command 0x8B: an absent character returns -1 before the portrait is
/// drawn, so the slot's portrait is not retired or replaced.
#[test]
fn absent_character_leaves_the_bustup_slot_alone() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        panic!("hero")
    };
    world.actors.get_mut(hero).unwrap().data_attached = true;
    let mut assets = Assets;
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 3,
        script: 103,
    };
    let create = DecodedCommand {
        offset: 0,
        header: (0x40 << 16) | 0x8b,
        opcode: 0x8b,
        argument: 0x40,
        operand_count: 0,
        keep_going: false,
        operands: vec![],
    };
    world.message_command(&mut assets, origin, &create, Some((1, 0)), None)?;
    world.message_command(&mut assets, origin, &create, Some((5, 0)), None)?;
    let speaker = crate::message::SpeakerEntry {
        character: 1,
        variant: 0,
    };
    assert!(world.messages.bustup.search(speaker).is_some());
    assert_eq!(world.messages.bustup.live(), 1);
    Ok(())
}

#[test]
fn detach_retires_portrait_before_losing_its_source() -> io::Result<()> {
    for detach_clone in [false, true] {
        let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
        let CreateOutcome::Created(source) = world.actors.create(7, 0, None, 0)? else {
            panic!()
        };
        world.actors.get_mut(source).unwrap().data_attached = true;
        let speaker = crate::message::SpeakerEntry {
            character: 7,
            variant: 0,
        };
        let clone = world.attach_bustup_clone(speaker, 0, 0, None).unwrap();
        assert!(world.messages.bustup.create(0, speaker, 0, 0, Some(clone)));
        world.detach_actor_model(if detach_clone { clone.actor } else { source })?;
        assert_eq!(world.messages.bustup.live(), 0);
        assert!(world.actors.get(clone.actor).is_none());
        assert_eq!(
            world.actors.get(source).unwrap().data_attached,
            detach_clone
        );
        assert_eq!(world.actors.iter().count(), 1);
    }
    Ok(())
}

#[test]
fn active_portrait_follows_child_attachment_changes() -> io::Result<()> {
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    let mut random = crate::rng::EngineRandom::from_seed(1);
    for n in [7, 8] {
        world.actors.create(n, 0, None, 0)?;
        let id = world.actors.find(n, 0).unwrap();
        world.actors.get_mut(id).unwrap().data_attached = true;
    }
    let source = world.actors.find(7, 0).unwrap();
    let child = world.actors.find(8, 0).unwrap();
    let speaker = crate::message::SpeakerEntry {
        character: 7,
        variant: 0,
    };
    let clone = world.attach_bustup_clone(speaker, 0, 0, None).unwrap();
    assert!(world.messages.bustup.create(0, speaker, 0, 0, Some(clone)));
    let attachment = crate::placement::Attachment::CharacterBone {
        parent: source,
        bone: [0; 16],
        transform: Default::default(),
    };
    world
        .actors
        .set_attachment_native(child, Some(attachment))?;
    world.sync_bustup_children(&mut random)?;
    let copy = world.actors.children_native(clone.actor)[0];
    assert!(
        world
            .equipment_lists
            .get(clone.actor.index as usize)
            .is_none()
    );
    assert!(world.equipment_lists.get(copy.index as usize).is_none());
    assert_eq!(world.actors.get(copy).unwrap().clone_of, Some(child));
    world.sync_bustup_children(&mut random)?;
    assert_eq!(world.actors.children_native(clone.actor), vec![copy]);
    world.actors.set_attachment_native(child, None)?;
    world.sync_bustup_children(&mut random)?;
    assert!(world.actors.get(copy).is_none());
    world
        .actors
        .set_attachment_native(child, Some(attachment))?;
    world.sync_bustup_children(&mut random)?;
    world.detach_actor_model(child)?;
    assert_eq!(world.actors.iter().count(), 3);
    assert_eq!(world.messages.bustup.live(), 1);
    Ok(())
}
