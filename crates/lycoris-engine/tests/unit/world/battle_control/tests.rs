use super::*;
use crate::{
    combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        damage::DamageStats,
        setup::{BattleOrder, OrderFlags},
    },
    world::{PlaybackPolicy, battle_actors::BattlePlugins},
};
use lycoris_core::GameBuild;

struct Assets;
impl EventAssets for Assets {}

#[test]
fn moving_character_turns_at_its_authored_speed() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(1, 0, None, 0)? else {
        panic!("movement actor was not created");
    };
    let turn_speed = std::f32::consts::FRAC_PI_2 / 6.0;
    let actor = world.actors.get_mut(id).unwrap();
    actor.default_rotation_speed = Some(turn_speed);
    actor.rotate.set_chara_posture(Posture::default());
    let mut action = ActionState::new(true, [0, 1, 2, 3, 4], 4);
    action.kind = 1;
    action.animation_type = 2;
    world.battle.characters.push(BattleCharacter::new(
        id,
        BattleOrder {
            character: 1,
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
    )?);
    let mut plugins = BattlePlugins::default();
    plugins.catalog.motions.insert(3);
    world.battle.plugins.insert(id, plugins);
    let mut random = EngineRandom::from_seed(17);
    // The game's Move plugin issues this same direction on successive frames.
    // Each request must preserve a constant authored angular step, including
    // after a smooth posture set resets its own speed-limit mode.
    for step in 1..=6 {
        world.battle_move_direction(&mut Assets, id, [1.0, 0.0, 0.0], &mut random)?;
        let posture = world.actors.get_mut(id).unwrap().rotate.run(1.0);
        assert!((posture.yaw - turn_speed * step as f32).abs() < 0.002);
    }
    assert!(world.actors.get(id).unwrap().rotate.movement_allowed(0.002));
    Ok(())
}

fn facing_actor(world: &mut World, number: u32, position: [f32; 3]) -> io::Result<ActorId> {
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
        panic!("facing fixture actor was not created");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.placement.position =
        crate::placement::Vector3::new(position[0], position[1], position[2]);
    let mut action = ActionState::new(false, [0, 1, 2, 3, 4], 4);
    action.kind = 1;
    action.animation_type = 2;
    world.battle.characters.push(BattleCharacter::new(
        id,
        BattleOrder {
            character: number,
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
    )?);
    world.battle.plugins.insert(id, BattlePlugins::default());
    Ok(id)
}

#[test]
fn backstep_facing_gate_uses_wrapped_live_bearing_and_ignores_stale_rotate_target() -> io::Result<()>
{
    use crate::combat::action::{ActionCatalog, ActionFrameFacts};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let owner = facing_actor(&mut world, 1, [0.0; 3])?;
    let target = facing_actor(&mut world, 2, [0.0, -100.0, 100.0])?;
    let character = world.battle.character_mut(owner).unwrap();
    character.action.attack_target = Some(target);
    character.action.backstep_state = 1;
    character.target = Some(target);
    let mut catalog = ActionCatalog::default();
    catalog.motions.insert(10);
    let mut random = EngineRandom::from_seed(1);

    // The direction difference wraps 350 degrees against a target at 0,
    // yielding 10. A completed rotate capture still reports 0 and must not
    // start it.
    world.actors.get_mut(owner).unwrap().placement.posture.yaw = 350.0f32.to_radians();
    world.battle_rotation_difference(owner)?;
    let angle = world.battle.plugins[&owner].direction_difference;
    // Stepped through the posture's quaternion, its Euler angles (asinf/fast
    // acos), then the direction difference's atan2f/fmodf fold. About 10
    // degrees; the exact word depends on those EE routines (and on the
    // division rounding model), not on host trigonometry.
    let expected = |yaw_degrees: f32| {
        let quaternion = crate::dynamics::root_quaternion([0.0, yaw_degrees.to_radians(), 0.0]);
        let yaw = crate::particles::frame::quaternion_to_euler(quaternion)[1];
        direction_difference([0.0, 0.0], [0.0, 100.0], yaw)
    };
    assert_eq!(angle.to_bits(), expected(350.0).to_bits());
    assert!((angle - 10.0f32.to_radians()).abs() < 1.0e-3);
    let character = world.battle.character_mut(owner).unwrap();
    let parameters = character.action_parameters();
    let effects = character.action.advance_requests_before_colour(
        ActionFrameFacts {
            direction_difference: angle,
            target: Some(target),
            ..ActionFrameFacts::default()
        },
        parameters,
        &catalog,
        &mut random,
    )?;
    assert_eq!(character.action.backstep_state, 1);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::MotionRequest { action_kind: 6, .. }))
    );

    // Once the live facing is within the 5-degree threshold, an old rotate
    // target 180 degrees away cannot keep the backstep pending.
    let actor = world.actors.get_mut(owner).unwrap();
    actor.placement.posture.yaw = 358.0f32.to_radians();
    actor
        .rotate
        .set_chara_posture_smooth(Posture::from_yaw(std::f32::consts::PI));
    world.battle_rotation_difference(owner)?;
    let angle = world.battle.plugins[&owner].direction_difference;
    assert_eq!(angle.to_bits(), expected(358.0).to_bits());
    assert!((angle - 2.0f32.to_radians()).abs() < 1.0e-3);
    let character = world.battle.character_mut(owner).unwrap();
    let parameters = character.action_parameters();
    let effects = character.action.advance_requests_before_colour(
        ActionFrameFacts {
            direction_difference: angle,
            target: Some(target),
            ..ActionFrameFacts::default()
        },
        parameters,
        &catalog,
        &mut random,
    )?;
    assert_eq!(character.action.backstep_state, 2);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        ActionEffect::MotionRequest {
            motion: 10,
            action_kind: 6,
            ..
        }
    )));
    Ok(())
}

