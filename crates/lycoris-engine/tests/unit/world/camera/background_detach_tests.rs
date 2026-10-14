use super::*;
use crate::{
    background::{BackgroundLoad, BackgroundSlot, BackgroundSlots},
    camera_runtime::{CameraMode, MoveFlags, MoveKind},
    commands::request::RequestOrigin,
    world::{MapResource, NoAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;

fn moving_world(primary: u16, secondary: u16) -> World {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| {
        let (map, status) = match index {
            0 => (123, primary),
            1 => (456, secondary),
            _ => (0, 0),
        };
        BackgroundSlot {
            map: if status == 0 { 0 } else { map },
            status,
            flags: 0,
            resource: (status != 0).then_some(MapResource {
                map: u32::from(map),
                serial: index as u64 + 1,
                disk: None,
            }),
        }
    }));
    for (kind, from, to) in [
        (MoveKind::CameraPosition, [-80, -200, 300], [40, -200, 200]),
        (MoveKind::TargetPosition, [140, -150, -50], [160, -150, -60]),
    ] {
        world.camera_system.system.move_camera_etc(
            kind,
            MoveFlags(2),
            &[
                MoveRecord::position(from, 0),
                MoveRecord::position(to, 1000),
            ],
        );
    }
    // DetachData clears the two vector owners, not every independent camera
    // controller or the character capture. A full CameraSystem reset is wrong.
    world
        .camera_system
        .system
        .move_camera_etc2(MoveKind::ZoomBase, MoveFlags(2), 1.0, 2.0, 300.0);
    world.camera_system.system.arm_capture(-1.0);
    world
}

fn load(world: &mut World, map: u32) -> std::io::Result<()> {
    world.background_load(
        &mut NoAssets,
        RequestOrigin {
            tick: 1,
            slot: 0,
            mode: 1,
            script: 1,
        },
        BackgroundLoad {
            slot: 0,
            map,
            option: false,
        },
    )
}

#[test]
fn primary_detach_prevents_old_cutscene_movement_overwriting_a_new_subject_capture()
-> std::io::Result<()> {
    for path in ["delete", "swap", "swap-delete", "replace"] {
        let mut world = moving_world(0x40, 4);
        match path {
            "delete" => assert!(world.delete_background_data(0)?),
            "swap" => assert!(world.swap_background_data(1, false)?),
            "swap-delete" => assert!(world.swap_background_data(1, true)?),
            _ => load(&mut world, 789)?,
        }
        let camera = &mut world.camera_system.system;
        assert_eq!(camera.mode(), CameraMode::None, "{path}");
        assert_eq!(camera.moving(), 0, "{path}");
        assert!(camera.slot(MoveKind::CameraPosition).is_none(), "{path}");
        assert!(camera.slot(MoveKind::TargetPosition).is_none(), "{path}");
        assert!(camera.slot(MoveKind::ZoomBase).is_some(), "{path}");
        assert_eq!(camera.capture().life_0c, 1.0, "{path}");

        // A battle pan captures the new subject once, then moves the camera
        // relative to that fixed target. An old target rate must not win later
        // in CameraProcess_PtoP, either on that tick or after capture expires.
        camera.set_camera_position([0.0; 3]);
        camera.set_target_position([0.0; 3]);
        camera.arm_capture(1.0);
        camera.set_capture_offset([0.0, -100.0, 0.0], true);
        camera.set_capture_posture([0.0; 3], false);
        camera.set_camera_target_coefficient(1.0, 0.0);
        camera.bind_camera_target(true)?;
        camera.move_camera_etc(
            MoveKind::CameraPosition,
            MoveFlags(0),
            &[
                MoveRecord::position([912, -615, 340], 0),
                MoveRecord::position([-668, -407, 531], 180),
            ],
        );
        let mut input = TickInput {
            capture_source: Some(SessionCamera::captured_object(
                Vector3 {
                    x: 500.0,
                    y: -1.0,
                    z: -600.0,
                },
                None,
            )),
            ..TickInput::default()
        };
        for tick in 0..180 {
            let frame = camera.run(&input)?;
            assert_eq!(frame.target, [500.0, -101.0, -600.0], "{path} tick {tick}");
            assert!(frame.eye.into_iter().all(f32::is_finite));
            input.capture_source = None;
        }
    }
    Ok(())
}

#[test]
fn non_primary_teardown_and_refused_or_reused_loads_preserve_camera_movement() -> std::io::Result<()>
{
    for (path, primary, secondary) in [
        ("secondary", 0x40, 0x40),
        ("raw-primary", 4, 0),
        ("detached-primary", 0x2000, 0),
        ("empty-primary", 0, 0),
        ("same-map", 0x40, 0),
        ("busy-swap", 0x40, 2),
    ] {
        let mut world = moving_world(primary, secondary);
        let before = world.camera_system.clone();
        match path {
            "secondary" => {
                world.delete_background_data(1)?;
            }
            "same-map" => load(&mut world, 123)?,
            "busy-swap" => assert!(!world.swap_background_data(1, false)?),
            _ => {
                world.delete_background_data(0)?;
            }
        }
        assert_eq!(world.camera_system, before, "{path}");
    }
    Ok(())
}
