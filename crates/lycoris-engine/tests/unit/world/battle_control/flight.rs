use super::*;
use crate::{
    actors::CreateOutcome,
    animation_precreate::collision::{
        CollisionControllerLayout, CollisionNode, CollisionRuntimeState,
    },
    combat::{
        action::{ActionState, GrabState},
        character::{BattleCharacter, CharacterParameters},
        damage::DamageStats,
        movement::MovementState,
        setup::{BattleOrder, OrderFlags},
    },
    fall_control::NativeQuad,
    placement::Vector3,
    world::{PlaybackPolicy, battle_actors::BattlePlugins},
};
use lycoris_core::GameBuild;

struct Assets;
impl EventAssets for Assets {}

fn flight_actor(y: f32) -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1019, 0, None, 0)? else {
        panic!("flight fixture actor was not created");
    };
    let actor = world.actors.get_mut(id).unwrap();
    // Model attachment prepares an RTA handler before mask1 constructs the
    // field Collision class and reads its independent movement-radius cache.
    actor.animation.collision_fields =
        CollisionRuntimeState::from_layout(CollisionControllerLayout {
            handler_present: true,
            nodes: vec![CollisionNode {
                volume_index: 0,
                broad_channel: 0x20,
                last_sibling: true,
                ..CollisionNode::default()
            }],
            volume_count: 1,
            volume_words: vec![[
                30.0f32.to_bits(),
                30.0f32.to_bits(),
                30.0f32.to_bits(),
                0x21,
                0,
                0,
                0,
                30.0f32.to_bits(),
            ]],
        })?;
    actor.attach_move_collision_classes()?;
    actor.data_attached = true;
    actor.render.differential_motion = true;
    actor.placement.position = Vector3::new(0.0, y, 0.0);
    actor.floor.last_height = 0.0;
    let mut action = ActionState::new(false, [0, 1, 2, 3, 4], 4);
    action.base_status = 1;
    let mut character = BattleCharacter::new(
        id,
        BattleOrder {
            character: 1019,
            instance: 0,
            stand: 0,
            placement_a: 0,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(0),
        },
        CharacterParameters {
            hp: 100,
            hp_max: 100,
            damage: DamageStats::default(),
            volty: 0,
            ailment: 0,
        },
        action,
    )?;
    character.position = [0.0, y, 0.0];
    world.battle.characters.push(character);
    let mut plugin = BattlePlugins::default();
    plugin.ids[4] = 0x502;
    plugin.movement = MovementState::new(MovementKind::Flying);
    world.battle.plugins.insert(id, plugin);
    Ok((world, id))
}

fn run_fly(world: &mut World, id: ActorId) -> io::Result<()> {
    let position = world.actors.get(id).unwrap().local_position().as_array();
    world.battle.character_mut(id).unwrap().position = position;
    world.battle_movement_run(&mut Assets, id, 1.0, &mut EngineRandom::from_seed(17))
}

#[test]
fn fly_uses_collision_height_and_adds_correction_to_pending_differ() -> io::Result<()> {
    let (mut world, id) = flight_actor(-260.0)?;
    world.actors.get_mut(id).unwrap().animation.root_delta = [3.0, -2.0, 5.0];
    // The absent background returns input Y. Command_GetGroundHeight38CA38
    // must instead use Collision+64=0, so this actor descends toward -200.
    run_fly(&mut world, id)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.local_position().as_array(), [0.0, -260.0, 0.0]);
    assert_eq!(actor.animation.root_delta, [3.0, 8.0, 5.0]);
    assert!(actor.animation.root_delta_native_frame);
    assert_eq!(actor.fall.as_ref().unwrap().section, 11);
    assert_eq!(actor.floor.attribute & 2, 0);
    world.animation.reflect_actor_differ(&mut world.actors, id);
    assert_eq!(
        world.actors.get(id).unwrap().local_position().as_array(),
        [3.0, -252.0, 5.0]
    );
    Ok(())
}