#[test]
fn escape_first_tick_enables_standard_action_invincibility() -> io::Result<()> {
    for (action_plugin, expected) in [(0x301, 6), (0x300, 4)] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let crate::actors::CreateOutcome::Created(id) = world.actors.create(1, 0, None, 0)? else {
            panic!("escape actor was not created");
        };
        let mut action = ActionState::new(true, [0, 1, 2, 3, 4], 4);
        action.base_status = 1;
        action.status_invincibility = 4;
        world.battle.characters.push(BattleCharacter::new(
            id,
            BattleOrder {
                character: 1,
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
        )?);
        let mut plugins = BattlePlugins::default();
        plugins.ids[0] = 0x103;
        plugins.ids[2] = action_plugin;
        plugins.escape = Some(crate::combat::control::EscapeControl::default());
        world.battle.plugins.insert(id, plugins);
        let mut interpreter = Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(17),
        );
        world.battle_escape_control_run(&mut Assets, id, 1.0, &mut interpreter)?;
        let action = &world.battle.character(id).unwrap().action;
        assert_eq!(action.status_invincibility, expected);
        assert!(action.is_invincible(None, false));
        assert!(!action.is_invincible(None, true));
        assert_eq!(
            world.battle.plugins[&id].escape.as_ref().unwrap().phase(),
            1
        );
        assert!(world.battle.plugins[&id].movement.is_moving());
        // The write belongs to phase 0, not every later process call.
        world
            .battle
            .character_mut(id)
            .unwrap()
            .action
            .status_invincibility = 0;
        world.battle_escape_control_run(&mut Assets, id, 1.0, &mut interpreter)?;
        assert_eq!(
            world
                .battle
                .character(id)
                .unwrap()
                .action
                .status_invincibility,
            0
        );
        assert!(!world.battle.character(id).unwrap().escaped);
        world.battle_escape_control_run(&mut Assets, id, 59.0, &mut interpreter)?;
        assert!(world.battle.character(id).unwrap().escaped);
    }
    Ok(())
}

fn movement_target_request(target: ActorId, attack_class: Option<u8>) -> MovementRequest {
    if let Some(class) = attack_class {
        MovementRequest::Attack {
            target,
            mode: -1,
            magnitude: 1.0,
            flags: 0,
            attack: AttackApproach {
                stop_range: 20.0,
                class,
                reach: 50.0,
                angle: 0.0,
                weapon_extent: false,
            },
        }
    } else {
        MovementRequest::Character {
            target,
            mode: -1,
            magnitude: 1.0,
            angle_offset: 0.0,
            flags: 0,
        }
    }
}

