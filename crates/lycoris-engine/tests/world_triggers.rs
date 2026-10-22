use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    accuracy::AccuracyPolicy,
    background::{BackgroundSlot, BackgroundSlots},
    camera_runtime::{MoveFlags, MoveKind, MoveRecord, TickInput},
    fade::ColorFade,
    interpreter::ScriptHost,
    movie::{MovieFeedback, MovieFeedbackKind, MovieInput, PlayMovieCommand},
    wait::TriggerRecord,
    world::{EventAssets, MapResource, PlaybackPolicy, World, WorldHost, map_object_animation},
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

// ---------------------------------------------------------------------------
// The types this session does not own at all
// ---------------------------------------------------------------------------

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
