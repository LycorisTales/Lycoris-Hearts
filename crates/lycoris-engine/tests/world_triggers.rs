use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    accuracy::AccuracyPolicy,
    background::{BackgroundSlot, BackgroundSlots},
    camera_runtime::{MoveFlags, MoveKind, MoveRecord, TickInput},
    fade::ColorFade,
    interpreter::ScriptHost,
    movie::{MovieFeedback, MovieFeedbackKind, MovieInput, PlayMovieCommand},
    wait::TriggerRecord,
    world::{
        EventAssets, MapResource, MapTransition, PlaybackPolicy, World, WorldHost,
        map_object_animation,
    },
};
use lycoris_formats::catalog;
use std::io;

struct NoAssets;
impl EventAssets for NoAssets {}

fn record(kind: u8, flags: u16, payload: u32) -> TriggerRecord {
    TriggerRecord {
        loading: Default::default(),
        kind,
        argument: 0,
        flags,
        payload,
    }
}

fn check(world: &mut World, kind: u8, flags: u16) -> Option<bool> {
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world,
        assets: &mut assets,
    };
    host.check_trigger(record(kind, flags, 0))
}

fn reported(world: &World, code: &str) -> bool {
    world
        .diagnostics()
        .iter()
        .any(|diagnostic| diagnostic.code == code)
}

fn world() -> World {
    World::new(GameBuild::Usa, PlaybackPolicy::default())
}

fn preview_world() -> World {
    World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Preview,
            ..PlaybackPolicy::default()
        },
    )
}

/// Rebuild the four background slots with exactly one armed: a map, a status
/// halfword and whether `GetMapFileNumber` resolved its package.
fn arm_slot(world: &mut World, index: usize, map: u32, status: u16, addressable: bool) {
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|slot| {
        if slot == index {
            BackgroundSlot {
                map: map as u16,
                status,
                flags: 0,
                resource: Some(MapResource {
                    serial: 1,
                    map,
                    disk: addressable.then_some(DiskIndex(catalog::MAP_BASE + map)),
                }),
            }
        } else {
            BackgroundSlot {
                map: 0,
                status: 0,
                flags: 0,
                resource: None,
            }
        }
    }));
}

#[test]
fn type_2_bit_5_is_the_background_slot_status() {
    let mut world = world();
    arm_slot(&mut world, 1, 303, 2, true);
    assert_eq!(check(&mut world, 0x02, 0x0020), Some(true));
    // The Run in which the loader reports complete.
    arm_slot(&mut world, 1, 303, 4, true);
    assert_eq!(check(&mut world, 0x02, 0x0020), Some(false));

    arm_slot(&mut world, 1, 303, 1, true);
    assert_eq!(check(&mut world, 0x02, 0x0020), Some(true));
}

#[test]
fn type_2_primitive_and_talk_loading_use_global_queues_in_strict_field_mode() {
    fn check_now(world: &mut World, flags: u16) -> Option<bool> {
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world,
            assets: &mut assets,
        };
        let mut record = record(2, flags, 0);
        record.argument = 0x80;
        host.check_trigger(record)
    }
    let mut world = world();
    world.policy.loading_wait_runs = 500;
    world.policy.unowned_loading_bits_hold = true;
    assert!(!world.battle.active());
    assert_eq!(check(&mut world, 2, 0x0206), Some(false));
    world.application.request_talk_primitive();
    assert_eq!(check(&mut world, 2, 0x0202), Some(true));
    assert_eq!(check_now(&mut world, 0x0202), Some(true));
    world.application.invalidate_talk_primitive();
    world
        .battle
        .sources
        .textures
        .insert(8, (0, 28, 0xffff, false));
    world.battle.sources.pafs.insert(5, 2);
    assert_eq!(check(&mut world, 2, 0x0204), Some(true));
    world.battle.sources.ready_textures.insert(99);
    world.battle.sources.ready_pafs.insert(99);
    assert_eq!(check_now(&mut world, 0x0204), Some(true));
    world.battle.sources.ready_textures.insert(8);
    world.battle.sources.ready_pafs.insert(5);
    assert_eq!(check(&mut world, 2, 0x0206), Some(false));
    assert!(!reported(&world, "accuracy.unsupported"));
    assert!(!reported(&world, "session.trigger.loading_bit_unowned"));
    assert!(
        world
            .loading
            .waits()
            .iter()
            .all(|wait| { wait.owned_bits == wait.flags && wait.policy_settled_bits == 0 })
    );
}

