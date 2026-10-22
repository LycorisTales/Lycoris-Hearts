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

fn assert_new_controller_retains_published_pose(actual: &ActorPose, prior: &ActorPose) {
    assert!(prior.controller_nonnegative_applied());
    assert!(actual.controller_nonnegative_applied());
    assert_eq!(actual, prior);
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