#[test]
fn movement_stop_checks_the_targets_own_grab_instead_of_its_holder() -> io::Result<()> {
    use crate::combat::action::GrabState;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let owner = facing_actor(&mut world, 1, [0.0; 3])?;
    let target = facing_actor(&mut world, 2, [0.0, 0.0, 100.0])?;
    for id in [owner, target] {
        world.actors.get_mut(id).unwrap().collision_present = false;
    }
    let target_character = world.battle.character_mut(target).unwrap();
    target_character.position = [0.0, 0.0, 100.0];
    target_character.action.grab = Some(GrabState {
        victim: owner,
        remaining: 120.0,
    });
    target_character.held_by = None;
    let mut random = EngineRandom::from_seed(17);
    for class in [None, Some(0), Some(1)] {
        world
            .battle
            .plugins
            .get_mut(&owner)
            .unwrap()
            .movement
            .start(owner, movement_target_request(target, class), 0.0)?;
        world.battle_movement_run(&mut Assets, owner, 1.0, &mut random)?;
        let movement = &world.battle.plugins[&owner].movement;
        assert_eq!(movement.result, MovementResult::TargetHeld);
        assert!(!movement.is_moving());
    }
    // A target held by someone else does not satisfy the sucking test.
    let target_character = world.battle.character_mut(target).unwrap();
    target_character.action.grab = None;
    target_character.held_by = Some(owner);
    target_character.position = [0.0, 0.0, 1.0];
    let movement = &mut world.battle.plugins.get_mut(&owner).unwrap().movement;
    movement.set_suitable_distance(2.0)?;
    movement.start(owner, movement_target_request(target, None), 0.0)?;
    world.battle_movement_run(&mut Assets, owner, 1.0, &mut random)?;
    assert_eq!(
        world.battle.plugins[&owner].movement.result,
        MovementResult::Arrived
    );
    Ok(())
}

#[test]
fn battle_camera_angles_use_libm_atan2f_and_ee_adds() {
    use crate::{fall_control::ee, world::fall_ground::atan2f};
    let pi = f32::from_bits(0x4049_0fdb);
    // The player angle: atan2f(x, z), z == 0 takes y, add.s pi.
    assert_eq!(
        battle_camera_player_yaw([1.0, 0.0, 3.0]).to_bits(),
        ee::add(pi, atan2f(1.0, 3.0)).to_bits()
    );
    assert_eq!(
        battle_camera_player_yaw([1.0, 2.0, 0.0]).to_bits(),
        ee::add(pi, atan2f(1.0, 2.0)).to_bits()
    );
    // The target angle: a length below 1 (VSQRT) fails.
    assert_eq!(battle_camera_target_yaw([0.0; 3], [0.5, 9.0, 0.5]), None);
    assert_eq!(
        battle_camera_target_yaw([0.0; 3], [3.0, 9.0, 4.0]).map(f32::to_bits),
        Some(ee::add(pi, atan2f(3.0, 4.0)).to_bits())
    );
}

#[test]
fn direction_difference_folds_libm_angles_with_ee_arithmetic() {
    use crate::{
        fall_control::ee,
        world::fall_ground::{atan2f, fmodf},
    };
    let tau = f32::from_bits(0x40c9_0fdb);
    // The direction difference: atan2f(target - own), fmodf by 2pi, add.s 2pi
    // below zero, then 2pi - d above pi.
    let bearing = ee::add(fmodf(atan2f(-1.0, -1.0), tau), tau);
    let expected = ee::sub(tau, ee::sub(bearing, 0.5));
    assert_eq!(
        direction_difference([0.0, 0.0], [-1.0, -1.0], 0.5).to_bits(),
        expected.to_bits()
    );
    assert_eq!(direction_difference([0.0, 0.0], [0.0, 1.0], 0.0), 0.0);
}

