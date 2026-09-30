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

#[test]
fn portrait_presentation_follows_nested_children_through_reinit_hide_fade_and_erase()
-> io::Result<()> {
    use crate::placement::{AttachedTransform, Attachment, Placement, Vector3};

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut sources = Vec::new();
    for (index, number) in [1, 4001, 4089].into_iter().enumerate() {
        let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
            panic!("source")
        };
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.placement.position = Vector3::new(20.0 + index as f32, -3.0, 7.0);
        if let Some(&parent) = sources.last() {
            actor.attachment = Some(Attachment::CharacterBone {
                parent,
                bone: [0; 16],
                transform: AttachedTransform {
                    local: actor.placement,
                    ..AttachedTransform::default()
                },
            });
        }
        sources.push(id);
    }
    let speaker = crate::message::SpeakerEntry {
        character: 1,
        variant: 0,
    };
    let clone = world.attach_bustup_clone(speaker, 0, 0x80).unwrap();
    assert!(
        world
            .messages
            .bustup
            .create(0, speaker, 0, 0x80, Some(clone))
    );
    world.drain_bustup_clones();
    let clones: Vec<_> = sources
        .iter()
        .map(|source| world.actors.clones_of(*source).next().unwrap().id)
        .collect();
    let retained: Vec<_> = clones
        .iter()
        .map(|id| {
            let actor = world.actors.get(*id).unwrap();
            (actor.placement, actor.attachment, actor.animation.clone())
        })
        .collect();
    assert_eq!(retained[0].0, Placement::default());
    assert_eq!(
        retained[1].0,
        world.actors.get(sources[1]).unwrap().placement
    );
    assert_eq!(
        retained[2].0,
        world.actors.get(sources[2]).unwrap().placement
    );
    for (index, id) in clones.iter().enumerate() {
        let actor = world.actors.get(*id).unwrap();
        assert_eq!(actor.specified_camera, Some(0));
        assert_eq!(actor.scissor, crate::message::bustup::clone_scissor(0x80));
        assert!(!actor.fog);
        assert!(!actor.render.no_render);
        if index > 0 {
            assert!(matches!(actor.attachment,
                Some(Attachment::CharacterBone { parent, .. }) if parent == clones[index - 1]));
        }
    }

    // ReInit reuses the whole tree, resets clipping and moves every handler
    // to the other portrait camera without resetting child transforms/SAF.
    assert!(world.messages.bustup.create(1, speaker, 1, 0, None));
    world.drain_bustup_clones();
    assert_eq!(world.actors.iter().count(), 6);
    for (id, (placement, attachment, animation)) in clones.iter().zip(&retained) {
        let actor = world.actors.get(*id).unwrap();
        assert_eq!(actor.specified_camera, Some(1));
        assert_eq!(actor.scissor, None);
        assert_eq!(actor.placement, *placement);
        assert_eq!(actor.attachment, *attachment);
        assert_eq!(&actor.animation, animation);
    }
    world.messages.bustup.set_visibility(1, false);
    world.drain_bustup_clones();
    assert!(
        clones
            .iter()
            .all(|id| world.actors.get(*id).unwrap().render.no_render)
    );
    world.messages.bustup.set_visibility(1, true);
    world.drain_bustup_clones();
    assert!(
        clones
            .iter()
            .all(|id| !world.actors.get(*id).unwrap().render.no_render)
    );
    world.messages.bustup.erase_start(1, 0.0, 4.0);
    world.run_bustup(1.0);
    for id in &clones {
        assert_eq!(world.actors.get(*id).unwrap().camera_fade.value, 0.75);
    }
    // The original actor and its attached props keep gameplay presentation.
    for id in &sources {
        let actor = world.actors.get(*id).unwrap();
        assert_eq!(actor.specified_camera, None);
        assert_eq!(actor.scissor, None);
        assert!(actor.fog);
        assert!(!actor.render.no_render);
        assert_eq!(actor.camera_fade.value, 1.0);
    }
    world.run_bustup(3.0);
    assert_eq!(world.messages.bustup.live(), 0);
    assert_eq!(world.actors.iter().count(), sources.len());
    assert!(clones.iter().all(|id| world.actors.get(*id).is_none()));
    Ok(())
}
