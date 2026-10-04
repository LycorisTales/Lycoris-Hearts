use super::*;
use crate::{
    actors::CreateOutcome,
    animation_context::AnimDatContext,
    animation_driver::{
        ActorPose, AnimationStage, ClipAddress, PoseOutcome, PoseRequest, ResolvedClip,
    },
    checkpoint::WorldState,
    complement::{AnimationRequest, ClipFacts, SwitchArm, behaviour},
    flags::EventFlags,
    rng::EngineRandom,
    world::PlaybackPolicy,
};
use lycoris_core::GameBuild;
use std::sync::Arc;

fn private_program(onset: &[u32], cleanup: &[u32]) -> Arc<[u8]> {
    let mut words = vec![0x0144_5645u32, 0, 0, 0xb000_00f0];
    words.extend_from_slice(onset);
    let resume = words.len() as u32;
    words.push(0x1000_00f0);
    let end = words.len() as u32;
    words.push(0x7000_00f0);
    words.extend_from_slice(cleanup);
    words.push(0);
    words[2] = words.len() as u32;
    words.extend([3, 3, resume, end]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

struct Source {
    old: Arc<[u8]>,
    incoming: Arc<[u8]>,
    fetched: Vec<u32>,
}
impl EventAssets for Source {
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_colour::ColourModelLayout>>> {
        Ok(Some(Arc::new(crate::animation_colour::ColourModelLayout {
            nodes: Vec::new(),
        })))
    }
    fn animation_binding_tracks(
        &mut self,
        _: ClipAddress,
    ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
        Ok(Some(Vec::new()))
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 100.0,
                had_controller,
                ..Default::default()
            },
            tracks: 0,
            root_track: None,
            root_rotation_track: None,
            last_key_frame: 100.0,
        }))
    }
    fn animation_script(&mut self, clip: ClipAddress) -> io::Result<Option<Arc<[u8]>>> {
        self.fetched.push(clip.index);
        Ok(Some(if clip.index == 25 {
            self.old.clone()
        } else {
            self.incoming.clone()
        }))
    }
    fn sample_pose(
        &mut self,
        _: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(0)?;
        pose.clear();
        Ok(Some(PoseOutcome::default()))
    }
}

fn fixture(cleanup: &[u32]) -> io::Result<(World, ActorId, Source, Interpreter)> {
    fixture_repeating(cleanup, 0, 0.0)
}

fn fixture_repeating(
    cleanup: &[u32],
    repeats: i32,
    end_frame: f32,
) -> io::Result<(World, ActorId, Source, Interpreter)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        return Err(io::Error::other("fixture actor not created"));
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 5122);
    actor.collision_present = true;
    actor.floor.attribute = 2;
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 25,
            slot: 3,
            repeats,
            end_frame,
            context: AnimDatContext {
                event_words: [0xabc; 10],
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
    let mut source = Source {
        // Ant1519#3.1/51 uses the same collision mask on attack onset
        // and restores it in its kind7 block when interrupted before frame24.
        old: private_program(&[0x8000_022f, 2, 0], cleanup),
        incoming: private_program(
            &[
                0x8000_0314,
                0x210,
                84,
                0x1f00_0475, // own current motion number
                0x8000_0314,
                0x110,
                85,
                1000, // incoming private local
                0x8000_0314,
                0x110,
                86,
                80, // cleanup's publication must already be visible
            ],
            &[],
        ),
        fetched: Vec::new(),
    };
    world.animation.take_switch(
        &mut world.actors,
        &mut source,
        id,
        SwitchArm::NothingRunning,
        1.0,
    )?;
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(37),
    );
    interpreter.values.global[0] = 0x1234;
    seek_current(&mut world, &mut source, &mut interpreter, id, 1.0)?;
    assert_eq!(world.actors.get(id).unwrap().floor.attribute & 2, 0);
    Ok((world, id, source, interpreter))
}

fn queue(world: &mut World, id: ActorId, index: u32) {
    assert!(world.animation.park_direct(
        &mut world.actors,
        id,
        AnimationRequest {
            index,
            slot: 3,
            behaviour: behaviour::REPLACE,
            context: AnimDatContext {
                event_words: [0xdef; 10],
                ..Default::default()
            },
            ..Default::default()
        }
    ));
}

fn main(world: &mut World, source: &mut Source, interpreter: &mut Interpreter) -> io::Result<()> {
    world.run_actor_stages(
        source,
        1.0,
        Some(interpreter),
        &[AnimationStage::AllAnimationProcess],
        false,
    )
}

fn grounded_cleanup() -> Vec<u32> {
    vec![
        0x8000_022f,
        2,
        2,
        0x8000_0314,
        0x210,
        80,
        0x1f00_0475, // reads the outgoing controller before replacement
        0x8000_0314,
        0x110,
        81,
        1000,
        0x8000_0314,
        0x110,
        82,
        0,
        0x8000_0314,
        0x110,
        83,
        0,
        0x8000_0314,
        0xf11,
        87,
        1, // count real cleanup executions
    ]
}

