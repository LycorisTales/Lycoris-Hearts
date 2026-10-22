use super::*;
use crate::{
    combat::{action::GrabState, setup::OrderFlags},
    commands::{
        actor_requests::{ConnectRotate, ConnectTarget, ConnectWrites, MoveConnect},
        actor_semantics::ActorRef,
    },
    movement::connect::CaptureTarget,
    placement::Vector3,
};
use lycoris_core::GameBuild;

fn shell(world: &mut World, number: u32, position: [f32; 3]) -> io::Result<ActorId> {
    world.battle.managers_present = true;
    let id = world
        .battle_make_character(
            &mut NoAssets,
            None,
            BattleOrder {
                character: number,
                instance: 0,
                stand: 0,
                placement_a: 0,
                placement_b: 0,
                placement_c: 0,
                flags: OrderFlags(0),
            },
            None,
        )?
        .ok_or_else(|| io::Error::other("grab fixture shell absent"))?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.attach_move_collision_classes()?;
    actor.render.differential_motion = true;
    actor.placement.position = Vector3::new(position[0], position[1], position[2]);
    actor.floor.landscape_follow = true;
    actor.floor.attribute = 1;
    actor.camera_walk = Some(crate::character_display::CharacterWalk {
        height: 10.0,
        radius: 2.0,
        half_x: 2.0,
        half_z: 2.0,
        kind: 1,
        centre_x: 0.0,
        centre_z: 0.0,
    });
    actor.run_display_matrix();
    Ok(id)
}

fn setup() -> io::Result<(World, ActorId, ActorId, EngineRandom)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    // Native SuckEnd aborts effect54 through the prepared effect/item owner.
    // This fixture has no item effects, but it still admits a valid raw table.
    world.battle.tables = Some(std::sync::Arc::new(
        crate::combat::assets::BattleSourceTables {
            item_parameters: std::sync::Arc::from(vec![0; 28]),
            ..Default::default()
        },
    ));
    let owner = shell(&mut world, 1, [10.0, 5.0, 70.0])?;
    let target = shell(&mut world, 2, [10.0, 8.0, 10.0])?;
    let walk = world
        .actors
        .get_mut(target)
        .unwrap()
        .camera_walk
        .as_mut()
        .unwrap();
    walk.radius = 3.0;
    walk.height = 20.0;
    world.battle.character_mut(owner).unwrap().action.grab = Some(GrabState {
        victim: target,
        remaining: 120.0,
    });
    Ok((world, owner, target, EngineRandom::from_seed(17)))
}

#[test]
fn reconnect_during_grab_keeps_the_new_move_owner_and_release_restores_its_delta() -> io::Result<()>
{
    let (mut world, owner, target, mut random) = setup()?;
    let replacement = shell(&mut world, 3, [100.0, 0.0, 20.0])?;
    world.actors.get_mut(replacement).unwrap().run_priority = 5;
    world.battle_grab_start(&mut NoAssets, owner, target, &mut random)?;
    let actor = world.actors.get(owner).unwrap();
    let mut params = crate::movement::ConnectParams::init();
    params.rate_b = 0.25;
    params.limit_a = -1.0;
    params.angle_x = 0.125;
    let request = MoveConnect {
        actor: ActorRef {
            index: owner.index,
            number: actor.number,
            variant: actor.packed & 255,
        },
        connect_type: 4,
        control: 0,
        target: Some(ConnectTarget::Character { character: (3, 0) }),
        name: None,
        capture_offset: None,
        reset: true,
        params,
        written: ConnectWrites {
            rate_b: true,
            limit_a: true,
            angle_x: true,
            ..Default::default()
        },
        rotate: ConnectRotate::None,
    };
    world.apply_movement_connect(&mut NoAssets, owner, &request)?;
    assert_eq!(world.actors.get(owner).unwrap().run_priority, 6);
    world.battle_grab_process(owner, 2.0)?;
    let actor = world.actors.get(owner).unwrap();
    let connection = actor.movement.connection();
    assert_eq!(connection.kind, 4);
    assert_eq!(
        connection.target,
        Some(CaptureTarget::Character {
            number: 3,
            variant: 0
        })
    );
    assert_eq!(connection.params.priority_delta, 5);
    assert_eq!(connection.params.angle_x, 0.125);
    assert_eq!(connection.params.rate_b, 0.25);
    assert!(connection.params.offset[2] < 60.0);
    assert_eq!(
        world.battle.plugins[&owner].grab_connection.unwrap().target,
        target
    );

    world.battle_suck_end(&mut NoAssets, owner, false, &mut random)?;
    let actor = world.actors.get(owner).unwrap();
    assert_eq!(
        actor.run_priority, 1,
        "only the current reconnect raise is undone"
    );
    assert_eq!(actor.movement.connection().kind, 0);
    assert_eq!(actor.movement.connection().params.priority_delta, 0);
    assert_eq!(actor.fall_character_bits & (1 << 10), 0);
    assert_eq!(actor.movement.connection().params.rate_b, 0.25);
    assert!(world.battle.plugins[&owner].grab_connection.is_none());
    assert!(world.battle.character(owner).unwrap().action.grab.is_none());
    world.battle_grab_process(owner, 1.0)?;
    assert!(world.actors.get(owner).unwrap().floor.landscape_follow);
    Ok(())
}
