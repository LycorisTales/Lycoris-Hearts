use super::*;
use crate::{
    checkpoint::SessionCheckpoint,
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, MapResource, PlaybackPolicy, map_object_animation},
};
use lycoris_core::{GameBuild, SessionGeneration};
use std::{io, sync::Arc};

struct NoAssets;
impl EventAssets for NoAssets {}

fn map_world() -> World {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(241);
    world.map.slots = crate::background::BackgroundSlots::from_slots(std::array::from_fn(|slot| {
        crate::background::BackgroundSlot {
            map: if slot == 0 { 241 } else { 0 },
            status: if slot == 0 { 0x1040 } else { 0 },
            flags: 0,
            resource: (slot == 0).then_some(MapResource {
                serial: 1,
                map: 241,
                disk: None,
            }),
        }
    }));
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Root");
    world
        .map
        .object_animation
        .attach(Arc::new(map_object_animation::Pack {
            map: 241,
            duration: 0.0,
            objects: vec![map_object_animation::Object {
                name,
                eligible: false,
                children: Vec::new(),
                sections: Vec::new(),
            }],
        }));
    world
}

fn poll(world: &mut World, flags: u16, payload: u32) -> Option<bool> {
    background_animation(
        world,
        TriggerRecord {
            kind: 10,
            flags,
            payload,
            ..Default::default()
        },
    )
}

#[test]
fn retail_break_colour_wait_holds_until_record_retirement_and_checkpoint_replays() -> io::Result<()>
{
    let mut world = map_world();
    let mut assets = NoAssets;
    let mut scripts = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    // Original USA Jack action 1207#7.20/2/15: SC4D at2D0 and SC03 at2F4.
    // The intervening visibility command is independent of this rate wait.
    let words = [
        0x0144_5645u32,
        0,
        0,
        0x8000_054d,
        0x0000_000e,
        30,
        0,
        0,
        0,
        0x0000_0103,
        0x0004_000a,
        0,
    ];
    let started = scripts.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        2,
        15,
        1,
        0,
        0.0,
    )?;
    let slot = started.slot.expect("prepared action entry starts");
    scripts.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    let pending = scripts.slot(slot).unwrap().triggers[0].unwrap();
    assert_eq!((pending.kind, pending.flags, pending.payload), (10, 4, 1));
    assert!(world.map.auto_rate.colour_is_working(1));
    assert_eq!(world.map.auto_rate.colour_rate(1), [1.0; 3]);
    let checkpoint = SessionCheckpoint::capture(
        SessionGeneration(1),
        &scripts,
        &world,
        "break-background-wait",
    );
    let mut expected = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            checkpoint.restore(&mut scripts, &mut world)?;
        }
        for background_run in 1..=32 {
            world.run_background(&mut assets, 1.0)?;
            let report = scripts.run(&mut WorldHost {
                world: &mut world,
                assets: &mut assets,
            })?;
            let holds = background_run < 32;
            assert_eq!(report.blocked.contains(&slot), holds);
            assert_eq!(scripts.slot(slot).unwrap().live(), holds);
            assert_eq!(world.map.auto_rate.colour_is_working(1), holds);
            if background_run >= 31 {
                assert_eq!(world.map.auto_rate.colour_rate(1), [0.0; 3]);
            }
            // CVectorRate keeps the linked record until its end margin is
            // crossed. Reaching the target colour alone cannot release it.
            let observed = (
                scripts.tick(),
                world.seeded_digest("break-background-wait".into()),
                scripts.slots_snapshot(),
            );
            if replay == 0 {
                expected.push(observed);
            } else {
                assert_eq!(observed, expected[background_run - 1]);
            }
        }
    }
    assert!(world.accuracy_fault.is_none());
    assert!(world.diagnostics().iter().all(|diagnostic| {
        diagnostic.code != "session.trigger.background_rate_unowned"
            && diagnostic.code != "script.trigger.unresolved"
    }));
    Ok(())
}

#[test]
fn native_rate_kind_mask_covers_every_index_without_matching_other_classes() {
    let mut world = map_world();
    world
        .map
        .auto_rate
        .play_colour_rate(0, 2, 4.0, None, [0.0; 3]);
    world.map.auto_rate.play_transparency(0, 1, 8.0, None, 0.0);
    for payload in [0, 1, 9999] {
        assert_eq!(poll(&mut world, 0x8004, payload), Some(true));
        assert_eq!(poll(&mut world, 2, payload), Some(true));
        assert_eq!(poll(&mut world, 8, payload), Some(false));
    }
    world.map.auto_rate.stop_colour_rate(Some(2));
    assert_eq!(poll(&mut world, 4, 1), Some(false));
    assert_eq!(poll(&mut world, 6, 1), Some(true));
    world.map.auto_rate.stop_transparency(None);
    assert_eq!(poll(&mut world, 0x000e, 1), Some(false));
}

#[test]
fn null_object_rate_wait_includes_named_and_cloned_records() -> io::Result<()> {
    let mut world = map_world();
    world
        .map
        .auto_rate
        .play_colour_rate_nodes(&[2, 4], 0, 2, 3.0, None, [0.0; 3]);
    world
        .map
        .auto_rate
        .play_scale_nodes(&[5], 0, 3.0, None, [2.0; 3]);
    assert_eq!(poll(&mut world, 4, 1), Some(true));
    assert_eq!(poll(&mut world, 8, 1), Some(true));
    world
        .map
        .auto_rate
        .rebind_named_for_clone(&[(2, 8), (4, 8), (5, 9)])
        .map_err(io::Error::other)?;
    assert_eq!(poll(&mut world, 4, 1), Some(true));
    assert_eq!(poll(&mut world, 8, 1), Some(true));
    world.map.auto_rate.stop_colour_rate(None);
    assert_eq!(poll(&mut world, 4, 1), Some(false));
    assert_eq!(poll(&mut world, 8, 1), Some(true));
    world.map.auto_rate.stop_scale();
    assert_eq!(poll(&mut world, 0x000e, 1), Some(false));
    Ok(())
}

#[test]
fn active_rate_returns_before_the_later_object_counter_arm() {
    let mut world = map_world();
    world
        .map
        .auto_rate
        .play_colour_rate(0, 1, 3.0, None, [0.0; 3]);
    assert_eq!(poll(&mut world, 0x0014, 1), Some(true));
    assert!(world.diagnostics().is_empty());
    world.map.auto_rate.stop_colour_rate(None);
    assert_eq!(poll(&mut world, 0x0014, 1), None);
    assert_eq!(
        world.diagnostics()[0].code,
        "session.trigger.background_object_rate_unowned"
    );
}

#[test]
fn missing_background_handler_settles_even_with_retained_rate_values() {
    let mut world = map_world();
    world
        .map
        .auto_rate
        .play_colour_rate(0, 1, 3.0, None, [0.0; 3]);
    world.map.displayed = None;
    assert_eq!(poll(&mut world, 0x801f, 1), Some(false));
    assert!(world.diagnostics().is_empty());
}
