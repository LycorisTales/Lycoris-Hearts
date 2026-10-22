use super::*;
use crate::world::{MapResource, PlaybackPolicy, map_object_animation};
use lycoris_core::GameBuild;
use std::{io, sync::Arc};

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
