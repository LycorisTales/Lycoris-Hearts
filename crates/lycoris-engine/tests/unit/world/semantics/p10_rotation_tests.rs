use super::*;
use crate::{
    actors::CreateOutcome,
    commands::actor_semantics::{ActorRef, RotateRequest, RotateTarget},
    placement::Vector3,
};
use lycoris_core::GameBuild;

struct StandAssets;
impl EventAssets for StandAssets {
    fn map_stand_position(
        &mut self,
        map: u32,
        index: u32,
    ) -> io::Result<Option<crate::trigger_entry::StandPose>> {
        assert_eq!((map, index), (123, 42));
        Ok(Some(crate::trigger_entry::StandPose {
            authored: [100.0, 0.0, 200.0],
            rotation: [0.0, std::f32::consts::FRAC_PI_2, 0.0],
            empty: false,
        }))
    }
}

#[test]
fn command_2d_rotates_stand_offset_before_capture_and_interpolation() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, super::super::PlaybackPolicy::default());
    world.map.displayed = Some(123);
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 0,
        script: 1,
    };
    let actor = ActorRef {
        index: id.index,
        number: 7,
        variant: 0,
    };
    let request = |rotate_offset| RotateRequest {
        target: RotateTarget::StandVector {
            stand: 42,
            offset: Some(Vector3::new(0.0, 0.0, 10.0)),
            rotate_offset,
        },
        operation: 3,
        postprocess: 1,
        duration: 10.0,
        flags: 2,
        euler: [0.0; 3],
    };
    let mut assets = StandAssets;
    let mut created = None;
    assert!(world.apply_call(
        &mut assets,
        origin,
        0x2d,
        Call::Rotate {
            actor,
            request: request(true),
        },
        &mut created,
        None
    )?);
    let Some(movement::RotateCapture::Vector(point)) =
        world.actors.get(id).unwrap().rotate.capture.as_ref()
    else {
        unreachable!()
    };
    assert!((point[0] - 110.0).abs() < 1e-4, "{point:?}");
    assert!(point[1].abs() < 1e-4, "{point:?}");
    assert!((point[2] - 200.0).abs() < 1e-4, "{point:?}");
    assert!(
        world.actors.get(id).unwrap().rotate.current.yaw.abs() < 1e-6,
        "target is resolved before the first interpolation tick"
    );
    assert!(world.apply_call(
        &mut assets,
        origin,
        0x2d,
        Call::Rotate {
            actor,
            request: request(false),
        },
        &mut created,
        None
    )?);
    let Some(movement::RotateCapture::Vector(point)) =
        world.actors.get(id).unwrap().rotate.capture.as_ref()
    else {
        unreachable!()
    };
    assert_eq!(*point, [100.0, 0.0, 210.0]);
    Ok(())
}

#[test]
fn command_2d_operation_6_turns_the_body_to_the_left_stick() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, super::super::PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 0,
        script: 1,
    };
    let actor = ActorRef {
        index: id.index,
        number: 7,
        variant: 0,
    };
    let stick_turn = |postprocess| Call::Rotate {
        actor,
        request: RotateRequest {
            target: RotateTarget::Halt,
            operation: 6,
            postprocess,
            duration: -1.0,
            flags: 0,
            euler: [0.0; 3],
        },
    };
    let mut assets = crate::world::NoAssets;
    let mut created = None;
    // The camera looks along +Z.
    world.camera.position = Vector3::new(0.0, 0.0, 0.0);
    world.camera.target = Vector3::new(0.0, 0.0, 1.0);
    world.battle.pad.connected = true;

    // 2D1C58..2D1C64 with post-process 1: the type alone.
    assert!(world.apply_call(&mut assets, origin, 0x2d, stick_turn(1), &mut created, None)?);
    let rotate = &world.actors.get(id).unwrap().rotate;
    assert!(rotate.stick_turn());
    assert!(rotate.active);
    assert_eq!(rotate.rate, 0.2);

    // 29EE58..29EE68: a radius of 9 leaves +0x20 alone.
    world.battle.pad.sticks = [128 + 32 + 9, 128, 128, 128];
    world.rotate_stage(1.0);
    let entry = world.actors.get(id).unwrap();
    assert_eq!(entry.rotate.target.yaw, 0.0);
    assert!(entry.placement.posture.yaw.abs() < 1.0e-6);

    // Stick right at radius 90: yaw 0x3FC90FDB (29EF48), and Run
    // 29F308..29F3A4 slerps +0x30 to it at +0x40 = 0.2.
    world.battle.pad.sticks = [255, 128, 128, 128];
    world.rotate_stage(1.0);
    let entry = world.actors.get(id).unwrap();
    assert_eq!(entry.rotate.target.yaw.to_bits(), 0x3fc9_0fdb);
    let yaw = entry.placement.posture.yaw;
    assert!(yaw > 0.1 && yaw < 0.6, "{yaw}");
    assert!(entry.rotate.stick_turn());

    // Post-process 0 (2D1D34..2D1E70) copies +0x20 to +0x30 and stores
    // +0x40 = 1.0: a Run then lands on the stick's yaw (up is the camera's
    // own heading, 0).
    assert!(world.apply_call(&mut assets, origin, 0x2d, stick_turn(0), &mut created, None)?);
    let entry = world.actors.get(id).unwrap();
    assert!(entry.rotate.stick_turn());
    assert!((entry.placement.posture.yaw - f32::from_bits(0x3fc9_0fdb)).abs() < 1.0e-3);
    world.battle.pad.sticks = [128, 1, 128, 128];
    world.rotate_stage(1.0);
    let yaw = world.actors.get(id).unwrap().placement.posture.yaw;
    assert!(yaw.abs() < 1.0e-3, "{yaw}");

    // SetTargetVector 29E978 writes its own type: the stick is ignored again.
    world.battle.pad.sticks = [255, 128, 128, 128];
    assert!(world.apply_call(
        &mut assets,
        origin,
        0x2d,
        Call::Rotate {
            actor,
            request: RotateRequest {
                target: RotateTarget::Vector(Vector3::new(0.0, 0.0, 100.0)),
                operation: 0,
                postprocess: 1,
                duration: -1.0,
                flags: 2,
                euler: [0.0; 3],
            },
        },
        &mut created,
        None
    )?);
    assert!(!world.actors.get(id).unwrap().rotate.stick_turn());
    world.rotate_stage(1.0);
    let entry = world.actors.get(id).unwrap();
    assert!(
        entry.rotate.target.yaw.abs() < 1.0e-4,
        "{:?}",
        entry.rotate.target
    );
    Ok(())
}