#[test]
fn look_at_posture_follows_cvector_look_at() {
    use crate::world::fall_ground::atan2f;
    // Look-at angles: pitch atan2f(-y, horizontal), yaw atan2f(x, z).
    let posture = look_at_posture([3.0, 0.0, 4.0]);
    assert_eq!(posture.yaw.to_bits(), atan2f(3.0, 4.0).to_bits());
    assert_eq!(posture.pitch.to_bits(), atan2f(-0.0, 5.0).to_bits());
    // x*x and z*z both zero pitch by -pi/2 for y >= 0.
    let straight = look_at_posture([0.0; 3]);
    assert_eq!(straight.pitch.to_bits(), 0xbfc9_0fdb);
    assert_eq!(straight.yaw, 0.0);
}

#[test]
fn damage_turn_smooths_to_the_yaw_and_skips_keep_facing() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = facing_actor(&mut world, 1, [0.0; 3])?;
    let target = facing_actor(&mut world, 2, [0.0, 0.0, 10.0])?;
    let turn = ActionEffect::TurnToYaw(1.0);
    assert!(world.battle_control_action_effect(&mut Assets, id, &turn)?);
    let rotate = &world.actors.get(id).unwrap().rotate;
    assert_eq!(rotate.target, Posture::from_yaw(1.0));
    assert!(rotate.capture.is_none());
    // A stale actor turns nothing and does not fail.
    let stale = ActorId {
        generation: target.generation.wrapping_add(1),
        ..target
    };
    world.battle_turn_to_yaw(stale, 2.0);
    // A damaged process leaves the keep-facing request waiting.
    let plugin = world.battle.plugins.get_mut(&id).unwrap();
    plugin.rotation.target = Some(target);
    plugin.rotation.state = 2;
    world.battle_rotation_run(id, true)?;
    assert_eq!(world.battle.plugins[&id].rotation.state, 2);
    assert!(world.actors.get(id).unwrap().rotate.capture.is_none());
    Ok(())
}

/// One action process: the action step, its facing effects, then keep-facing.
fn facing_process(world: &mut World, id: ActorId, random: &mut EngineRandom) -> io::Result<()> {
    use crate::combat::action::{ActionCatalog, ActionFrameFacts};
    let character = world.battle.character_mut(id).unwrap();
    let parameters = character.action_parameters();
    let effects = character.action.advance_requests_before_colour(
        ActionFrameFacts {
            delta: 1.0,
            ..ActionFrameFacts::default()
        },
        parameters,
        &ActionCatalog::default(),
        random,
    )?;
    for effect in &effects {
        world.battle_control_action_effect(&mut Assets, id, effect)?;
    }
    world.battle_rotation_run(id, false)
}

#[test]
fn keep_facing_resumes_once_a_targetless_turn_timer_runs_out() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = facing_actor(&mut world, 1, [0.0; 3])?;
    let target = facing_actor(&mut world, 2, [0.0, 0.0, 10.0])?;
    let plugin = world.battle.plugins.get_mut(&id).unwrap();
    plugin.rotation.target = Some(target);
    plugin.rotation.state = 2;
    let action = &mut world.battle.character_mut(id).unwrap().action;
    action.rotation_time = 1.0;
    action.attack_target = None;
    let mut random = EngineRandom::from_seed(1);

    // The timer runs out with nothing to face; keep-facing waits meanwhile.
    facing_process(&mut world, id, &mut random)?;
    assert_eq!(
        world.battle.character(id).unwrap().action.rotation_time,
        -1.0
    );
    assert_eq!(world.battle.plugins[&id].rotation.state, 2);
    assert!(world.actors.get(id).unwrap().rotate.capture.is_none());

    // The next process stops the expired turn and keep-facing captures again.
    facing_process(&mut world, id, &mut random)?;
    assert_eq!(
        world.battle.character(id).unwrap().action.rotation_time,
        0.0
    );
    assert_eq!(world.battle.plugins[&id].rotation.state, 1);
    assert!(matches!(
        world.actors.get(id).unwrap().rotate.capture,
        Some(crate::movement::RotateCapture::Character { character: 2, .. })
    ));
    Ok(())
}
