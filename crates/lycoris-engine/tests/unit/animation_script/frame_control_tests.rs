use super::*;
use crate::{
    actors::CreateOutcome,
    animation_driver::{ActorPose, ClipAddress, PoseOutcome, PoseRequest},
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    complement::{AnimationRequest, ClipFacts},
    flags::EventFlags,
    rng::EngineRandom,
    world::PlaybackPolicy,
};
use std::sync::Arc;
/// Full Run has consumed Character+10. Preserve the numerical motion check
/// through applied local travel, and independently require pending consumption.
fn applied_root_step(actor: &crate::actors::Actor, before: [f32; 3]) -> [f32; 3] {
    assert_eq!(
        actor.animation.root_delta, [0.0; 3],
        "Reflect consumed the pending step"
    );
    assert!(!actor.animation.root_delta_world_space);
    assert!(!actor.animation.root_delta_native_frame);
    assert!(
        actor.render.differential_motion,
        "fixture admits applied translation"
    );
    let after = actor.local_position().as_array();
    std::array::from_fn(|lane| after[lane] - before[lane])
}

struct Samples {
    payload: Option<Arc<[u8]>>,
    frames: Vec<f32>,
}
impl EventAssets for Samples {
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
        let mut name = [0; 16];
        name[..7].copy_from_slice(b"MoveBox");
        Ok(Some(vec![crate::animation_colour::ColourControllerTrack {
            name,
            name_hash: 0,
            lookup_name: false,
            channels: vec![crate::animation_colour::ControllerChannel {
                type_id: 1,
                selector: 0,
                axis: 0,
                per_object_flag: 0,
                parameter_kind: 0,
                key_count: 1,
                parameter: Vec::new(),
            }],
        }]))
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had: bool,
    ) -> io::Result<Option<crate::animation_driver::ResolvedClip>> {
        Ok(Some(crate::animation_driver::ResolvedClip {
            clip: ClipFacts {
                length: 100.0,
                root_position_type: Some(1),
                had_controller: had,
                ..Default::default()
            },
            tracks: 1,
            root_track: Some(0),
            root_rotation_track: None,
            last_key_frame: 100.0,
        }))
    }
    fn animation_script(&mut self, _: ClipAddress) -> io::Result<Option<Arc<[u8]>>> {
        Ok(self.payload.clone())
    }
    fn sample_pose(
        &mut self,
        r: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        self.frames.push(r.frame);
        pose.prepare(1)?;
        pose.clear();
        pose.row_mut(0).unwrap().position = Some([r.frame, 0.0, 0.0]);
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
}
fn command(frame: f32) -> EngineRequest {
    EngineRequest::Actor(ActorCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 1,
        },
        command: DecodedCommand {
            offset: 12,
            header: 0x24,
            opcode: 0x24,
            argument: 0,
            operand_count: 2,
            keep_going: false,
            operands: vec![4, frame.to_bits()],
        },
    })
}
fn fixture() -> io::Result<(World, ActorId, Interpreter)> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (1141, 0);
    let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.render.differential_motion = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 5122);
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(
        &mut Samples {
            payload: None,
            frames: vec![],
        },
        1.0,
    )?;
    Ok((
        world,
        id,
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1)),
    ))
}
fn program() -> Arc<[u8]> {
    // Frame0 requests frame5; frame10 sets live speed2. Paired yield markers.
    let words = [
        0x01445645u32,
        0,
        14,
        0xb00000f0,
        0x80000224,
        4,
        5.0f32.to_bits(),
        0x100000f0,
        0xb0000af0,
        0x80000224,
        1,
        2.0f32.to_bits(),
        0x100000f0,
        0x700000f0,
        5,
        3,
        7,
        8,
        12,
        13,
    ];
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}
#[test]
fn provider_error_preserves_private_owner_and_restore() -> io::Result<()> {
    struct Fails;
    impl EventAssets for Fails {
        fn animation_script(&mut self, _: ClipAddress) -> io::Result<Option<Arc<[u8]>>> {
            Err(io::Error::other("script provider failed"))
        }
    }
    let (mut world, id, mut interpreter) = fixture()?;
    let state = AnimationScript {
        slot: Some(ScriptSlot::empty(48)),
        previous: 17.0,
        next_frame: 23,
        ..Default::default()
    };
    world.actors.get_mut(id).unwrap().animation.script = state.clone();
    let saved = WorldState::capture(&world);
    for _ in 0..2 {
        let error = run(&mut world, &mut Fails, &mut interpreter, id, 1.0).unwrap_err();
        assert!(error.to_string().contains("script provider failed"));
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.animation.script, state);
        assert_eq!(
            actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE,
            0
        );
        saved.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn malformed_seek_retains_loaded_payload_and_reproduces_error_after_restore() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let payload: Arc<[u8]> = Arc::from([1u8, 2, 3]);
    let mut assets = Samples {
        payload: Some(payload.clone()),
        frames: vec![],
    };
    assert!(run(&mut world, &mut assets, &mut interpreter, id, 1.0).is_err());
    let state = world.actors.get(id).unwrap().animation.script.clone();
    assert_eq!(
        state.slot.as_ref().unwrap().payload.as_ref(),
        Some(&payload)
    );
    assert_eq!(
        state.switches,
        world.actors.get(id).unwrap().animation.switches
    );
    let saved = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    for _ in 0..2 {
        assert!(seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0).is_err());
        assert_eq!(world.actors.get(id).unwrap().animation.script, state);
        assert_eq!(interpreter.slots(), slots);
        saved.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn fractional_loop_samples_endpoint_reset_and_overshoot_with_world_restore() -> io::Result<()> {
    let (mut world, id, _) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            repeats: -1,
            end_frame: 2.5,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?; // switch at frame0
    world.run_actors(&mut assets, 1.0)?;
    world.run_actors(&mut assets, 1.0)?; // immediately before the lap
    assert_eq!(world.actors.get(id).unwrap().anim.counter(), 2.0);
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        assets.frames.clear();
        let mut trace = Vec::new();
        for run in 0..6 {
            let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
            world.run_actors(&mut assets, 1.0)?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(applied_root_step(actor, before_root_step), [1.0, 0.0, 0.0]);
            if run == 0 {
                assert_eq!(
                    assets.frames,
                    [2.5, 0.0, 0.5],
                    "endpoint before reset baseline before overshoot pose"
                );
            }
            trace.push((
                actor.local_position(),
                actor.anim.counter(),
                actor.animation.root_delta,
                world.seeded_digest("loop-root".into()),
            ));
        }
        traces.push((assets.frames.clone(), trace));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn new_clip_private_frame_callback_precedes_first_pose_and_restores() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let mut assets = Samples {
        payload: Some(program()),
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            ..Default::default()
        })
        .unwrap();
    let saved = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut results = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        assets.frames.clear();
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.counter(), 5.0);
        assert!(actor.anim.frame_pending());
        assert_eq!(actor.animation.pose.frame(), 5.0);
        assert_eq!(
            actor.animation.pose.row(0).unwrap().position,
            Some([5.0, 0.0, 0.0])
        );
        assert_eq!(assets.frames.last(), Some(&5.0));
        results.push((
            assets.frames.clone(),
            actor.animation.script.clone(),
            world.seeded_digest("switch-script-phase".into()),
        ));
    }
    assert_eq!(results[0], results[1]);
    Ok(())
}