#[test]
fn type_2_reports_each_unowned_mask_bit_by_name() {
    let mut world = preview_world();

    assert_eq!(check(&mut world, 0x02, 0x0440), Some(false));
    assert!(reported(&world, "session.trigger.loading_bit_unowned"));
    let messages: Vec<&str> = world
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.code == "session.trigger.loading_bit_unowned")
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(messages.len(), 2, "one report per distinct bit");
    assert!(
        messages
            .iter()
            .any(|message| message.contains("sound data"))
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("schedule list"))
    );
    // A repeat of the same mask adds nothing.
    let before = world.diagnostics().len();
    let _ = check(&mut world, 0x02, 0x0440);
    assert_eq!(world.diagnostics().len(), before);
}

#[test]
fn unowned_loading_policy_holds_only_unknown_bits_and_names_the_assumption() {
    for hold in [false, true] {
        let mut world = World::new(
            GameBuild::Usa,
            PlaybackPolicy {
                accuracy: AccuracyPolicy::Preview,
                unowned_loading_bits_hold: hold,
                ..PlaybackPolicy::default()
            },
        );
        // The remaining unowned model, sound and schedule masks.
        for (mask, name) in [
            (0x0008, "character models"),
            (0x0040, "sound data"),
            (0x0400, "schedule list"),
        ] {
            assert_eq!(check(&mut world, 2, mask), Some(hold));
            assert!(world.diagnostics().iter().any(|diagnostic| {
                diagnostic.code == "session.trigger.loading_bit_unowned"
                    && diagnostic.message.contains(name)
                    && diagnostic.message.contains(&format!(
                        "PlaybackPolicy::unowned_loading_bits_hold is {hold}"
                    ))
            }));
        }
        assert_eq!(check(&mut world, 2, 0x0010), Some(false));
        assert_eq!(check(&mut world, 2, 0), Some(false));
        arm_slot(&mut world, 0, 303, 2, true);
        assert_eq!(check(&mut world, 2, 0x0020), Some(true));
        arm_slot(&mut world, 0, 303, 4, true);
        assert_eq!(check(&mut world, 2, 0x0020), Some(false));
        assert_eq!(check(&mut world, 2, 0x0028), Some(hold));
        for reserved in [0x0800, 0x1000, 0x2000, 0x4000] {
            assert_eq!(check(&mut world, 2, reserved), Some(hold));
        }
        assert!(world.diagnostics().iter().any(|diagnostic| {
            diagnostic.message.contains("reserved loading bit")
                && diagnostic.message.contains("known hold")
                && diagnostic.message.contains("never clears")
        }));
    }
}

