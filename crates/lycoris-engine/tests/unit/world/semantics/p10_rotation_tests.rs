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
fn original_usa_760_5_hermite_command_reaches_world_controller_in_strict_mode() -> io::Result<()> {
    let policy = super::super::PlaybackPolicy {
        accuracy: crate::accuracy::AccuracyPolicy::Strict,
        ..super::super::PlaybackPolicy::default()
    };
    let mut world = World::new(GameBuild::Usa, policy);
    world.slot_defaults = (3, 0);
    let CreateOutcome::Created(id) = world.actors.create(3, 0, None, 0)? else {
        unreachable!()
    };
    let command = DecodedCommand {
        offset: 0x29e4,
        header: 0,
        opcode: 0x2d,
        argument: 1,
        operand_count: 4,
        keep_going: true,
        operands: vec![3, 0x0028_00b8, 0, 0x40ac_9402],
    };
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 0,
        script: 5,
    };
    world.actor_semantics_command_with_values(&mut StandAssets, origin, &command, None)?;
    let actor = world.actors.get(id).unwrap();
    assert!(
        actor.rotate.capture.is_none(),
        "SetMovePosture replaces the capture"
    );
    assert!(actor.rotate.active);
    assert!(actor.rotate.target.yaw.abs() > 0.0);
    Ok(())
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
        speed_limit: None,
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