#[test]
fn queued_successor_samples_nonzero_start_without_carrying_overshoot_and_restores() -> io::Result<()>
{
    let (mut world, id, _) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            end_frame: 2.5,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 3,
            slot: 3,
            behaviour: 2,
            start_frame: 3.0,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    world.run_actors(&mut assets, 1.0)?;
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        assets.frames.clear();
        let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
        world.run_actors(&mut assets, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(assets.frames, [2.5, 3.0, 3.0]);
        assert_eq!(actor.anim.counter(), 3.0);
        assert_eq!(
            applied_root_step(actor, before_root_step),
            [0.5, 0.0, 0.0],
            "queued arm2 retains outgoing half-frame but carries no incoming overshoot"
        );
        traces.push((
            assets.frames.clone(),
            actor.local_position(),
            world.seeded_digest("successor-root".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn private_seek_callback_precedes_overshoot_on_successor_and_loop_with_restore() -> io::Result<()> {
    for looping in [false, true] {
        let (mut world, id, mut interpreter) = fixture()?;
        let mut assets = Samples {
            payload: None,
            frames: vec![],
        };
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_animation(AnimationRequest {
                index: 2,
                slot: 3,
                behaviour: 3,
                end_frame: 2.5,
                repeats: if looping { -1 } else { 0 },
                ..Default::default()
            })
            .unwrap();
        world.run_actors(&mut assets, 1.0)?;
        if !looping {
            world
                .actors
                .get_mut(id)
                .unwrap()
                .anim
                .set_animation(AnimationRequest {
                    index: 3,
                    slot: 3,
                    behaviour: 2,
                    ..Default::default()
                })
                .unwrap();
        }
        world.run_actors(&mut assets, 1.0)?;
        world.run_actors(&mut assets, 1.0)?;
        assets.payload = Some(program());

        run(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            assets.frames.clear();
            let prior = world.actors.get(id).unwrap().animation.pose.clone();
            let result = world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter));
            if looping {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("re-entry budget exhausted")
                );
            } else {
                result?;
            }
            let actor = world.actors.get(id).unwrap();
            assert_eq!(
                actor.anim.counter(),
                if looping { 5.5 + 2.5 * 1023.0 } else { 5.0 },
                "each native loop reuses its callback counter before adding its own remainder"
            );
            if looping {
                assert_eq!(
                    actor.animation.pose, prior,
                    "the first re-entry counter is not a completed native pose"
                );
                assert!(actor.animation.script.slot.is_some());
            } else {
                assert_eq!(actor.animation.pose.frame(), 5.0);
            }
            assert!(actor.anim.frame_pending());
            assert_eq!(
                actor.animation.script.previous,
                if looping { 0.0 } else { 5.0 },
                "loop seeks retain reset bounds; final successor marker pass observes its endpoint"
            );
            if looping {
                assert_eq!(assets.frames.len(), 2048);
                assert!(
                    assets.frames.chunks_exact(2).all(|pair| pair == [2.5, 0.0]),
                    "each native backedge evaluates the endpoint then resets before its callback"
                );
            } else {
                assert_eq!(assets.frames, [2.5, 0.0, 5.0]);
            }
            traces.push((
                actor.animation.script.clone(),
                world.seeded_digest("seek-overshoot".into()),
            ));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn finite_reentry_invokes_finish_before_pending_frame_seek_and_restores() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            end_frame: 2.5,
            repeats: 1,
            ..Default::default()
        })
        .unwrap();
    for _ in 0..3 {
        world.run_actors(&mut assets, 1.0)?;
    }
    assets.payload = Some(program());
    run(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    let saved = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        assets.frames.clear();
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.counter(), 5.5);
        assert_eq!(actor.anim.running().unwrap().index, 2);
        assert_eq!(actor.animation.pose.frame(), 5.5);
        assert!(!actor.anim.frame_pending());
        assert_eq!(
            actor.animation.direct_motion_count, 0,
            "virtual finish ran exactly once before the frame cancellation"
        );
        assert_eq!(actor.animation.motion_status, 0);
        assert_eq!(assets.frames, [2.5, 0.0, 2.5, 5.5, 5.5]);
        traces.push(world.seeded_digest("post-finish-frame".into()));
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        assert!(
            world.actors.get(id).unwrap().anim.running().is_none(),
            "next derived Main stops the now-unowned clip"
        );
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn direct_motion_count_tracks_queued_chain_and_restores_each_completion() -> io::Result<()> {
    let (mut world, id, _) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            end_frame: 3.0,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    for (index, end) in [(3, 2.0), (4, 1.0)] {
        assert!(world.animation.park_direct(
            &mut world.actors,
            id,
            AnimationRequest {
                index,
                slot: 3,
                behaviour: 2,
                end_frame: end,
                ..Default::default()
            }
        ));
    }
    assert_eq!(
        world.actors.get(id).unwrap().animation.direct_motion_count,
        3,
        "first ordinary direct request counts the pre-existing active clip"
    );
    assert_eq!(world.actors.get(id).unwrap().animation.motion_status, 2);
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("direct-chain".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 2;
    assert_ne!(world.seeded_digest("direct-chain".into()), digest);
    saved.restore(&mut world)?;
    world.actors.get_mut(id).unwrap().animation.motion_status = 1;
    assert_ne!(world.seeded_digest("direct-chain".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("direct-chain".into()), digest);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let mut trace = Vec::new();
        for (sync, index, count) in [(4.0, Some(3), 2), (2.0, Some(4), 1), (1.0, None, 0)] {
            world.run_actors(&mut assets, sync)?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(actor.anim.running().map(|request| request.index), index);
            assert_eq!(actor.animation.direct_motion_count, count);
            assert_eq!(
                actor.animation.motion_status,
                if count == 0 { 0 } else { 2 }
            );
            trace.push(world.seeded_digest("direct-chain".into()));
        }
        traces.push(trace);
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn queued_successor_waits_for_finite_repeats_and_restores_mid_lap() -> io::Result<()> {
    let (mut world, id, _) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            end_frame: 2.5,
            repeats: 2,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 3,
            slot: 3,
            behaviour: 2,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    world.run_actors(&mut assets, 1.0)?;
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let mut trace = Vec::new();
        for run in 3..=8 {
            let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
            world.run_actors(&mut assets, 1.0)?;
            let actor = world.actors.get(id).unwrap();
            let index = actor.anim.running().unwrap().index;
            assert_eq!(
                index,
                if run < 8 { 2 } else { 3 },
                "three2.5-frame laps must precede ordinary succession"
            );
            assert_eq!(
                applied_root_step(actor, before_root_step),
                [if run < 8 { 1.0 } else { 0.5 }, 0.0, 0.0]
            );
            assert_eq!(actor.anim.parked(), usize::from(run < 8));
            if run == 8 {
                assert_eq!(actor.anim.counter(), 0.0);
            }
            trace.push((
                index,
                actor.anim.counter(),
                actor.local_position(),
                world.seeded_digest("finite-repeat-queue".into()),
            ));
        }
        traces.push(trace);
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn controller_reentry_preserves_multiple_laps_in_one_run_and_restores() -> io::Result<()> {
    let (mut world, id, _) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            end_frame: 2.5,
            repeats: -1,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        assets.frames.clear();
        let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
        world.run_actors(&mut assets, 6.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.counter(), 1.0);
        assert_eq!(applied_root_step(actor, before_root_step), [6.0, 0.0, 0.0]);
        assert_eq!(assets.frames, [2.5, 0.0, 2.5, 0.0, 1.0]);
        traces.push((
            actor.local_position(),
            world.seeded_digest("main-reentry".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn interpreter_reentry_preserves_laps_and_seeks_before_one_publication() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            end_frame: 2.5,
            repeats: -1,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    // Retain the paired markers, but make frame0 write speed2 instead of
    // frame5. Clock advancement must not repeat after that callback.
    let mut payload = program().to_vec();
    payload[5 * 4..6 * 4].copy_from_slice(&1u32.to_le_bytes());
    payload[6 * 4..7 * 4].copy_from_slice(&2.0f32.to_bits().to_le_bytes());
    assets.payload = Some(payload.into());
    let saved = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        assets.frames.clear();
        let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
        world.run_actors_with_scripts(&mut assets, 6.0, Some(&mut interpreter))?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.counter(), 1.0);
        assert_eq!(
            actor.anim.play_speed(),
            2.0,
            "private seek callback executed"
        );
        assert_eq!(applied_root_step(actor, before_root_step), [6.0, 0.0, 0.0]);
        assert_eq!(actor.animation.pose.frame(), 1.0);
        assert_eq!(assets.frames, [2.5, 0.0, 2.5, 0.0, 1.0]);
        assert_eq!(actor.animation.script.reset, actor.animation.script_reset);
        assert_eq!(actor.animation.script.previous, 1.0);
        assert_eq!(interpreter.slots(), slots);
        traces.push((
            actor.animation.script.clone(),
            actor.local_position(),
            world.seeded_digest("interpreter-reentry".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn outgoing_markers_use_each_lap_endpoint_before_transition_and_restore() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            end_frame: 2.5,
            repeats: -1,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    // Frame2 writes speed2; frame3 lies beyond the authored block end and
    // must never execute, even though the live first-pass counter is6.
    let words = [
        0x01445645u32,
        0,
        16,
        0xb00000f0,
        0x100000f0,
        0xb00002f0,
        0x80000224,
        1,
        2.0f32.to_bits(),
        0x100000f0,
        0xb00003f0,
        0x80000224,
        1,
        9.0f32.to_bits(),
        0x100000f0,
        0x700000f0,
        7,
        3,
        4,
        5,
        9,
        10,
        14,
        15,
    ];
    assets.payload = Some(
        words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
    );
    seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    let saved = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        assets.frames.clear();
        let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
        world.run_actors_with_scripts(&mut assets, 6.0, Some(&mut interpreter))?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            actor.anim.play_speed(),
            2.0,
            "outgoing frame2 callback executes before rewind"
        );
        assert_eq!(
            actor.anim.counter(),
            1.0,
            "clock only advances once before callbacks"
        );
        assert_eq!(actor.animation.script.next_frame, 2);
        assert_eq!(actor.animation.script.previous, 1.0);
        assert_eq!(applied_root_step(actor, before_root_step), [6.0, 0.0, 0.0]);
        assert_eq!(assets.frames, [2.5, 0.0, 2.5, 0.0, 1.0]);
        traces.push((
            actor.animation.script.clone(),
            actor.local_position(),
            world.seeded_digest("outgoing-markers".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

fn assert_new_controller_retains_published_pose(actual: &ActorPose, prior: &ActorPose) {
    assert!(prior.controller_nonnegative_applied());
    assert!(actual.controller_nonnegative_applied());
    assert_eq!(actual, prior);
}
#[test]
fn nonprogressing_interpreter_loop_retains_record_and_stops_before_publication() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    // A private paired-marker program with speed writes only: no pending
    // frame guard should mask the host's nontermination budget.
    let mut payload = program().to_vec();
    payload[5 * 4..6 * 4].copy_from_slice(&1u32.to_le_bytes());
    payload[6 * 4..7 * 4].copy_from_slice(&2.0f32.to_bits().to_le_bytes());
    let mut assets = Samples {
        payload: Some(payload.into()),
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            start_frame: 2.5,
            end_frame: 2.5,
            repeats: -1,
            ..Default::default()
        })
        .unwrap();
    let prior = world.actors.get(id).unwrap().animation.pose.clone();
    let saved = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        assets.frames.clear();
        let error = world
            .run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))
            .unwrap_err();
        assert!(error.to_string().contains("AM05"));
        let actor = world.actors.get(id).unwrap();
        assert_new_controller_retains_published_pose(&actor.animation.pose, &prior);
        assert!(actor.animation.script.slot.is_some());
        traces.push((
            assets.frames.clone(),
            actor.animation.script.clone(),
            world.seeded_digest("interpreter-reentry-budget".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn nonprogressing_controller_loop_stops_before_pose_publication() -> io::Result<()> {
    let (mut world, id, _) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            start_frame: 2.5,
            end_frame: 2.5,
            repeats: -1,
            ..Default::default()
        })
        .unwrap();
    // Replacing the existing controller re-enters immediately, so even
    // the first admitted Run must refuse this nonprogressing loop.
    let prior = world.actors.get(id).unwrap().animation.pose.clone();
    let error = world.run_actors(&mut assets, 1.0).unwrap_err();
    assert!(error.to_string().contains("AM05"));
    assert_new_controller_retains_published_pose(
        &world.actors.get(id).unwrap().animation.pose,
        &prior,
    );
    assert!(world.actors.get(id).unwrap().anim.running().is_some());
    Ok(())
}

#[test]
fn controller_reentry_with_private_script_stops_before_publication() -> io::Result<()> {
    let (mut world, id, _) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            end_frame: 2.5,
            repeats: -1,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    let prior = world.actors.get(id).unwrap().animation.pose.clone();
    assets.payload = Some(program());
    let error = world.run_actors(&mut assets, 6.0).unwrap_err();
    assert!(error.to_string().contains("AM04"));
    assert_eq!(world.actors.get(id).unwrap().animation.pose, prior);
    assert!(world.actors.get(id).unwrap().anim.running().is_some());
    Ok(())
}

#[test]
fn command24_frame_seek_runs_private_markers_before_pose_and_restores() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let mut assets = Samples {
        payload: Some(program()),
        frames: vec![],
    };
    world.execute(&mut assets, command(10.0))?;
    let digest = world.seeded_digest("pending-frame".into());
    world.run_actors_with_scripts(&mut assets, 0.0, Some(&mut interpreter))?;
    assert!(assets.frames.is_empty());
    assert!(world.actors.get(id).unwrap().anim.frame_pending());
    assert_eq!(world.seeded_digest("pending-frame".into()), digest);
    let saved = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut traces = vec![];
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        assets.frames.clear();
        let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.counter(), 10.0);
        assert_eq!(actor.anim.play_speed(), 2.0);
        assert!(!actor.anim.frame_pending());
        assert_eq!(applied_root_step(actor, before_root_step), [0.0; 3]);
        assert_eq!(assets.frames, vec![10.0, 10.0]);
        let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        assert_eq!(world.actors.get(id).unwrap().anim.counter(), 12.0);
        assert_eq!(
            applied_root_step(world.actors.get(id).unwrap(), before_root_step),
            [2.0, 0.0, 0.0]
        );
        world.execute(&mut assets, command(5.0))?;
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        assert_eq!(world.actors.get(id).unwrap().anim.counter(), 5.0);
        assert!(
            !world.actors.get(id).unwrap().anim.frame_pending(),
            "interval seek must not replay frame0"
        );
        assets.frames.clear();
        world.execute(&mut assets, command(0.0))?;
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        assert_eq!(
            assets.frames,
            vec![0.0, 5.0],
            "private frame0 command must run BEFORE ordinary pose"
        );
        assert!(
            world.actors.get(id).unwrap().anim.frame_pending(),
            "callback's next seek survives this Run"
        );
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        assert_eq!(world.actors.get(id).unwrap().anim.counter(), 5.0);
        assert!(!world.actors.get(id).unwrap().anim.frame_pending());
        traces.push((
            assets.frames.clone(),
            world.actors.get(id).unwrap().animation.script.clone(),
            world.seeded_digest("frame-seek".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    assert_eq!(interpreter.slots(), slots);
    Ok(())
}
#[test]
fn controller_only_seek_retains_request_under_gates_and_requires_private_interpreter()
-> io::Result<()> {
    let (mut world, id, _) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world.execute(&mut assets, command(7.5))?;
    world.actors.get_mut(id).unwrap().render.no_render = true;
    world.run_actors(&mut assets, 1.0)?;
    assert!(world.actors.get(id).unwrap().anim.frame_pending());
    assert!(assets.frames.is_empty());
    world.actors.get_mut(id).unwrap().render.no_render = false;
    let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(assets.frames, vec![7.5, 7.5]);
    assert_eq!(
        applied_root_step(world.actors.get(id).unwrap(), before_root_step),
        [0.0; 3]
    );
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.actors.get(id).unwrap().anim.counter(), 8.5);
    world.execute(&mut assets, command(10.0))?;
    assets.payload = Some(program());
    assert!(
        world
            .run_actors(&mut assets, 1.0)
            .unwrap_err()
            .to_string()
            .contains("AM04")
    );
    assert!(world.actors.get(id).unwrap().anim.frame_pending());
    Ok(())
}
#[test]
fn reverse_playback_does_not_reseek_private_markers() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let mut assets = Samples {
        payload: Some(program()),
        frames: vec![],
    };
    world.execute(&mut assets, command(10.0))?;
    world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
    let before = world.actors.get(id).unwrap().animation.script.clone();
    world.actors.get_mut(id).unwrap().anim.set_play_speed(-1.0);
    for expected in (1..=9).rev() {
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.counter(), expected as f32);
        assert_eq!(actor.animation.script.slot, before.slot);
        assert_eq!(actor.animation.script.next_frame, before.next_frame);
        assert!(!actor.anim.frame_pending());
    }
    Ok(())
}

#[test]
fn private_stop_defers_controller_teardown_and_clears_queues_with_restore() -> io::Result<()> {
    use crate::animation_driver::{EzProcessor, EzResolution, FieldLasting};
    use crate::complement::{EzRequest, running_flags};
    let (mut world, id, mut interpreter) = fixture()?;
    let words = [
        0x01445645u32,
        0,
        11,
        0xb00000f0,
        0x80000025,
        0x80000224,
        1,
        2.0f32.to_bits(),
        0x100000f0,
        0x700000f0,
        0,
        3,
        3,
        8,
        9,
    ];
    let payload = words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
    let mut assets = Samples {
        payload: Some(payload),
        frames: vec![],
    };
    world.execute(&mut assets, command(0.0))?;
    let actor = world.actors.get_mut(id).unwrap();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            ..Default::default()
        })
        .unwrap();
    let lasting = FieldLasting {
        resolution: EzResolution {
            processor: EzProcessor::Field,
            motion: 2,
            group: 0,
            index: 2,
            set: 5122,
            slot: 3,
        },
        request: EzRequest {
            request: 2,
            flags: 1,
            pending_blend: None,
            play_speed: 1.0,
        },
        pending_blend: None,
    };
    actor.animation.field_lasting = Some(lasting);
    actor.animation.field_immediate = Some((0, lasting));
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    let clip = actor.animation.clip;
    let before = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut traces = vec![];
    for replay in 0..2 {
        if replay != 0 {
            before.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }

        seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.parked(), 0);
        assert_eq!(actor.anim.running().unwrap().index, 1);
        assert_eq!(actor.animation.clip, clip);
        assert_eq!(actor.anim.counter(), 0.0);
        assert_eq!(
            actor.anim.play_speed(),
            2.0,
            "commands after StopAnimation still execute"
        );
        assert_eq!(actor.anim.flags() & running_flags::SCRIPT_ACTIVE, 0);
        assert_ne!(actor.anim.flags() & running_flags::FINISHED, 0);
        assert!(actor.animation.field_immediate.is_none());
        assert!(actor.animation.field_lasting.is_none());
        assert!(!(actor.animation.direct_motion_count != 0));
        assert!(actor.animation.script.slot.is_some());
        traces.push((format!("{:?}", actor.anim), actor.animation.clone()));
    }
    assert_eq!(traces[0], traces[1]);
    assert_eq!(interpreter.slots(), slots);
    Ok(())
}

#[test]
fn private_dispatch_error_clears_active_scope_and_retains_inspectable_cursor() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    // The positive native Command4A setter requires all eight words. This
    // malformed two-word source retains the private dispatch cursor.
    let words = [
        0x01445645u32,
        0,
        9,
        0xb00000f0,
        0x8000024a,
        2,
        1.0f32.to_bits(),
        0x100000f0,
        0x700000f0,
        3,
        3,
        7,
        8,
    ];
    let mut assets = Samples {
        payload: Some(
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        ),
        frames: vec![],
    };
    world.execute(&mut assets, command(0.0))?;
    let slots = interpreter.slots_snapshot();
    let error = seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .contains("Command4A attribute/parameters are truncated")
    );
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE,
        0
    );
    assert!(
        actor
            .animation
            .script
            .slot
            .as_ref()
            .unwrap()
            .cursor
            .0
            .is_some()
    );
    assert_eq!(interpreter.slots(), slots);
    Ok(())
}

#[test]
fn stop_without_animation_handler_preserves_queued_and_companion_state() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, None, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            ..Default::default()
        })
        .unwrap();
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    let before = actor.clone();
    assert!(!world.animation.stop_animation(&mut world.actors, id));
    let after = world.actors.get(id).unwrap();
    assert_eq!(format!("{:?}", after.anim), format!("{:?}", before.anim));
    assert_eq!(after.animation, before.animation);
    Ok(())
}

#[test]
fn callback_finish_flag_is_digest_visible_and_checkpoint_owned() -> io::Result<()> {
    let (mut world, id, _) = fixture()?;
    let saved = WorldState::capture(&world);
    let before = world.seeded_digest("callback-finish".into());
    let actor = world.actors.get_mut(id).unwrap();
    assert_eq!(actor.anim.parked(), 0);
    actor.anim.begin_script_step();
    assert!(actor.anim.defer_script_stop());
    actor.anim.end_script_step();
    assert_ne!(world.seeded_digest("callback-finish".into()), before);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("callback-finish".into()), before);
    Ok(())
}

fn stop_cleanup_program(recursive: bool) -> Arc<[u8]> {
    // Frame0 yields normally. Kind7 cleanup either queues clip2 or stops
    // recursively. Command00 terminates the private record.
    let cleanup = if recursive {
        vec![0x80000025]
    } else {
        vec![0x80000223, 0, 0x04000002]
    };
    let mut words = vec![0x01445645u32, 0, 0, 0xb00000f0, 0x100000f0, 0x700000f0];
    words.extend(cleanup);
    words.push(0);
    words[2] = words.len() as u32;
    words.extend([3, 3, 4, 5]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

#[test]
fn implicit_main_stop_runs_cleanup_before_clock_even_at_zero_sync_and_restores() -> io::Result<()> {
    for sync in [0.0, 1.0] {
        let (mut world, id, mut interpreter) = fixture()?;
        let mut assets = Samples {
            payload: Some(stop_cleanup_program(false)),
            frames: vec![],
        };
        world.execute(&mut assets, command(0.0))?;
        seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        let actor = world.actors.get_mut(id).unwrap();
        actor.animation.direct_motion_count = 0;
        // Old queued clip3 must be removed before cleanup queues clip2.
        actor
            .anim
            .set_animation(AnimationRequest {
                index: 3,
                slot: 3,
                ..Default::default()
            })
            .unwrap();
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = vec![];
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            assets.frames.clear();
            world.run_actors_with_scripts(&mut assets, sync, Some(&mut interpreter))?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(
                actor.animation.direct_motion_count, 0,
                "derived Stop clears cleanup admission's count"
            );
            assert_eq!(actor.animation.motion_status, 0);
            assert_eq!(
                actor.anim.counter(),
                sync,
                "only the stopped idle clock advances"
            );
            assert!(actor.anim.running().is_none());
            assert!(
                actor.anim.next_parked().is_none(),
                "native resets read cursor after cleanup"
            );
            let retained: Vec<_> = actor
                .anim
                .parked_requests()
                .into_iter()
                .flatten()
                .map(|request| request.index)
                .collect();
            assert_eq!(
                retained,
                vec![2],
                "cleanup queue survives beyond the reset read cursor"
            );
            assert!(
                assets.frames.is_empty(),
                "outgoing clip was stopped before sampling"
            );
            assert!(
                actor
                    .animation
                    .script
                    .slot
                    .as_ref()
                    .is_none_or(|slot| !slot.live())
            );
            assert!(actor.animation.script.cleanup_slot.is_none());
            assert_eq!(interpreter.slots(), slots);
            traces.push(world.seeded_digest("implicit-stop".into()));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}
#[test]
fn implicit_controller_stop_requires_cleanup_interpreter_before_mutation() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let mut assets = Samples {
        payload: Some(stop_cleanup_program(false)),
        frames: vec![],
    };
    world.execute(&mut assets, command(0.0))?;
    seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 0;
    let before = world.actors.get(id).unwrap().animation.clone();
    let counter = world.actors.get(id).unwrap().anim.counter();
    let error = world.run_actors(&mut assets, 0.0).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("implicit animation stop requires")
    );
    assert_eq!(world.actors.get(id).unwrap().animation, before);
    assert_eq!(world.actors.get(id).unwrap().anim.counter(), counter);
    Ok(())
}

#[test]
fn queued_animation_context_initializes_private_record_and_restores() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let context = crate::animation_context::AnimDatContext {
        event_words: std::array::from_fn(|index| 0x7fc0_0010 + index as u32),
        object_name: *b"ABCDEFGHIJKLMNOP",
        float_slot: [1, 2, 3, 4],
        angle_slot: [5, 6, 7, 8],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 1,
            context,
            ..Default::default()
        })
        .unwrap();
    let mut assets = Samples {
        payload: Some(stop_cleanup_program(false)),
        frames: vec![],
    };
    let saved = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut traces = vec![];
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        let actor = world.actors.get(id).unwrap();
        let private = actor.animation.script.slot.as_ref().unwrap();
        assert_eq!(private.values.local, context.event_words);
        assert_eq!(private.defaults.object_name, context.object_name);
        assert_eq!(private.float_slot, context.float_slot);
        assert_eq!(private.angle_slot, context.angle_slot);
        assert_eq!(
            private.defaults.status & 0x80,
            0,
            "copy does not set default-name status bit"
        );
        traces.push((
            actor.animation.script.clone(),
            world.seeded_digest("private-context".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn ordinary_marker_stop_publishes_then_runs_cleanup_with_optional_frame_seek_and_restore()
-> io::Result<()> {
    for frame_seek in [false, true] {
        let (mut world, id, mut interpreter) = fixture()?;
        let mut words = vec![
            0x01445645u32,
            0,
            0,
            0xb00000f0,
            0x100000f0,
            0xb00002f0,
            0x80000025,
        ];
        if frame_seek {
            words.extend([0x80000224, 4, 5.0f32.to_bits()]);
        }
        let second_yield = words.len() as u32;
        words.push(0x100000f0);
        let cleanup = words.len() as u32;
        words.extend([0x700000f0, 0x80000223, 0, 0x04000002, 0]);
        words[2] = words.len() as u32;
        words.extend([5, 3, 4, 5, second_yield, cleanup]);
        let mut assets = Samples {
            payload: Some(
                words
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>()
                    .into(),
            ),
            frames: vec![],
        };
        world.execute(&mut assets, command(0.0))?;
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
            let actor = world.actors.get(id).unwrap();
            assert!(actor.anim.running().is_none());
            assert_eq!(
                actor.animation.pose.frame(),
                if frame_seek { 5.0 } else { 2.0 }
            );
            let retained: Vec<_> = actor
                .anim
                .parked_requests()
                .into_iter()
                .flatten()
                .map(|row| row.index)
                .collect();
            assert_eq!(retained, vec![2]);
            assert_eq!(actor.animation.direct_motion_count, 0);
            assert_eq!(interpreter.slots(), slots);
            traces.push(world.seeded_digest("ordinary-marker-stop".into()));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn committed_finish_tail_stops_pending_frame_and_queue_then_runs_cleanup_with_restore()
-> io::Result<()> {
    for pending_frame in [false, true] {
        let (mut world, id, mut interpreter) = fixture()?;
        let mut assets = Samples {
            payload: Some(stop_cleanup_program(false)),
            frames: vec![],
        };
        world.execute(&mut assets, command(0.0))?;
        seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        let actor = world.actors.get_mut(id).unwrap();
        actor.anim.begin_script_step();
        assert!(actor.anim.defer_script_stop());
        actor.anim.end_script_step();
        actor
            .anim
            .set_animation(AnimationRequest {
                index: 3,
                slot: 3,
                ..Default::default()
            })
            .unwrap();
        if pending_frame {
            world.execute(&mut assets, command(7.0))?;
        }
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            finish_current(&mut world, &mut assets, &mut interpreter, id)?;
            let actor = world.actors.get(id).unwrap();
            assert!(actor.anim.running().is_none());
            assert_eq!(actor.anim.counter(), 0.0);
            assert!(!actor.anim.frame_pending());
            assert_eq!(actor.animation.direct_motion_count, 0);
            let retained: Vec<_> = actor
                .anim
                .parked_requests()
                .into_iter()
                .flatten()
                .map(|row| row.index)
                .collect();
            assert_eq!(
                retained,
                vec![2],
                "Stop clears old queue before authored cleanup writes clip2"
            );
            assert_eq!(interpreter.slots(), slots);
            traces.push(world.seeded_digest("finish-tail-flags".into()));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn command25_runs_authored_cleanup_once_preserves_new_queue_and_caller_context() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let CreateOutcome::Created(other) = world.actors.create(1142, 0, None, 0)? else {
        unreachable!()
    };
    let mut assets = Samples {
        payload: Some(stop_cleanup_program(false)),
        frames: vec![],
    };
    world.execute(&mut assets, command(0.0))?;
    seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 3,
            slot: 3,
            ..Default::default()
        })
        .unwrap();
    // Caller1142 selects actor1141 via local handle9953, then changes its
    // own speed. Cleanup must not leak its caller defaults into that write.
    let words = [
        0x01445645u32,
        0,
        0,
        0x80010125,
        9953,
        0x80000224,
        1,
        5.0f32.to_bits(),
        0,
    ];
    let mut caller = ScriptSlot::empty(0);
    caller.defaults.character = 1142;
    caller.defaults.status = 1;
    caller.values.local[0] = 1141;
    caller.script_number = 9;
    caller.cursor = Cursor(Some(12));
    caller.payload = Some(
        words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
    );
    let mut slots = interpreter.slots_snapshot();
    slots[0] = caller;
    interpreter.restore_slots(slots.clone())?;
    let saved = WorldState::capture(&world);
    let mut traces = vec![];
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
        let actor = world.actors.get(id).unwrap();
        assert!(actor.animation.clip.is_none());
        assert!(actor.anim.running().is_none());
        assert_eq!(
            actor.anim.parked(),
            1,
            "only cleanup-authored clip2 survives"
        );
        let queued: Vec<_> = actor
            .anim
            .parked_requests()
            .into_iter()
            .flatten()
            .map(|request| request.index)
            .collect();
        assert_eq!(
            queued,
            vec![2],
            "old clip3 is gone and cleanup clip2 survives"
        );
        assert_eq!(actor.anim.play_speed(), 1.0);
        assert!(
            actor
                .animation
                .script
                .slot
                .as_ref()
                .is_none_or(|slot| !slot.live())
        );
        assert_eq!(actor.animation.script.next_frame, i32::MAX);
        assert!(actor.animation.script.cleanup_slot.is_none());
        assert_eq!(world.actors.get(other).unwrap().anim.play_speed(), 5.0);
        assert_eq!(interpreter.slots().len(), crate::interpreter::SLOT_COUNT);
        traces.push((
            format!("{:?}", actor.anim),
            actor.animation.clone(),
            world.seeded_digest("stop-cleanup".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn recursive_cleanup_stop_uses_the_same_external_record() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    let mut assets = Samples {
        payload: Some(stop_cleanup_program(true)),
        frames: vec![],
    };
    world.execute(&mut assets, command(0.0))?;
    seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    let slots = interpreter.slots_snapshot();
    assert!(stop_current(&mut world, &mut assets, &mut interpreter, id)?);
    let actor = world.actors.get(id).unwrap();
    assert!(actor.animation.clip.is_none());
    assert!(
        actor
            .animation
            .script
            .slot
            .as_ref()
            .is_none_or(|slot| !slot.live())
    );
    assert!(actor.animation.script.cleanup_slot.is_none());
    assert_eq!(interpreter.slots(), slots);
    Ok(())
}

#[test]
fn cleanup_failure_preserves_private_cursor_before_main_teardown() -> io::Result<()> {
    let (mut world, id, mut interpreter) = fixture()?;
    // Cleanup reaches an explicitly truncated positive Command4A setter.
    let words = [
        0x01445645u32,
        0,
        10,
        0xb00000f0,
        0x100000f0,
        0x700000f0,
        0x8000024a,
        2,
        1.0f32.to_bits(),
        0,
        3,
        3,
        4,
        5,
    ];
    let mut assets = Samples {
        payload: Some(
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        ),
        frames: vec![],
    };
    world.execute(&mut assets, command(0.0))?;
    seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    let slots = interpreter.slots_snapshot();
    let error = stop_current(&mut world, &mut assets, &mut interpreter, id).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .contains("Command4A attribute/parameters are truncated")
    );
    let actor = world.actors.get(id).unwrap();
    assert!(
        actor.animation.clip.is_some(),
        "main teardown must follow successful cleanup"
    );
    assert!(
        actor
            .animation
            .script
            .slot
            .as_ref()
            .unwrap()
            .cursor
            .0
            .is_some()
    );
    assert!(actor.animation.script.cleanup_slot.is_none());
    assert_eq!(interpreter.slots(), slots);
    let saved = WorldState::capture(&world);
    let state = actor.animation.script.clone();
    saved.restore(&mut world)?;
    assert_eq!(world.actors.get(id).unwrap().animation.script, state);
    Ok(())
}

// A real mode2 constructor needs a selected model owner and retained FAS
// header/entry metadata. This fixture provides a valid empty controller
// list for each synthetic source row, leaving cleanup order under test.
struct PrecreateSamples(Samples);
impl EventAssets for PrecreateSamples {
    fn clip_facts_at(
        &mut self,
        address: ClipAddress,
        frame: f32,
        had: bool,
    ) -> io::Result<Option<crate::animation_driver::ResolvedClip>> {
        self.0.clip_facts_at(address, frame, had)
    }
    fn animation_script(&mut self, address: ClipAddress) -> io::Result<Option<Arc<[u8]>>> {
        self.0.animation_script(address)
    }
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        self.0.sample_pose(request, pose)
    }
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_colour::ColourModelLayout>>> {
        Ok(Some(Arc::new(crate::animation_colour::ColourModelLayout {
            nodes: vec![],
        })))
    }
    fn retained_animation_binding_tracks(
        &mut self,
        _: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
        Ok(Some(vec![]))
    }
    fn retained_animation_controller_flags(
        &mut self,
        _: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([0, 0]))
    }
}

#[test]
fn command2b_cleanup_obeys_mode_gates_and_restores_each_transition() -> io::Result<()> {
    use crate::animation_precreate::PrecreatedSourceTable;
    for cached in [false, true] {
        for mode in 0..4u32 {
            for matching in [false, true] {
                let (mut world, id, mut interpreter) = fixture()?;
                let mut assets = PrecreateSamples(Samples {
                    payload: Some(stop_cleanup_program(false)),
                    frames: vec![],
                });
                world.execute(&mut assets, command(0.0))?;
                seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
                // Synthetic source rows/provider; tests the native transition,
                // not KODS/SAF decoding or whole authored scene activation.
                let mut bytes = b"Kods".to_vec();
                bytes.extend_from_slice(&6u32.to_le_bytes());
                for _ in 0..6 {
                    bytes.extend_from_slice(&0u32.to_le_bytes());
                }
                bytes.extend_from_slice(b"FAS\0");
                let source: Arc<[u8]> = bytes.into();
                let slot = if matching { 3 } else { 4 };
                let actor = world.actors.get_mut(id).unwrap();
                actor.set_animation_slot(slot, 5122);
                actor.animation.loaded_sources[usize::from(slot)] = Some(source.clone());
                if cached {
                    actor.animation.precreated_sources[usize::from(slot)] =
                        Some(PrecreatedSourceTable::new(source.clone())?);
                }
                actor
                    .anim
                    .set_animation(AnimationRequest {
                        index: 3,
                        slot: 3,
                        ..Default::default()
                    })
                    .unwrap();
                let script_before = actor.animation.script.clone();
                let anim_before = format!("{:?}", actor.anim);
                let words = [
                    0x01445645u32,
                    0,
                    0,
                    0x8000012b | (mode << 22),
                    u32::from(slot),
                    0,
                ];
                let mut caller = ScriptSlot::empty(0);
                caller.defaults.character = 1141;
                caller.defaults.status = 1;
                caller.cursor = Cursor(Some(12));
                caller.payload = Some(
                    words
                        .into_iter()
                        .flat_map(u32::to_le_bytes)
                        .collect::<Vec<_>>()
                        .into(),
                );
                let mut slots = interpreter.slots_snapshot();
                slots[0] = caller;
                interpreter.restore_slots(slots.clone())?;
                let saved = WorldState::capture(&world);
                let mut traces = vec![];
                for replay in 0..2 {
                    if replay != 0 {
                        saved.restore(&mut world)?;
                        interpreter.restore_slots(slots.clone())?;
                    }
                    let result = interpreter.run(&mut WorldHost {
                        world: &mut world,
                        assets: &mut assets,
                    });
                    result?;
                    let changed = mode != u32::from(cached);
                    let stopped = changed && matching;
                    let actor = world.actors.get(id).unwrap();
                    assert_eq!(
                        actor.animation.clip.is_none(),
                        stopped,
                        "cached={cached} mode={mode} matching={matching}"
                    );
                    let indices: Vec<_> = actor
                        .anim
                        .parked_requests()
                        .into_iter()
                        .flatten()
                        .map(|r| r.index)
                        .collect();
                    assert_eq!(indices, vec![if stopped { 2 } else { 3 }]);
                    if !stopped {
                        assert_eq!(actor.animation.script, script_before);
                        assert_eq!(format!("{:?}", actor.anim), anim_before);
                    }
                    let expected_table = match mode {
                        0 => false,
                        1 | 2 => true,
                        _ => cached,
                    };
                    assert_eq!(
                        actor.animation.precreated_sources[usize::from(slot)].is_some(),
                        expected_table
                    );
                    assert!(Arc::ptr_eq(
                        actor.animation.loaded_sources[usize::from(slot)]
                            .as_ref()
                            .unwrap(),
                        &source
                    ));
                    traces.push((
                        format!("{:?}", actor.anim),
                        actor.animation.clone(),
                        world.seeded_digest("precreate-cleanup".into()),
                    ));
                }
                assert_eq!(traces[0], traces[1]);
            }
        }
    }
    Ok(())
}

#[test]
fn command2b_reads_secondary_after_cleanup_replaces_it() -> io::Result<()> {
    use crate::complement::SubAnimationData;
    let (mut world, id, mut interpreter) = fixture()?;
    let words = [
        0x01445645u32,
        0,
        10,
        0xb00000f0,
        0x100000f0,
        0x700000f0,
        0x80400223,
        0,
        0x05000001,
        0,
        3,
        3,
        4,
        5,
    ];
    let mut assets = Samples {
        payload: Some(
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        ),
        frames: vec![],
    };
    world.execute(&mut assets, command(0.0))?;
    seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    assert!(world.animation.set_sub_animation(
        &mut world.actors,
        &mut assets,
        id,
        SubAnimationData {
            index: 1,
            slot: 3,
            ..Default::default()
        }
    )?);
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(4, 5123);
    actor.animation.loaded_sources[3] = Some(Arc::from(&b"Kods\0\0\0\0"[..]));
    let words = [0x01445645u32, 0, 0, 0x8040012b, 3, 0];
    let mut caller = ScriptSlot::empty(0);
    caller.defaults.character = 1141;
    caller.defaults.status = 1;
    caller.cursor = Cursor(Some(12));
    caller.payload = Some(
        words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
    );
    let mut slots = interpreter.slots_snapshot();
    slots[0] = caller;
    interpreter.restore_slots(slots.clone())?;
    let saved = WorldState::capture(&world);
    let mut traces = vec![];
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
        let actor = world.actors.get(id).unwrap();
        assert!(actor.anim.running().is_none());
        assert!(actor.animation.precreated_sources[3].is_some());
        assert_eq!(actor.animation.sub.running().unwrap().slot, 4);
        assert_eq!(actor.animation.sub_clip.unwrap().slot, 4);
        traces.push((
            actor.animation.clone(),
            world.seeded_digest("post-cleanup-sub".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn finite_main_retires_after_final_motion_and_cleanup_with_restore() -> io::Result<()> {
    for private in [false, true] {
        let (mut world, id, mut interpreter) = fixture()?;
        let mut assets = Samples {
            payload: None,
            frames: vec![],
        };
        let actor = world.actors.get_mut(id).unwrap();
        actor.render.differential_motion = true;
        actor
            .anim
            .set_animation(AnimationRequest {
                index: 2,
                slot: 3,
                behaviour: 3,
                end_frame: 3.0,
                ..Default::default()
            })
            .unwrap();
        world.run_actors(&mut assets, 1.0)?;
        if private {
            assets.payload = Some(stop_cleanup_program(false));
        }
        for _ in 0..2 {
            world.run_actors_with_scripts(
                &mut assets,
                1.0,
                if private {
                    Some(&mut interpreter)
                } else {
                    None
                },
            )?;
        }
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = vec![];
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
            world.run_actors_with_scripts(
                &mut assets,
                1.0,
                if private {
                    Some(&mut interpreter)
                } else {
                    None
                },
            )?;
            let actor = world.actors.get(id).unwrap();
            assert!(actor.anim.running().is_none());
            assert!(actor.animation.clip.is_none());
            assert_eq!(actor.anim.counter(), 0.0);
            assert_eq!(
                applied_root_step(actor, before_root_step),
                [1.0, 0.0, 0.0],
                "final publication survives retirement"
            );
            assert_eq!(actor.local_position().as_array(), [3.0, 0.0, 0.0]);
            assert_eq!(
                actor.animation.pose.rows()[0].position,
                Some([3.0, 0.0, 0.0])
            );
            assert_eq!(actor.anim.parked(), usize::from(private));
            traces.push((
                format!("{:?}", actor.anim),
                actor.animation.clone(),
                world.seeded_digest("finite-tail".into()),
            ));
            let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
            world.run_actors_with_scripts(
                &mut assets,
                1.0,
                if private {
                    Some(&mut interpreter)
                } else {
                    None
                },
            )?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(actor.anim.counter(), 1.0);
            assert_eq!(applied_root_step(actor, before_root_step), [0.0; 3]);
            assert_eq!(actor.local_position().as_array(), [3.0, 0.0, 0.0]);
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn finish_stops_before_teardown_when_private_interpreter_is_missing() -> io::Result<()> {
    let (mut world, id, _) = fixture()?;
    let mut assets = Samples {
        payload: None,
        frames: vec![],
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 1,
            end_frame: 1.0,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    assets.payload = Some(stop_cleanup_program(false));
    let error = world.run_actors(&mut assets, 1.0).unwrap_err();
    assert!(error.to_string().contains("AM04"));
    assert!(world.actors.get(id).unwrap().animation.clip.is_some());
    assert!(world.actors.get(id).unwrap().anim.running().is_some());
    Ok(())
}

#[test]
fn marker_callback_frame_or_replace_returns_before_later_marker_and_restores() -> io::Result<()> {
    for frame_request in [false, true] {
        let (mut world, id, mut interpreter) = fixture()?;
        let request = if frame_request {
            [0x80000224, 4, 5.0f32.to_bits()]
        } else {
            [0x80000223, 1, 0x04000003]
        };
        // Paired frame0/yield, frame2/control-write/yield,
        // frame3/speed9/yield and terminal marker.
        let mut words = vec![0x01445645u32, 0, 16, 0xb00000f0, 0x100000f0, 0xb00002f0];
        words.extend(request);
        words.extend([
            0x100000f0,
            0xb00003f0,
            0x80000224,
            1,
            9.0f32.to_bits(),
            0x100000f0,
            0x700000f0,
            7,
            3,
            4,
            5,
            9,
            10,
            14,
            15,
        ]);
        let mut assets = Samples {
            payload: Some(
                words
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>()
                    .into(),
            ),
            frames: vec![],
        };
        run(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        world.actors.get_mut(id).unwrap().anim.advance_clock(4.0);
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            run(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(
                actor.anim.play_speed(),
                1.0,
                "frame3 must not execute using the counter cached before frame2's callback"
            );
            assert_eq!(actor.animation.script.next_frame, 3);
            if frame_request {
                assert!(actor.anim.frame_pending());
                assert_eq!(actor.anim.counter(), 5.0);
            } else {
                assert_eq!(actor.anim.next_parked().unwrap().index, 3);
                assert_ne!(
                    actor.anim.flags() & crate::complement::running_flags::RING_CLEARED,
                    0
                );
            }
            traces.push((
                actor.animation.script.clone(),
                world.seeded_digest("marker-callback-exit".into()),
            ));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn arm2_frame_callback_keeps_queued_successor_and_initializes_its_script_with_restore()
-> io::Result<()> {
    for replacing in [false, true] {
        for callback_frame in [1.0f32, 9.0] {
            let (mut world, id, mut interpreter) = fixture()?;
            let mut assets = Samples {
                payload: None,
                frames: vec![],
            };
            world
                .actors
                .get_mut(id)
                .unwrap()
                .anim
                .set_animation(AnimationRequest {
                    index: 2,
                    slot: 3,
                    behaviour: 3,
                    end_frame: 2.5,
                    repeats: if replacing { 2 } else { 0 },
                    ..Default::default()
                })
                .unwrap();
            world.run_actors(&mut assets, 1.0)?;
            let words = [
                0x01445645u32,
                0,
                12,
                0xb00000f0,
                0x100000f0,
                0xb00002f0,
                0x80000224,
                4,
                callback_frame.to_bits(),
                0x100000f0,
                0x700000f0,
                0,
                5,
                3,
                4,
                5,
                9,
                10,
            ];
            assets.payload = Some(
                words
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>()
                    .into(),
            );
            seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
            world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
            assert!(world.animation.park_direct(
                &mut world.actors,
                id,
                AnimationRequest {
                    index: 3,
                    slot: 3,
                    behaviour: if replacing { 3 } else { 2 },
                    start_frame: 7.0,
                    ..Default::default()
                }
            ));
            assert_eq!(
                world.actors.get(id).unwrap().animation.direct_motion_count,
                if replacing { 1 } else { 2 }
            );
            let saved = WorldState::capture(&world);
            let slots = interpreter.slots_snapshot();
            let mut traces = Vec::new();
            for replay in 0..2 {
                if replay != 0 {
                    saved.restore(&mut world)?;
                    interpreter.restore_slots(slots.clone())?;
                }
                assets.frames.clear();
                let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
                world.run_actors_with_scripts(&mut assets, 2.0, Some(&mut interpreter))?;
                let actor = world.actors.get(id).unwrap();
                assert_eq!(
                    actor.anim.running().unwrap().index,
                    3,
                    "outgoing frame write cannot cancel selected arm2"
                );
                assert_eq!(actor.anim.counter(), 7.0, "arm2 carries no old overshoot");
                assert!(
                    !actor.anim.frame_pending(),
                    "incoming ChangeFrame_sub consumes old request"
                );
                assert_eq!(actor.animation.script.switches, actor.animation.switches);
                assert_eq!(
                    actor.animation.script.slot.as_ref().unwrap().script_number,
                    3
                );
                assert_eq!(actor.animation.direct_motion_count, 1);
                assert_eq!(actor.animation.motion_status, 2);
                assert_eq!(applied_root_step(actor, before_root_step), [1.5, 0.0, 0.0]);
                assert_eq!(actor.animation.pose.frame(), 7.0);
                assert_eq!(assets.frames, [2.5, 7.0, 7.0]);
                traces.push((
                    actor.animation.script.clone(),
                    actor.local_position(),
                    world.seeded_digest("arm2-frame-callback".into()),
                ));
            }
            assert_eq!(traces[0], traces[1]);
        }
    }
    Ok(())
}

#[test]
fn arm2_mixed_frame_and_queue_callbacks_follow_live_head_and_restore() -> io::Result<()> {
    for initial_replace in [false, true] {
        for callback_replace in [false, true] {
            for frame_first in [false, true] {
                let (mut world, id, mut interpreter) = fixture()?;
                let mut assets = Samples {
                    payload: None,
                    frames: vec![],
                };
                world
                    .actors
                    .get_mut(id)
                    .unwrap()
                    .anim
                    .set_animation(AnimationRequest {
                        index: 2,
                        slot: 3,
                        behaviour: 3,
                        end_frame: 2.5,
                        repeats: if initial_replace { 2 } else { 0 },
                        ..Default::default()
                    })
                    .unwrap();
                world.run_actors(&mut assets, 1.0)?;
                let frame = [0x80000224, 4, 9.0f32.to_bits()];
                let queue = [0x80000223, if callback_replace { 3 } else { 2 }, 0x04000004];
                let mut words = vec![0x01445645u32, 0, 15, 0xb00000f0, 0x100000f0, 0xb00002f0];
                if frame_first {
                    words.extend(frame);
                    words.extend(queue);
                } else {
                    words.extend(queue);
                    words.extend(frame);
                }
                words.extend([0x100000f0, 0x700000f0, 0, 5, 3, 4, 5, 12, 13]);
                assets.payload = Some(
                    words
                        .into_iter()
                        .flat_map(u32::to_le_bytes)
                        .collect::<Vec<_>>()
                        .into(),
                );
                seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
                world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
                assert!(world.animation.park_direct(
                    &mut world.actors,
                    id,
                    AnimationRequest {
                        index: 3,
                        slot: 3,
                        behaviour: if initial_replace { 3 } else { 2 },
                        start_frame: 7.0,
                        ..Default::default()
                    }
                ));
                let saved = WorldState::capture(&world);
                let slots = interpreter.slots_snapshot();
                let mut traces = Vec::new();
                for replay in 0..2 {
                    if replay != 0 {
                        saved.restore(&mut world)?;
                        interpreter.restore_slots(slots.clone())?;
                    }
                    assets.frames.clear();
                    let before_root_step =
                        world.actors.get(id).unwrap().local_position().as_array();
                    world.run_actors_with_scripts(&mut assets, 2.0, Some(&mut interpreter))?;
                    let actor = world.actors.get(id).unwrap();
                    let (index, start, count) = if callback_replace {
                        (4, 0.0, 1)
                    } else {
                        (3, 7.0, 2)
                    };
                    assert_eq!(actor.anim.running().unwrap().index, index);
                    assert_eq!(
                        actor.anim.counter(),
                        start,
                        "selected arm2 keeps zero remainder"
                    );
                    assert_eq!(actor.animation.pose.frame(), start);
                    assert!(!actor.anim.frame_pending());
                    assert_eq!(
                        actor.animation.script.slot.as_ref().unwrap().script_number,
                        index
                    );
                    assert_eq!(actor.animation.direct_motion_count, count);
                    assert_eq!(actor.animation.motion_status, 2);
                    assert_eq!(actor.anim.parked(), usize::from(!callback_replace));
                    if !callback_replace {
                        assert_eq!(actor.anim.next_parked().unwrap().index, 4);
                    }
                    assert_eq!(applied_root_step(actor, before_root_step), [1.5, 0.0, 0.0]);
                    assert_eq!(assets.frames, [2.5, start, start]);
                    traces.push((
                        actor.animation.script.clone(),
                        actor.local_position(),
                        world.seeded_digest("mixed-arm2".into()),
                    ));
                }
                assert_eq!(traces[0], traces[1]);
            }
        }
    }
    Ok(())
}

#[test]
fn mixed_frame_seek_cancels_finish_then_uses_live_queue_for_repeat_or_retirement() -> io::Result<()>
{
    for end in [3.0f32, 10.0] {
        for repeats in [0, 2] {
            for replacing in [false, true] {
                for frame_first in [false, true] {
                    let (mut world, id, mut interpreter) = fixture()?;
                    world.actors.get_mut(id).unwrap().render.differential_motion = true;
                    let mut assets = Samples {
                        payload: None,
                        frames: vec![],
                    };
                    world
                        .actors
                        .get_mut(id)
                        .unwrap()
                        .anim
                        .set_animation(AnimationRequest {
                            index: 2,
                            slot: 3,
                            behaviour: 3,
                            end_frame: end,
                            repeats,
                            ..Default::default()
                        })
                        .unwrap();
                    world.run_actors(&mut assets, 1.0)?;
                    let frame = [0x80000224, 4, 1.0f32.to_bits()];
                    let queue = [0x80000223, if replacing { 3 } else { 2 }, 0x04000003];
                    let mut words = vec![0x01445645u32, 0, 15, 0xb00000f0, 0x100000f0, 0xb00003f0];
                    if frame_first {
                        words.extend(frame);
                        words.extend(queue);
                    } else {
                        words.extend(queue);
                        words.extend(frame);
                    }
                    words.extend([0x100000f0, 0x700000f0, 0, 5, 3, 4, 5, 12, 13]);
                    assets.payload = Some(
                        words
                            .into_iter()
                            .flat_map(u32::to_le_bytes)
                            .collect::<Vec<_>>()
                            .into(),
                    );
                    seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
                    world.run_actors_with_scripts(&mut assets, 2.0, Some(&mut interpreter))?;
                    let saved = WorldState::capture(&world);
                    let slots = interpreter.slots_snapshot();
                    let mut traces = Vec::new();
                    for replay in 0..2 {
                        if replay != 0 {
                            saved.restore(&mut world)?;
                            interpreter.restore_slots(slots.clone())?;
                        }
                        assets.frames.clear();
                        world.run_actors_with_scripts(&mut assets, 1.5, Some(&mut interpreter))?;
                        let actor = world.actors.get(id).unwrap();
                        let endpoint = end.min(3.5);
                        let remainder = if end == 3.0 { 0.5 } else { 0.0 };
                        if replacing && repeats == 0 {
                            assert!(
                                actor.anim.running().is_none(),
                                "s1=0 cannot select the queued replacement"
                            );
                            assert_eq!(
                                actor.anim.parked(),
                                0,
                                "native retirement clears the unused queue"
                            );
                            assert_eq!(actor.animation.direct_motion_count, 0);
                            assert_eq!(actor.animation.motion_status, 0);
                            assert_eq!(assets.frames, [endpoint, 1.0, 1.0]);
                        } else {
                            assert_eq!(actor.anim.running().unwrap().index, 2);
                            let counter = if replacing { remainder } else { 1.0 };
                            assert_eq!(actor.anim.counter(), counter);
                            assert_eq!(actor.animation.pose.frame(), counter);
                            assert_eq!(
                                actor.anim.remaining_repeats(),
                                Some(if replacing { 1 } else { repeats })
                            );
                            assert_eq!(actor.anim.next_parked().unwrap().index, 3);
                            assert_eq!(
                                actor.animation.direct_motion_count,
                                if replacing { 1 } else { 2 },
                                "cancelled s1 must not invoke Animation_Finish"
                            );
                            assert_eq!(actor.animation.motion_status, 2);
                            assert!(!actor.anim.frame_pending());
                            if replacing {
                                assert_eq!(assets.frames, [endpoint, 1.0, 0.0, remainder]);
                            } else {
                                assert_eq!(assets.frames, [endpoint, 1.0, 1.0]);
                            }
                        }
                        assert!(
                            (actor.local_position().x
                                - (endpoint
                                    + if replacing && repeats != 0 {
                                        remainder
                                    } else {
                                        0.0
                                    }))
                            .abs()
                                < 0.00001,
                            "end={end} repeats={repeats} replacing={replacing} frame_first={frame_first} position={:?} delta={:?}",
                            actor.local_position(),
                            actor.animation.root_delta
                        );
                        traces.push((
                            actor.animation.script.clone(),
                            actor.local_position(),
                            world.seeded_digest("mixed-frame-seek".into()),
                        ));
                    }
                    assert_eq!(traces[0], traces[1]);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn mixed_frame_seek_rereads_queue_written_by_seek_callback() -> io::Result<()> {
    for replacing in [false, true] {
        let (mut world, id, mut interpreter) = fixture()?;
        let mut assets = Samples {
            payload: None,
            frames: vec![],
        };
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_animation(AnimationRequest {
                index: 2,
                slot: 3,
                behaviour: 3,
                end_frame: 10.0,
                repeats: 2,
                ..Default::default()
            })
            .unwrap();
        world.run_actors(&mut assets, 1.0)?;
        // Frame3 appends3 and seeks4. That seek dispatches frame4 once,
        // where a second direct command appends/replaces with index4.
        let words = [
            0x01445645u32,
            0,
            20,
            0xb00000f0,
            0x100000f0,
            0xb00003f0,
            0x80000223,
            2,
            0x04000003,
            0x80000224,
            4,
            4.0f32.to_bits(),
            0x100000f0,
            0xb00004f0,
            0x80000223,
            if replacing { 3 } else { 2 },
            0x04000004,
            0x100000f0,
            0x700000f0,
            0,
            7,
            3,
            4,
            5,
            12,
            13,
            17,
            18,
        ];
        assets.payload = Some(
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        );
        seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        world.run_actors_with_scripts(&mut assets, 2.0, Some(&mut interpreter))?;
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            assets.frames.clear();
            let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
            world.run_actors_with_scripts(&mut assets, 1.5, Some(&mut interpreter))?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(actor.anim.running().unwrap().index, 2);
            assert_eq!(actor.anim.counter(), if replacing { 0.0 } else { 4.0 });
            assert_eq!(
                actor.anim.remaining_repeats(),
                Some(if replacing { 1 } else { 2 })
            );
            assert_eq!(actor.anim.parked(), if replacing { 1 } else { 2 });
            assert_eq!(
                actor.anim.next_parked().unwrap().index,
                if replacing { 4 } else { 3 }
            );
            assert_eq!(
                actor.animation.direct_motion_count,
                if replacing { 1 } else { 3 }
            );
            assert_eq!(applied_root_step(actor, before_root_step), [1.5, 0.0, 0.0]);
            if replacing {
                assert_eq!(assets.frames, [3.5, 4.0, 0.0, 0.0]);
            } else {
                assert_eq!(assets.frames, [3.5, 4.0, 4.0]);
            }
            traces.push((
                actor.animation.script.clone(),
                world.seeded_digest("seek-callback-ring".into()),
            ));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn outgoing_frame_callback_preserves_travel_and_cancels_natural_boundary_with_restore()
-> io::Result<()> {
    for (end, repeats) in [(10.0, 0), (3.0, 0), (3.0, 2)] {
        let (mut world, id, mut interpreter) = fixture()?;
        let mut assets = Samples {
            payload: None,
            frames: vec![],
        };
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_animation(AnimationRequest {
                index: 2,
                slot: 3,
                behaviour: 3,
                end_frame: end,
                repeats,
                ..Default::default()
            })
            .unwrap();
        world.run_actors(&mut assets, 1.0)?;
        // Frame3 jumps back to1; frame0 is an empty paired interval.
        let words = [
            0x01445645u32,
            0,
            12,
            0xb00000f0,
            0x100000f0,
            0xb00003f0,
            0x80000224,
            4,
            1.0f32.to_bits(),
            0x100000f0,
            0x700000f0,
            0,
            5,
            3,
            4,
            5,
            9,
            10,
        ];
        assets.payload = Some(
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        );
        seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        world.run_actors_with_scripts(&mut assets, 2.0, Some(&mut interpreter))?;
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            assets.frames.clear();
            let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
            world.run_actors_with_scripts(&mut assets, 1.5, Some(&mut interpreter))?;
            let actor = world.actors.get(id).unwrap();
            let endpoint = 3.5f32.min(end);
            assert_eq!(
                actor.anim.counter(),
                1.0,
                "discard provisional overshoot after callback seek"
            );
            assert_eq!(actor.animation.pose.frame(), 1.0);
            assert!(!actor.anim.frame_pending());
            assert_eq!(
                actor.anim.flags() & crate::complement::running_flags::FINISHED,
                0
            );
            assert!(
                actor.anim.running().is_some(),
                "callback cancels finite retirement"
            );
            if repeats > 0 {
                let mut remaining = actor.anim.clone();
                for _ in 0..repeats {
                    remaining.set_phase_counter(end);
                    assert_eq!(
                        remaining.resolve_boundary(),
                        crate::complement::TickState::Looped,
                        "cancelled boundary must not consume a finite repeat"
                    );
                }
                remaining.set_phase_counter(end);
                assert_eq!(
                    remaining.resolve_boundary(),
                    crate::complement::TickState::Finished
                );
            }
            assert_eq!(actor.animation.script.next_frame, 3);
            assert_eq!(actor.animation.script.previous, 1.0);
            assert_eq!(
                applied_root_step(actor, before_root_step),
                [endpoint - 2.0, 0.0, 0.0]
            );
            assert_eq!(assets.frames, [endpoint, 1.0, 1.0]);
            traces.push((
                actor.animation.script.clone(),
                format!("{:?}", actor.anim),
                actor.local_position(),
                world.seeded_digest("marker-frame-seek".into()),
            ));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn retained_ring_flag_is_checked_only_after_reentry_marker_dispatch_and_restores() -> io::Result<()>
{
    struct Scripts {
        samples: Samples,
        incoming: Arc<[u8]>,
    }
    impl EventAssets for Scripts {
        fn actor_colour_layout(
            &mut self,
            disk: lycoris_core::DiskIndex,
            selector: Option<u8>,
        ) -> io::Result<Option<Arc<crate::animation_colour::ColourModelLayout>>> {
            self.samples.actor_colour_layout(disk, selector)
        }
        fn animation_binding_tracks(
            &mut self,
            address: ClipAddress,
        ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
            self.samples.animation_binding_tracks(address)
        }
        fn clip_facts_at(
            &mut self,
            address: ClipAddress,
            frame: f32,
            had: bool,
        ) -> io::Result<Option<crate::animation_driver::ResolvedClip>> {
            self.samples.clip_facts_at(address, frame, had)
        }
        fn sample_pose(
            &mut self,
            request: PoseRequest<'_>,
            pose: &mut ActorPose,
        ) -> io::Result<Option<PoseOutcome>> {
            self.samples.sample_pose(request, pose)
        }
        fn animation_script(&mut self, address: ClipAddress) -> io::Result<Option<Arc<[u8]>>> {
            if address.index == 3 {
                Ok(Some(self.incoming.clone()))
            } else {
                self.samples.animation_script(address)
            }
        }
    }
    for incoming_marker in [1u32, 2] {
        let (mut world, id, mut interpreter) = fixture()?;
        let old_words = [
            0x01445645u32,
            0,
            12,
            0xb00000f0,
            0x100000f0,
            0xb00003f0,
            0x80000223,
            3,
            0x04000003,
            0x100000f0,
            0x700000f0,
            0,
            5,
            3,
            4,
            5,
            9,
            10,
        ];
        let new_words = [
            0x01445645u32,
            0,
            12,
            0xb00000f0,
            0x100000f0,
            0xb00000f0 | (incoming_marker << 8),
            0x80000224,
            1,
            2.0f32.to_bits(),
            0x100000f0,
            0x700000f0,
            0,
            5,
            3,
            4,
            5,
            9,
            10,
        ];
        let mut assets = Scripts {
            samples: Samples {
                payload: None,
                frames: vec![],
            },
            incoming: new_words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        };
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_animation(AnimationRequest {
                index: 2,
                slot: 3,
                behaviour: 3,
                end_frame: 3.0,
                repeats: 2,
                ..Default::default()
            })
            .unwrap();
        world.run_actors(&mut assets, 1.0)?;
        assets.samples.payload = Some(
            old_words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        );
        seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        world.run_actors_with_scripts(&mut assets, 2.0, Some(&mut interpreter))?;
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            assets.samples.frames.clear();
            world.run_actors_with_scripts(&mut assets, 2.5, Some(&mut interpreter))?;
            assert_eq!(assets.samples.frames, [3.0, 0.0, 1.5]);
            let actor = world.actors.get(id).unwrap();
            assert_eq!(actor.anim.running().unwrap().index, 3);
            assert_eq!(actor.anim.counter(), 1.5);
            assert_eq!(
                actor.anim.play_speed(),
                if incoming_marker == 1 { 2.0 } else { 1.0 }
            );
            assert_eq!(
                actor.animation.direct_motion_count,
                if incoming_marker == 1 { 0 } else { 1 },
                "a dispatched marker invokes finish even while the incoming clip keeps playing"
            );
            assert_eq!(
                actor.animation.motion_status,
                if incoming_marker == 1 { 0 } else { 2 }
            );
            assert_eq!(actor.animation.pose.frame(), 1.5);
            assert_eq!(actor.anim.parked(), 0);
            assert_ne!(
                actor.anim.flags() & crate::complement::running_flags::RING_CLEARED,
                0
            );
            traces.push((
                actor.animation.script.clone(),
                world.seeded_digest("retained-ring-flag".into()),
            ));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn marker_ring_callbacks_preserve_phase_and_restore() -> io::Result<()> {
    for (end, repeats, replacing, switches, expected_counter, expected_delta) in [
        (10.0, 0, true, true, 0.0, 0.0),
        (3.0, 2, true, true, 0.5, 1.5),
        (3.0, 0, false, true, 0.5, 1.5),
        (10.0, 0, false, false, 3.5, 1.5),
        (3.0, 2, false, false, 0.5, 1.5),
    ] {
        let (mut world, id, mut interpreter) = fixture()?;
        let mut assets = Samples {
            payload: None,
            frames: vec![],
        };
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_animation(AnimationRequest {
                index: 2,
                slot: 3,
                behaviour: 3,
                end_frame: end,
                repeats,
                ..Default::default()
            })
            .unwrap();
        world.run_actors(&mut assets, 1.0)?;
        // Frame3 appends/replaces through the actual direct Command23 owner.
        let words = [
            0x01445645u32,
            0,
            12,
            0xb00000f0,
            0x100000f0,
            0xb00003f0,
            0x80000223,
            if replacing { 3 } else { 2 },
            0x04000003,
            0x100000f0,
            0x700000f0,
            0,
            5,
            3,
            4,
            5,
            9,
            10,
        ];
        assets.payload = Some(
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        );
        seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        world.run_actors_with_scripts(&mut assets, 2.0, Some(&mut interpreter))?;
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            assets.frames.clear();
            let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
            world.run_actors_with_scripts(&mut assets, 1.5, Some(&mut interpreter))?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(
                actor.anim.running().unwrap().index,
                if switches { 3 } else { 2 }
            );
            assert_eq!(actor.anim.counter(), expected_counter);
            assert_eq!(actor.animation.pose.frame(), expected_counter);
            assert_eq!(
                applied_root_step(actor, before_root_step),
                [expected_delta, 0.0, 0.0]
            );
            assert_eq!(actor.anim.parked(), usize::from(!switches));
            assert_eq!(
                actor.animation.direct_motion_count,
                if switches { 1 } else { 2 }
            );
            assert_eq!(actor.animation.motion_status, 2);
            assert_eq!(
                actor.animation.script.slot.as_ref().unwrap().script_number,
                if switches { 3 } else { 2 }
            );
            if !switches && repeats > 0 {
                assert_eq!(actor.anim.remaining_repeats(), Some(1));
            }
            let expected_frames = if end == 3.0 {
                vec![3.0, 0.0, 0.5]
            } else if replacing {
                vec![0.0, 0.0]
            } else {
                vec![3.5]
            };
            assert_eq!(assets.frames, expected_frames);
            traces.push((
                actor.animation.script.clone(),
                actor.local_position(),
                world.seeded_digest("marker-ring-callback".into()),
            ));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn full_list_retirement_keeps_endpoint_then_counter_float_order_and_restores() -> io::Result<()> {
    struct Jumps(Samples);
    impl EventAssets for Jumps {
        fn actor_colour_layout(
            &mut self,
            disk: lycoris_core::DiskIndex,
            selector: Option<u8>,
        ) -> io::Result<Option<Arc<crate::animation_colour::ColourModelLayout>>> {
            self.0.actor_colour_layout(disk, selector)
        }
        fn animation_binding_tracks(
            &mut self,
            address: ClipAddress,
        ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
            self.0.animation_binding_tracks(address)
        }
        fn clip_facts_at(
            &mut self,
            address: ClipAddress,
            frame: f32,
            had: bool,
        ) -> io::Result<Option<crate::animation_driver::ResolvedClip>> {
            self.0.clip_facts_at(address, frame, had)
        }
        fn sample_pose(
            &mut self,
            request: PoseRequest<'_>,
            pose: &mut ActorPose,
        ) -> io::Result<Option<PoseOutcome>> {
            let frame = request.frame;
            let outcome = self.0.sample_pose(request, pose)?;
            pose.row_mut(0).unwrap().position = Some([
                if frame == 2.0 {
                    1.0
                } else if frame == 3.0 {
                    100_000_000.0
                } else if frame == 3.5 {
                    2.0
                } else {
                    0.0
                },
                0.0,
                0.0,
            ]);
            Ok(outcome)
        }
    }
    let (mut world, id, mut interpreter) = fixture()?;
    let mut assets = Jumps(Samples {
        payload: None,
        frames: vec![],
    });
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: 3,
            end_frame: 3.0,
            ..Default::default()
        })
        .unwrap();
    world.run_actors(&mut assets, 1.0)?;
    world.run_actors_with_scripts(&mut assets, 2.0, Some(&mut interpreter))?;
    let saved = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        assets.0.frames.clear();
        let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
        world.run_actors_with_scripts(&mut assets, 1.5, Some(&mut interpreter))?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(assets.0.frames, [3.0, 3.5]);
        assert_eq!(actor.animation.pose.frame(), 3.5);
        // Native (endpoint-previous)+(counter-endpoint) rounds to zero;
        // collapsing it to counter-previous would incorrectly produce1.
        assert_eq!(applied_root_step(actor, before_root_step), [0.0, 0.0, 0.0]);
        assert!(actor.anim.running().is_none());
        traces.push(world.seeded_digest("full-list-retirement".into()));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn beyond_end_marker_seek_publishes_live_frame_without_backwards_root_travel() -> io::Result<()> {
    for repeats in [0, 2] {
        let (mut world, id, mut interpreter) = fixture()?;
        let mut assets = Samples {
            payload: None,
            frames: vec![],
        };
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_animation(AnimationRequest {
                index: 2,
                slot: 3,
                behaviour: 3,
                end_frame: 3.0,
                repeats,
                ..Default::default()
            })
            .unwrap();
        world.run_actors(&mut assets, 1.0)?;
        let words = [
            0x01445645u32,
            0,
            12,
            0xb00000f0,
            0x100000f0,
            0xb00003f0,
            0x80000224,
            4,
            5.0f32.to_bits(),
            0x100000f0,
            0x700000f0,
            0,
            5,
            3,
            4,
            5,
            9,
            10,
        ];
        assets.payload = Some(
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        );
        seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        world.run_actors_with_scripts(&mut assets, 2.0, Some(&mut interpreter))?;
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let mut traces = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
            }
            assets.frames.clear();
            let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
            world.run_actors_with_scripts(&mut assets, 1.5, Some(&mut interpreter))?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(actor.anim.counter(), 5.0);
            assert_eq!(actor.animation.pose.frame(), 5.0);
            assert_eq!(applied_root_step(actor, before_root_step), [1.0, 0.0, 0.0]);
            assert_eq!(assets.frames, [3.0, 5.0, 5.0]);
            assert_eq!(actor.anim.remaining_repeats(), Some(repeats));
            assert!(!actor.anim.frame_pending());
            assert_eq!(
                actor.anim.flags() & crate::complement::running_flags::FINISHED,
                0
            );
            traces.push((
                actor.animation.script.clone(),
                world.seeded_digest("beyond-end-pose".into()),
            ));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}