#[test]
fn fly_attack_approach_does_not_chase_its_own_airborne_height() -> io::Result<()> {
    let (mut world, id) = flight_actor(-200.0)?;
    world.battle.character_mut(id).unwrap().action.attack_phase = 2;
    // Original Ripple Bat BCB1530 +164 sets200 once. Its attacks25/27
    // move the root down30 units, not hundreds upward. Native status3
    // permits AdjustHeight while this attack approach is pending.
    for tick in 0..60 {
        world.actors.get_mut(id).unwrap().animation.root_delta =
            [0.0, if tick < 10 { 3.0 } else { 0.0 }, 0.0];
        run_fly(&mut world, id)?;
        world.animation.reflect_actor_differ(&mut world.actors, id);
        let y = world.actors.get(id).unwrap().local_position().y;
        assert!((-200.0..=-197.0).contains(&y), "tick{tick}: y={y}");
    }
    assert_eq!(world.actors.get(id).unwrap().local_position().y, -200.0);
    Ok(())
}

#[test]
fn fly_background_fallback_requires_missing_collision_or_exact_height_sentinel() -> io::Result<()> {
    for (collision_present, height, expected) in [
        (true, 0.0, 10.0),
        (true, crate::movement::FOLLOW_OFF_HEIGHT, -10.0),
        (false, 0.0, -10.0),
    ] {
        let (mut world, id) = flight_actor(-260.0)?;
        let actor = world.actors.get_mut(id).unwrap();
        actor.collision_present = collision_present;
        actor.floor.last_height = height;
        run_fly(&mut world, id)?;
        assert_eq!(
            world.actors.get(id).unwrap().animation.root_delta[1],
            expected
        );
    }
    Ok(())
}

#[test]
fn fly_ground_touch_does_not_gate_height_but_attack_and_grab_do() -> io::Result<()> {
    let (mut world, id) = flight_actor(-260.0)?;
    world.battle.plugins.get_mut(&id).unwrap().movement.frozen = true;
    run_fly(&mut world, id)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.floor.attribute & 2, 2);
    assert_eq!(actor.animation.root_delta, [0.0, 10.0, 0.0]);

    world.actors.get_mut(id).unwrap().animation.root_delta = [1.0, -3.0, 2.0];
    world.battle.character_mut(id).unwrap().action.attack_phase = 3;
    assert_eq!(
        world.battle.character(id).unwrap().action.public_status(),
        13
    );
    run_fly(&mut world, id)?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.root_delta,
        [1.0, -3.0, 2.0]
    );
    world.battle.character_mut(id).unwrap().action.attack_phase = 0;
    world.battle.character_mut(id).unwrap().action.grab = Some(GrabState {
        victim: id,
        remaining: 120.0,
    });
    run_fly(&mut world, id)?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.root_delta,
        [1.0, -3.0, 2.0]
    );
    Ok(())
}

#[test]
fn fly_correction_obeys_later_fall_replacement_and_reflect_gate() -> io::Result<()> {
    let (mut world, id) = flight_actor(-260.0)?;
    let fall = world.actors.get_mut(id).unwrap().fall.as_mut().unwrap();
    fall.section = 3;
    fall.velocity = NativeQuad::from_f32([0.0, 5.0, 0.0, 1.0]);
    run_fly(&mut world, id)?;
    assert_eq!(world.actors.get(id).unwrap().animation.root_delta[1], 10.0);
    world.fall_move_actor(&mut Assets, id, 1.0)?;
    assert_eq!(world.actors.get(id).unwrap().animation.root_delta[1], 5.0);
    world.animation.reflect_actor_differ(&mut world.actors, id);
    assert_eq!(world.actors.get(id).unwrap().local_position().y, -255.0);

    let actor = world.actors.get_mut(id).unwrap();
    actor.fall.as_mut().unwrap().section = 11;
    actor.render.differential_motion = false;
    run_fly(&mut world, id)?;
    assert_eq!(world.actors.get(id).unwrap().animation.root_delta[1], 10.0);
    world.animation.reflect_actor_differ(&mut world.actors, id);
    assert_eq!(world.actors.get(id).unwrap().local_position().y, -255.0);
    assert_eq!(world.actors.get(id).unwrap().animation.root_delta, [0.0; 3]);
    Ok(())
}

#[test]
fn fly_mode_two_remains_an_immediate_position_write() -> io::Result<()> {
    let (mut world, id) = flight_actor(-260.0)?;
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .movement
        .height_mode = 2;
    world.actors.get_mut(id).unwrap().animation.root_delta = [1.0, 2.0, 3.0];
    run_fly(&mut world, id)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.local_position().y, -200.0);
    assert_eq!(actor.animation.root_delta, [1.0, 2.0, 3.0]);
    Ok(())
}