#[test]
fn loading_wait_runs_is_the_optical_drive_this_session_does_not_have() {
    // The default: a load costs nothing and the account says so, naming the
    // bits that were settled by policy rather than by a subsystem answer.
    let mut world = preview_world();
    assert_eq!(world.policy.loading_wait_runs, 0);

    assert_eq!(check(&mut world, 0x02, 0x0418), Some(false));
    let wait = &world.loading.waits()[0];
    assert_eq!(wait.flags, 0x0418);
    assert_eq!(wait.hold_runs, 0, "the default load holds no Run");
    assert_eq!(wait.policy_settled_bits, 0x0408);
    assert_eq!(wait.owned_bits, 0x0010);
    assert_eq!(world.loading.hold_runs, 0);
    assert_eq!(
        wait.bit_names(),
        vec![
            (3, "character models"),
            (4, "character animations"),
            (10, "schedule list"),
        ]
    );

    // A stated duration holds the same mask for exactly that many Runs and
    // then settles, and the account carries the cost.
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Preview,
            loading_wait_runs: 3,
            ..PlaybackPolicy::default()
        },
    );
    let mut pending = record(0x02, 0x0418, 0);
    for run in 0..3 {
        world.set_tick(run);
        assert_eq!(
            WorldHost {
                world: &mut world,
                assets: &mut NoAssets
            }
            .check_trigger_mut(&mut pending),
            Some(true),
            "run {run}"
        );
    }
    world.set_tick(3);
    assert_eq!(
        WorldHost {
            world: &mut world,
            assets: &mut NoAssets
        }
        .check_trigger_mut(&mut pending),
        Some(false)
    );
    let wait = &world.loading.waits()[0];
    assert_eq!(wait.hold_runs, 3);
    assert_eq!(wait.settled_tick, Some(world.tick()));
    assert!(world.diagnostics().iter().any(|diagnostic| {
        diagnostic.code == "session.trigger.loading_bit_unowned"
            && diagnostic.message.contains("loading_wait_runs is 3")
            && diagnostic
                .message
                .contains("disc read whose duration is not authored in the script")
    }));

    // `unowned_loading_bits_hold` supersedes it: a bit held forever is never
    // released by a Run count.
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Preview,
            loading_wait_runs: 1,
            unowned_loading_bits_hold: true,
            ..PlaybackPolicy::default()
        },
    );
    let mut pending = record(0x02, 0x0418, 0);
    for run in 0..8 {
        world.set_tick(run);
        assert_eq!(
            WorldHost {
                world: &mut world,
                assets: &mut NoAssets
            }
            .check_trigger_mut(&mut pending),
            Some(true)
        );
    }
    assert_eq!(world.loading.waits()[0].hold_runs, 8);
    assert_eq!(world.loading.waits()[0].settled_tick, None);
}

/// Bit `0x0020` is not a session input: it reads the real slot status, so a Run
/// count cannot settle it and it is never counted as policy-settled. This is
/// the boundary between `map_load_completes_immediately` (which promotes an
/// addressable package) and `loading_wait_runs` (which stands in for the
/// drive).
#[test]
fn the_owned_background_bit_is_never_settled_by_the_drive_stand_in() {
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Preview,
            loading_wait_runs: 0,
            ..PlaybackPolicy::default()
        },
    );
    arm_slot(&mut world, 0, 303, 2, true);

    let mut pending = record(0x02, 0x0438, 0);
    assert_eq!(
        WorldHost {
            world: &mut world,
            assets: &mut NoAssets
        }
        .check_trigger_mut(&mut pending),
        Some(true)
    );
    let wait = &world.loading.waits()[0];
    assert_eq!(wait.owned_bits, 0x0030);
    assert_eq!(wait.policy_settled_bits, 0x0408);
    assert_eq!(wait.held_bits, 0x0020);
    assert_eq!(wait.hold_runs, 1);
    arm_slot(&mut world, 0, 303, 4, true);
    assert_eq!(
        WorldHost {
            world: &mut world,
            assets: &mut NoAssets
        }
        .check_trigger_mut(&mut pending),
        Some(false)
    );
    let wait = &world.loading.waits()[0];
    assert_eq!(wait.hold_runs, 1, "the second check settled it");
    assert_eq!(wait.held_bits, 0);
}

/// `map_load_completes_immediately`'s readiness model is "the map's package is
/// addressable". A slot armed for a map whose disk index never resolved cannot
/// reach status `4`, so the wait holds and the policy's edge is named.
#[test]
fn type_2_names_a_map_whose_package_is_not_addressable() {
    let mut world = world();
    arm_slot(&mut world, 0, 4000, 2, false);
    assert_eq!(check(&mut world, 0x02, 0x0020), Some(true));
    assert!(reported(&world, "session.trigger.map_bytes_unresolvable"));
}

