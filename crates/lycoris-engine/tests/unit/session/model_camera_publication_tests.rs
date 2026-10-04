use super::*;
use crate::{
    actors::{CloneOutcome, CreateOutcome},
    checkpoint::WorldState,
};

fn published(world: &World, id: ActorId) -> io::Result<ActorPresentation> {
    presentation(&world.actors, &world.object_registration)
        .into_iter()
        .find(|actor| actor.id == id)
        .ok_or_else(|| io::Error::other("camera fixture actor was not published"))
}

#[test]
fn ordinary_attachment_clone_and_detachment_publish_independent_camera_and_bucket_facts()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(source) = world.actors.create(4174, 0, None, 0)? else {
        return Err(io::Error::other("camera fixture actor was not created"));
    };
    assert_eq!(published(&world, source)?.model_camera_binding(), None);
    world
        .actors
        .get_mut(source)
        .ok_or_else(|| io::Error::other("actor missing"))?
        .data_attached = true;
    assert_eq!(
        published(&world, source)?.model_camera_binding(),
        Some(ModelCameraBinding::Attached)
    );
    let CloneOutcome::Created(clone) = world.actors.create_clone(source, 0, 0x4000_00f0, 1)? else {
        return Err(io::Error::other("camera fixture clone was refused"));
    };
    assert_eq!(
        published(&world, clone)?.model_camera_binding(),
        Some(ModelCameraBinding::Inherited)
    );
    assert!(ModelCameraBinding::Attached.sets_screen_bucket());
    assert!(!ModelCameraBinding::Inherited.sets_screen_bucket());
    assert_eq!(published(&world, clone)?.bustup_camera, None);
    // SC2D owns the portrait context separately from the model's pointer.
    world
        .actors
        .get_mut(clone)
        .ok_or_else(|| io::Error::other("clone missing"))?
        .specified_camera = Some(1);
    let portrait = published(&world, clone)?;
    assert_eq!(portrait.bustup_camera, Some(1));
    assert_eq!(
        portrait.model_camera_binding(),
        Some(ModelCameraBinding::Inherited)
    );
    let checkpoint = WorldState::capture(&world);
    let interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    // World::seeded_digest extends the supplied published digest with private
    // owners. Use the production publisher here: a constant string deliberately
    // omits TickSnapshot's existing data_attached hash and cannot observe it.
    let retained_snapshot = battle_digest_publication_tests::snapshot_for(&world, &interpreter)?;
    let retained_digest = world.seeded_digest(retained_snapshot.digest());
    world
        .actors
        .get_mut(source)
        .ok_or_else(|| io::Error::other("actor missing"))?
        .data_attached = false;
    assert_eq!(published(&world, source)?.model_camera_binding(), None);
    let detached_snapshot = battle_digest_publication_tests::snapshot_for(&world, &interpreter)?;
    assert_ne!(detached_snapshot.digest(), retained_snapshot.digest());
    assert_ne!(
        world.seeded_digest(detached_snapshot.digest()),
        retained_digest
    );
    assert_eq!(
        published(&world, clone)?.model_camera_binding(),
        Some(ModelCameraBinding::Inherited)
    );
    assert_eq!(published(&world, clone)?.bustup_camera, Some(1));
    checkpoint.restore(&mut world)?;
    assert_eq!(
        published(&world, source)?.model_camera_binding(),
        Some(ModelCameraBinding::Attached)
    );
    assert_eq!(
        published(&world, clone)?.model_camera_binding(),
        Some(ModelCameraBinding::Inherited)
    );
    let restored_snapshot = battle_digest_publication_tests::snapshot_for(&world, &interpreter)?;
    assert_eq!(restored_snapshot.digest(), retained_snapshot.digest());
    assert_eq!(
        world.seeded_digest(restored_snapshot.digest()),
        retained_digest
    );
    assert_eq!(published(&world, clone)?.bustup_camera, Some(1));
    Ok(())
}

#[test]
fn refreshed_battle_talk_publishes_portrait_actor_and_live_bustup_together() -> io::Result<()> {
    use crate::message::{SpeakerEntry, bustup::CloneAttachment};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(source) = world.actors.create(45, 0, None, 0)? else {
        return Err(io::Error::other("portrait source fixture absent"));
    };
    // USA 282978..282988 refuses clones before the source model is attached.
    // Match the settled model owner used by the neighboring camera fixture.
    world.actors.get_mut(source).unwrap().data_attached = true;
    let CloneOutcome::Created(clone) = world.actors.create_clone(source, 0, 0x4000_00f0, 1)? else {
        return Err(io::Error::other("portrait clone fixture absent"));
    };
    world.actors.get_mut(clone).unwrap().specified_camera = Some(0);
    world.messages.bustup.configure_camera(640, 480, true);
    let speaker = SpeakerEntry {
        character: 45,
        variant: 0,
    };
    assert!(world.messages.bustup.disp(
        17,
        speaker,
        0,
        1,
        0x21,
        5.0,
        0x3bcf90,
        Some(CloneAttachment {
            actor: clone,
            offsets: None
        })
    ));
    // Battle scripts refresh TalkRuntime after World::run_bustup. Its own
    // snapshot correctly lacks the independently owned portrait metadata.
    world.talk.snapshot = world.talk.runtime.snapshot(17);
    assert!(world.talk.snapshot.bustup.slots.iter().all(Option::is_none));
    let interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    let checkpoint = WorldState::capture(&world);
    let mut digest = None;
    for _ in 0..2 {
        let snapshot = battle_digest_publication_tests::snapshot_for(&world, &interpreter)?;
        let actor = snapshot
            .actors
            .iter()
            .find(|actor| actor.id == clone)
            .unwrap();
        let slot = usize::from(actor.bustup_camera.unwrap());
        let portrait = snapshot.message.bustup.slots[slot].unwrap();
        assert_eq!(portrait.clone.unwrap(), clone);
        assert_eq!(portrait.character, speaker);
        assert_eq!(snapshot.message.bustup, world.messages.bustup.publish());
        if let Some(expected) = &digest {
            assert_eq!(&snapshot.digest(), expected);
        } else {
            digest = Some(snapshot.digest());
        }
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}