#[test]
fn interrupted_attack_cleanup_precedes_incoming_private_context_and_replays() -> io::Result<()> {
    let (mut world, id, mut source, mut interpreter) = fixture(&grounded_cleanup())?;
    queue(&mut world, id, 16);
    let before_count = world.actors.get(id).unwrap().animation.direct_motion_count;
    let saved = WorldState::capture(&world);
    let saved_interpreter = interpreter.clone();
    let mut expected_random = interpreter.random.clone();
    let first = expected_random.next_event_value();
    expected_random.next_event_value();
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter = saved_interpreter.clone();
        }
        source.fetched.clear();
        main(&mut world, &mut source, &mut interpreter)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.floor.attribute & 2, 2);
        assert_eq!(actor.anim.running().unwrap().index, 16);
        assert_eq!(actor.animation.direct_motion_count, before_count);
        assert_eq!(actor.anim.parked(), 0);
        assert_eq!(interpreter.values.global[80], 25);
        assert_eq!(interpreter.values.global[81], 0xabc);
        assert_eq!(interpreter.values.global[82], 0x1234);
        assert_eq!(interpreter.values.global[83], first);
        assert_eq!(interpreter.values.global[84], 16);
        assert_eq!(interpreter.values.global[85], 0xdef);
        assert_eq!(interpreter.values.global[86], 25);
        assert_eq!(interpreter.values.global[87], 1);
        assert_eq!(interpreter.random, expected_random);
        assert_eq!(interpreter.slots(), saved_interpreter.slots());
        assert_eq!(source.fetched, vec![16], "old payload stays retained");
        assert!(actor.animation.script.cleanup_slot.is_none());
        traces.push(world.seeded_digest("interrupted-private-cleanup".into()));
        main(&mut world, &mut source, &mut interpreter)?;
        assert_eq!(interpreter.values.global[87], 1);
        assert_eq!(interpreter.random, expected_random);
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn restarting_the_same_controller_also_stops_its_old_private_record() -> io::Result<()> {
    let (mut world, id, mut source, mut interpreter) = fixture(&grounded_cleanup())?;
    queue(&mut world, id, 25);
    main(&mut world, &mut source, &mut interpreter)?;
    assert_eq!(interpreter.values.global[80], 25);
    assert_eq!(interpreter.values.global[81], 0xabc);
    assert_eq!(interpreter.values.global[87], 1);
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.anim.running().unwrap().index, 25);
    assert_eq!(
        actor.floor.attribute & 2,
        0,
        "new attack onset is still authored"
    );
    assert_eq!(
        actor.animation.script.current_slot().unwrap().values.local[0],
        0xdef
    );
    Ok(())
}

#[test]
fn cleanup_can_spawn_an_actor_and_append_a_motion_without_losing_the_successor() -> io::Result<()> {
    let mut cleanup = grounded_cleanup();
    cleanup.extend([
        0x8001_0220,
        1142,
        0, // native create, no model load
        0x8000_0223,
        0,
        0x0400_0012, // direct motion18 after the existing motion16
    ]);
    let (mut world, id, mut source, mut interpreter) = fixture(&cleanup)?;
    queue(&mut world, id, 16);
    main(&mut world, &mut source, &mut interpreter)?;
    assert!(world.actors.find(1142, 0).is_some());
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.anim.running().unwrap().index, 16);
    assert_eq!(actor.anim.next_parked().unwrap().index, 18);
    assert_eq!(interpreter.values.global[87], 1);
    assert_eq!(interpreter.slots().len(), crate::interpreter::SLOT_COUNT);
    Ok(())
}

#[test]
fn recursive_stop_during_switch_cleanup_cancels_the_ring_without_replaying_cleanup()
-> io::Result<()> {
    let mut cleanup = grounded_cleanup();
    cleanup.push(0x8000_0025);
    let (mut world, id, mut source, mut interpreter) = fixture(&cleanup)?;
    queue(&mut world, id, 16);
    main(&mut world, &mut source, &mut interpreter)?;
    let actor = world.actors.get(id).unwrap();
    assert!(actor.anim.running().is_none());
    assert!(actor.animation.clip.is_none());
    assert_eq!(actor.anim.parked(), 0);
    assert_eq!(actor.floor.attribute & 2, 2);
    assert_eq!(interpreter.values.global[87], 1);
    assert!(source.fetched.iter().all(|&index| index == 25));
    assert!(actor.animation.script.cleanup_slot.is_none());
    assert_eq!(interpreter.slots().len(), crate::interpreter::SLOT_COUNT);
    Ok(())
}

#[test]
fn controller_only_switch_refuses_live_private_cleanup_before_mutation() -> io::Result<()> {
    let (mut world, id, mut source, _interpreter) = fixture(&grounded_cleanup())?;
    queue(&mut world, id, 16);
    let before = world.seeded_digest("switch-needs-interpreter".into());
    let error = world
        .animation
        .take_switch(
            &mut world.actors,
            &mut source,
            id,
            SwitchArm::ForcedReplace,
            1.0,
        )
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(
        error
            .to_string()
            .contains("outgoing private-script interpreter")
    );
    assert_eq!(
        world.seeded_digest("switch-needs-interpreter".into()),
        before
    );
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .anim
            .next_parked()
            .unwrap()
            .index,
        16
    );
    Ok(())
}

#[test]
fn lap_and_explicit_frame_seek_keep_the_current_private_owner() -> io::Result<()> {
    let (mut world, id, mut source, mut interpreter) =
        fixture_repeating(&grounded_cleanup(), 2, 2.0)?;
    let random = interpreter.random.clone();
    main(&mut world, &mut source, &mut interpreter)?;
    main(&mut world, &mut source, &mut interpreter)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.anim.remaining_repeats(), Some(1));
    assert_eq!(actor.anim.counter(), 0.0);
    assert_eq!(interpreter.values.global[87], 0);
    assert_eq!(actor.floor.attribute & 2, 0);
    assert_eq!(source.fetched, vec![25]);
    assert_eq!(interpreter.random, random);

    world.actors.get_mut(id).unwrap().anim.request_frame(1.0);
    main(&mut world, &mut source, &mut interpreter)?;
    assert_eq!(world.actors.get(id).unwrap().anim.counter(), 1.0);
    assert_eq!(interpreter.values.global[87], 0);
    assert_eq!(source.fetched, vec![25]);
    assert_eq!(interpreter.random, random);
    Ok(())
}