#[test]
fn type_3_ors_the_three_fade_slots_and_releases_after_the_last_frame() -> io::Result<()> {
    let mut world = world();
    world.fade.replace(2, ColorFade::new(0, 0xff, 3.0, 0, 0)?)?;
    // `ColorFade::run` tests `elapsed >= total` on entry, so the Run that
    // *finds* the fade finished is the fourth (`camera-runtime.md`'s N+1 rule
    // in its fade form).
    for run in 1..=4u32 {
        assert_eq!(
            check(&mut world, 0x03, 0),
            Some(true),
            "released early at Run {run}"
        );
        world.run_fade(1.0)?;
    }
    assert_eq!(check(&mut world, 0x03, 0), Some(false));
    Ok(())
}

#[test]
fn type_3_flag_bit_0_waits_for_dissolve_capture() -> io::Result<()> {
    let mut world = world();
    world
        .fade
        .replace(0, ColorFade::new(0, 0xff, 60.0, 0, 0)?)?;
    assert_eq!(check(&mut world, 0x03, 0), Some(true));
    assert_eq!(check(&mut world, 0x03, 1), Some(false));
    world.dissolve = Some(lycoris_engine::fade::DissolveFade::new(
        9, 0x80808080, 0x00808080, 60., 17, 4.,
    )?);
    assert_eq!(check(&mut world, 0x03, 1), Some(true));
    world
        .dissolve
        .as_mut()
        .ok_or_else(|| io::Error::other("missing pending dissolve"))?
        .capture_ready(9);
    assert_eq!(check(&mut world, 0x03, 1), Some(false));
    assert_eq!(check(&mut world, 0x03, 0), Some(true));
    Ok(())
}

/// `lb v1, 0xb5(a0)` then `slt at, [+0x114], flags`: nothing open releases, a
/// zero flags halfword waits for the whole line, and a non-zero one waits until
/// the `06 1x` signal reaches it.
#[test]
fn type_4_reads_the_file_slot_then_the_signal() {
    let mut world = world();
    assert_eq!(check(&mut world, 0x04, 0), Some(false), "+0xB5 == -1");
    world.talk.snapshot.file_slot = 2;
    assert_eq!(check(&mut world, 0x04, 0), Some(true));
    world.talk.snapshot.signal = 2;
    assert_eq!(check(&mut world, 0x04, 3), Some(true), "2 < 3 still holds");
    assert_eq!(check(&mut world, 0x04, 2), Some(false), "2 >= 2 releases");
    world.talk.snapshot.file_slot = -1;
    assert_eq!(check(&mut world, 0x04, 0), Some(false));
}

#[test]
fn type_5_holds_for_a_scalar_slot_and_releases_on_run_n_plus_1() {
    let mut world = world();
    world.camera_system.system.move_camera_etc(
        MoveKind::Fov,
        MoveFlags(0),
        &[MoveRecord::scalar(1.0, 10)],
    );
    assert_eq!(
        world.camera_system.system.moving(),
        0,
        "a scalar kind never touches +0x02"
    );
    let input = TickInput {
        sync_count: 1.0,
        ..TickInput::default()
    };

    for run in 1..=11u32 {
        assert_eq!(
            check(&mut world, 0x05, 1),
            Some(true),
            "released early at Run {run}"
        );
        let _ = world.camera_system.system.run(&input);
    }
    assert_eq!(check(&mut world, 0x05, 1), Some(false));
}

#[test]
fn type_5_vibration_bits_report_and_flags_past_bit_2_settle() {
    let mut world = preview_world();
    assert_eq!(check(&mut world, 0x05, 0x0006), Some(false));
    assert!(reported(&world, "session.trigger.camera_vibration_empty"));
    assert_eq!(check(&mut world, 0x05, 0x0100), Some(false));
}

#[test]
fn type_9_flags_0_holds_on_the_application_request_or_background_mode() {
    let mut world = world();
    assert_eq!(check(&mut world, 0x09, 0), Some(false));
    world.application.flags_174 = 1;
    assert_eq!(check(&mut world, 0x09, 0), Some(true));
    world.application.flags_174 = 0xfe;
    assert_eq!(check(&mut world, 0x09, 0), Some(false));
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 1,
        map: 303,
        started_tick: 0,
        fade_frames: 60,
        state: 3,
        flags: 0x33,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    assert_eq!(check(&mut world, 0x09, 0), Some(true));
    world.map.transition.as_mut().unwrap().state = 0xc0;
    assert_eq!(check(&mut world, 0x09, 0), Some(false));
    world.map.transition = None;
    assert_eq!(check(&mut world, 0x09, 0), Some(false));
}

#[test]
fn type_9_time_transition_reads_the_application_request_bits() {
    let mut world = world();
    assert_eq!(check(&mut world, 0x09, 1), Some(false));
    world.map.time_transition = Some(lycoris_engine::world::clock::TimeTransition {
        mode: 1,
        target_hour: 6,
        target_minute: 55,
        step: 2,
        sub_state: 0,
        started_tick: 0,
        applied_tick: None,
        load_hold: 0,
    });
    assert_eq!(check(&mut world, 0x09, 1), Some(false));
    for mode in [1, 2, 3] {
        world.application.flags_174 = mode << 2;
        assert_eq!(check(&mut world, 0x09, 1), Some(true));
    }
    world.application.flags_174 = 0xf3;
    assert_eq!(check(&mut world, 0x09, 1), Some(false));
    assert_eq!(world.stats().trigger_unresolved_by_type[9], 0);
    world.map.time_transition = None;
    assert_eq!(check(&mut world, 0x09, 2), Some(false));
    assert_eq!(check(&mut world, 0x09, 0xffff), Some(false));
}

#[test]
fn type_11_flags_zero_holds_until_real_movie_feedback() {
    let mut world = world();
    let outcome = world.movie.play(
        1,
        1,
        PlayMovieCommand {
            id: 7,
            x: 0,
            y: 0,
            extra: 9,
        },
        false,
        world.limits.movie_requests,
    );
    let serial = match outcome {
        lycoris_engine::movie::PlayOutcome::Started { serial } => serial,
        other => panic!("movie 7 must start, got {other:?}"),
    };
    assert_eq!(check(&mut world, 0x0b, 0), Some(true));
    world.set_tick(2);
    world.movie.run(
        2,
        1.0,
        MovieInput::default(),
        Some(MovieFeedback {
            generation: 1,
            serial,
            kind: MovieFeedbackKind::NaturalEnd,
        }),
        world.limits.movie_requests,
    );
    assert_eq!(check(&mut world, 0x0b, 0), Some(false));
}

#[test]
fn type_11_initial_and_threshold_modes_read_presented_5c() {
    let mut world = world();
    let outcome = world.movie.play(
        1,
        1,
        PlayMovieCommand {
            id: 1,
            x: 0,
            y: 0,
            extra: 0,
        },
        false,
        world.limits.movie_requests,
    );
    let serial = match outcome {
        lycoris_engine::movie::PlayOutcome::Started { serial } => serial,
        other => panic!("movie 1 must start, got {other:?}"),
    };
    assert_eq!(check(&mut world, 0x0b, 1), Some(true));
    world.set_tick(2);
    world.movie.run(
        2,
        1.0,
        MovieInput::default(),
        Some(MovieFeedback {
            generation: 1,
            serial,
            kind: MovieFeedbackKind::Presented { frames: 3 },
        }),
        world.limits.movie_requests,
    );
    assert_eq!(check(&mut world, 0x0b, 1), Some(false));
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(
        host.check_trigger(record(0x0b, 2, 4.0f32.to_bits())),
        Some(true)
    );
    assert_eq!(
        host.check_trigger(record(0x0b, 2, 3.0f32.to_bits())),
        Some(false)
    );
}

// ---------------------------------------------------------------------------
// The types this session does not own at all
// ---------------------------------------------------------------------------

/// Type 13 without a native BGM profile answers `None`, retaining
/// `script.trigger.unresolved` and naming the missing sound task.
///
/// Type 10 is supported separately. Its flag `0x0001` arm is
/// transcribed and answered from the map's own play table; the tests below
/// carry it, and its remaining flags are covered by
/// [`type_10_rates_are_owned_but_object_counter_is_unowned`].
#[test]
fn the_unowned_types_report_the_state_they_need() {
    let cases: [(u8, &str, &str); 1] = [(
        0x0d,
        "session.trigger.sound_state_unowned",
        "publishes audio requests but runs no sound task",
    )];
    for (kind, code, missing_state) in cases {
        let mut world = preview_world();
        assert_eq!(check(&mut world, kind, 0), None, "type {kind:#04x}");
        let message = world
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.code == code)
            .map(|diagnostic| diagnostic.message.clone())
            .unwrap_or_default();
        assert!(
            message.contains(missing_state),
            "type {kind:#04x} must name {missing_state}: {message}"
        );
        assert_eq!(
            world.stats().trigger_unresolved_by_type[usize::from(kind)],
            1
        );
        assert_eq!(world.stats().triggers_answered, 0);
    }
}

#[test]
fn type_8_uses_retained_player_state_even_when_motor_output_is_disabled() -> io::Result<()> {
    let mut world = world();
    assert_eq!(check(&mut world, 8, 0), Some(false));
    world.vibration.direct_play(10, 200, 1);
    assert_eq!(check(&mut world, 8, 0), Some(true));
    world.vibration.pause(true)?;
    assert_eq!(check(&mut world, 8, 0), Some(true));
    world.vibration.stop()?;
    assert_eq!(check(&mut world, 8, 0), Some(false));
    assert_eq!(world.stats().trigger_unresolved_by_type[8], 0);
    assert_eq!(world.stats().triggers_answered, 4);
    assert!(!reported(&world, "session.trigger.vibration_unowned"));
    Ok(())
}

fn door_pack() -> std::sync::Arc<map_object_animation::Pack> {
    fn named(text: &[u8]) -> [u8; 16] {
        let mut name = [0u8; 16];
        name[..text.len()].copy_from_slice(text);
        name
    }
    std::sync::Arc::new(map_object_animation::Pack {
        map: 754,
        duration: 60.0,
        objects: vec![
            map_object_animation::Object {
                name: named(b"Root"),
                eligible: false,
                children: vec![1, 2],
                sections: Vec::new(),
            },
            map_object_animation::Object {
                name: named(b"EVA_WALL"),
                eligible: true,
                children: Vec::new(),
                sections: Vec::new(),
            },
            map_object_animation::Object {
                name: named(b"EVA_DOOR99X"),
                eligible: true,
                children: Vec::new(),
                sections: Vec::new(),
            },
        ],
    })
}

fn map_with_pack() -> World {
    let mut world = preview_world();
    world.map.displayed = Some(754);
    world.map.object_animation.attach(door_pack());
    world
}

#[test]
fn command_03_type_10_resolves_its_object_by_name() {
    let mut world = map_with_pack();
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(
        host.resolve_background_object(Some(b"EVA_DOOR99X")),
        Some(3)
    );
    assert_eq!(host.resolve_background_object(Some(b"EVA_WALL")), Some(2));

    assert_eq!(host.resolve_background_object(None), Some(1));

    assert_eq!(host.resolve_background_object(Some(b"EVA_NOPE")), Some(0));

    let mut bare = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut bare,
        assets: &mut assets,
    };
    assert_eq!(
        host.resolve_background_object(Some(b"EVA_DOOR99X")),
        Some(0)
    );
}

#[test]
fn type_10_holds_for_the_whole_object_play() {
    let mut world = map_with_pack();

    world
        .map
        .object_animation
        .play(b"EVA_DOOR99X", 0, 0.0, 60.0, 0.5, 0)
        .unwrap_or_else(|error| panic!("the play is armed: {error}"));
    let node = {
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        host.resolve_background_object(Some(b"EVA_DOOR99X"))
            .unwrap_or_default()
    };
    assert_eq!(node, 3);
    let mut held = 0u32;
    for run in 0..200u32 {
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        let answer = host.check_trigger(record(0x0a, 0x8001, node));
        match answer {
            Some(true) => held += 1,
            Some(false) => break,
            None => panic!("the arm must be answered at run {run}"),
        }
        world.map.object_animation.run(1.0, true);
    }

    assert_eq!(held, 121);
    assert_eq!(world.stats().trigger_answered_by_type[0x0a], 122);
    assert_eq!(world.stats().trigger_held_by_type[0x0a], 121);
}

#[test]
fn type_10_flag_8000_walks_the_children() {
    let mut world = map_with_pack();
    world
        .map
        .object_animation
        .play(b"EVA_DOOR99X", 0, 0.0, 60.0, 1.0, 0)
        .unwrap_or_else(|error| panic!("the play is armed: {error}"));
    // "Root" is node 1 here and the play is on its child.
    let parent = 1;
    let with_children = {
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        host.check_trigger(record(0x0a, 0x8001, parent))
    };
    assert_eq!(with_children, Some(true));
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(
        host.check_trigger(record(0x0a, 0x0001, parent)),
        Some(false)
    );
}

#[test]
fn type_10_rates_are_owned_but_object_counter_is_unowned() {
    let mut world = map_with_pack();
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(host.check_trigger(record(0x0a, 0x0003, 3)), Some(false));
    assert_eq!(host.check_trigger(record(0x0a, 0x000e, 3)), Some(false));
    assert_eq!(host.check_trigger(record(0x0a, 0x0010, 3)), None);
    assert_eq!(host.check_trigger(record(0x0a, 0x0000, 3)), Some(false));
    assert!(!reported(&world, "session.trigger.background_rate_unowned"));
    assert!(reported(
        &world,
        "session.trigger.background_object_rate_unowned"
    ));

    let mut bare = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut bare,
        assets: &mut assets,
    };
    assert_eq!(host.check_trigger(record(0x0a, 0x8001, 3)), Some(false));
}

#[test]
fn strict_mixed_character_wait_uses_represented_idle_predicates() {
    for selected in [4, 8, 0x10, 0x20, 0x40, 0x80] {
        for owned in [0, 1, 2, 0x100, 0x103] {
            let mut alone = world();
            alone.actors.create(7, 0, None, 0).unwrap();
            let alone_answer = check(&mut alone, 6, owned);
            let mut mixed = world();
            mixed.actors.create(7, 0, None, 0).unwrap();
            assert_eq!(
                check(&mut mixed, 6, selected | owned),
                alone_answer,
                "idle selected flag {selected:#x} must not change owned arm {owned:#x}"
            );
            if owned == 0 {
                assert_eq!(alone_answer, Some(false));
            }
        }
    }
    let mut world = world();
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(
        host.check_trigger(record(6, 0x1ff, 7)),
        Some(false),
        "native missing actor returns before testing its predicates"
    );
    assert!(host.accuracy_fault().is_none());
}
#[test]
fn strict_camera_wait_reports_only_the_unowned_vibration_forms() {
    for flags in [2, 4, 6, 7] {
        let mut world = world();
        if flags & 1 != 0 {
            world
                .camera_system
                .system
                .move_camera_rail(true, 0.0)
                .unwrap();
        }
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.check_trigger(record(5, flags, 0)), None);
        assert_eq!(host.accuracy_fault().unwrap().finding, "SC12");
    }
}

#[test]
fn strict_character_wait_keeps_known_pending_motion_even_when_animation_is_stalled() {
    let mut world = world();
    world.actors.create(7, 0, None, 0).unwrap();
    let id = world.actors.find(7, 0).unwrap();
    let actor = world.actors.get_mut(id).unwrap();
    actor
        .movement
        .move_position([0.0; 3], [10.0, 0.0, 0.0], 10.0, 1.0);
    assert_ne!(actor.movement.state(), 0);
    actor.movement_motion_unresolved = true;
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    for flags in [2, 3, 0x1ff] {
        assert_eq!(host.check_trigger(record(6, flags, 7)), Some(true));
        assert!(
            host.accuracy_fault().is_none(),
            "native OR short-circuits on the known pending movement"
        );
    }
}
