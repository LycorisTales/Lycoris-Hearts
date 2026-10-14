use super::*;
use crate::{
    animation_precreate::collision::{
        CollisionControllerLayout, CollisionNode, CollisionRuntimeState,
    },
    combat::{
        action::ActionState,
        assets::BattleSourceTables,
        character::{BattleCharacter, CharacterParameters},
        damage::DamageStats,
        setup::{BattleOrder, OrderFlags},
    },
    world::{PlaybackPolicy, battle_actors::BattlePlugins},
};
use lycoris_core::GameBuild;
use lycoris_formats::apc::{ApcFile, ApcLimits};
use std::sync::Arc;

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
    // The native Move plugin issues this same direction on successive frames.
    // Each request must preserve a constant authored angular step, including
    // after SetCharaPostureSmooth resets its own speed-limit mode.
    for step in 1..=6 {
        world.battle_move_direction(&mut Assets, id, [1.0, 0.0, 0.0], &mut random)?;
        let posture = world.actors.get_mut(id).unwrap().rotate.run(1.0);
        assert!((posture.yaw - turn_speed * step as f32).abs() < 0.002);
    }
    assert!(world.actors.get(id).unwrap().rotate.remaining_angle() < 0.002);
    Ok(())
}

#[test]
fn walk_and_steering_use_collision_cache_without_requiring_character_walk() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut actors = Vec::new();
    for (number, radius) in [(1, 30.0f32), (4136, 30_000.0)] {
        let crate::actors::CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)?
        else {
            panic!("movement fixture actor was not created");
        };
        let actor = world.actors.get_mut(id).unwrap();
        actor.collision_present = true;
        actor.floor.attribute = 4;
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
                    radius.to_bits(),
                    radius.to_bits(),
                    radius.to_bits(),
                    0x21,
                    0,
                    0,
                    0,
                    radius.to_bits(),
                ]],
            })?;
        if number == 1 {
            actor.camera_walk = Some(crate::character_display::CharacterWalk {
                height: 10.0,
                radius: 2.0,
                half_x: 2.0,
                half_z: 2.0,
                kind: 1,
                centre_x: 0.0,
                centre_z: 0.0,
            });
        }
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
            ActionState::new(true, [0, 1, 2, 3, 4], 4),
        )?);
        actors.push(id);
    }
    let owner = actors[0];
    let shot = actors[1];
    assert!(world.actors.get(shot).unwrap().camera_walk.is_none());
    assert_eq!(world.battle_walk_collision(owner)?.unwrap().radius, 30.0);
    assert_eq!(world.battle_walk_collision(shot)?.unwrap().radius, 30_000.0);
    let steering = world.battle_steering_characters()?;
    assert_eq!(steering.len(), 2);
    assert_eq!(steering[1].radius, 30_000.0);
    // The actual cached radius blocks this near edge; the separate authored
    // CharacterWalk radius2 would incorrectly admit it.
    assert!(!can_walk_2d(
        [0.0, 0.0, 10.0],
        world.battle_walk_collision(owner)?,
        WalkFloorFacts {
            bad_height: false,
            flags: 0,
        },
        &[LandscapeLine {
            start: [-100.0, 0.0],
            end: [100.0, 0.0],
            attribute: None,
        }],
    )?);
    world.battle_set_move_collision_radius(owner, 47.0)?;
    assert_eq!(world.battle_walk_collision(owner)?.unwrap().radius, 47.0);
    assert_eq!(
        world.actors.get(owner).unwrap().camera_walk.unwrap().radius,
        2.0
    );
    world.actors.get_mut(shot).unwrap().collision_present = false;
    assert!(world.battle_walk_collision(shot)?.is_none());
    assert_eq!(world.battle_steering_characters()?.len(), 1);
    Ok(())
}

#[test]
fn approach_uses_upcoming_parameter_zero_without_changing_current_selector() -> io::Result<()> {
    let target = ActorId {
        index: 1,
        generation: 1,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(owner) = world.actors.create(1, 0, None, 0)? else {
        panic!("owner actor was not created");
    };
    // A genuine mutable attack-channel sphere, with an authored centre and
    // final-list tag. Movement must resize these source volumes, not create
    // an independent overlap sphere from the published attack_range.
    let authored_centre = [2.0f32, 3.0, 4.0];
    world
        .actors
        .get_mut(owner)
        .unwrap()
        .animation
        .collision_fields = CollisionRuntimeState::from_layout(CollisionControllerLayout {
        handler_present: true,
        nodes: vec![CollisionNode {
            volume_index: 0,
            broad_channel: 4,
            volume_channel: 4,
            last_sibling: true,
            ..CollisionNode::default()
        }],
        volume_count: 1,
        volume_words: vec![[
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            0x21,
            authored_centre[0].to_bits(),
            authored_centre[1].to_bits(),
            authored_centre[2].to_bits(),
            1.0f32.to_bits(),
        ]],
    })?;
    world.battle.characters.push(BattleCharacter::new(
        owner,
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
        ActionState::new(true, [0, 1, 2, 3, 4], 4),
    )?);
    let mut plugin = BattlePlugins::default();
    plugin.ids[3] = 0x401;
    plugin.attack_keys = [4, 0, 0];
    world.battle.plugins.insert(owner, plugin);

    // One native counted APC group, motion25, parameter0. Its approach facts
    // deliberately differ from the global dummy (range0/reach350).
    let mut bytes = vec![0; 0x40 + 12 + 16 + 0x3c];
    bytes[..4].copy_from_slice(b"0CPA");
    bytes[4..8].copy_from_slice(&0x0002_0A00u32.to_le_bytes());
    bytes[8..10].copy_from_slice(&1u16.to_le_bytes());
    bytes[0x40] = 4;
    bytes[0x43] = 26;
    bytes[0x4a..0x4c].copy_from_slice(&88u16.to_le_bytes());
    let set = 0x4c;
    bytes[set..set + 2].copy_from_slice(&25u16.to_le_bytes());
    bytes[set + 2] = 1;
    bytes[set + 4..set + 6].copy_from_slice(&45u16.to_le_bytes());
    bytes[set + 7] = 3;
    let parameter = set + 16;
    bytes[parameter + 2] = 4;
    bytes[parameter + 8..parameter + 10].copy_from_slice(&75u16.to_le_bytes());
    bytes[parameter + 10..parameter + 12].copy_from_slice(&120u16.to_le_bytes());
    bytes[parameter + 15] = 1;
    bytes[parameter + 0x14..parameter + 0x18].copy_from_slice(&1.0f32.to_le_bytes());
    world.battle.tables = Some(Arc::new(BattleSourceTables {
        attacks: vec![Some(Arc::new(ApcFile::parse(
            &bytes,
            ApcLimits::default(),
        )?))],
        ..BattleSourceTables::default()
    }));
    assert_eq!(
        world.battle_attack_for_motion(owner, 25, -1)?.stop_range,
        0.0
    );
    world.battle_control_action_effect(
        &mut Assets,
        owner,
        &ActionEffect::Approach {
            target,
            attack_motion: 25,
        },
    )?;
    let plugin = world.battle.plugins.get(&owner).unwrap();
    assert_eq!(plugin.attack_parameter, -1, "approach does not activate A0");
    let Some(MovementRequest::Attack {
        attack,
        target: actual_target,
        ..
    }) = plugin.movement.request
    else {
        panic!("approach request was not retained");
    };
    assert_eq!(actual_target, target);
    assert_eq!(attack.stop_range, 45.0);
    assert_eq!(attack.reach, 75.0);
    assert!(attack.weapon_extent);
    assert_eq!(
        world
            .battle
            .character(owner)
            .unwrap()
            .collision
            .attack_range,
        75.0
    );
    let rta = &world.actors.get(owner).unwrap().animation.collision_fields;
    assert_eq!(rta.volumes()[0][..3], [75.0f32.to_bits(); 3]);
    assert_eq!(rta.volumes()[0][7], 75.0f32.to_bits());
    assert_eq!(rta.volumes()[0][3], 0x21);
    assert_eq!(rta.volumes()[0][4..7], authored_centre.map(f32::to_bits));
    assert_eq!(rta.layout().nodes[0].sphere_words[3], 1075.0f32.to_bits());
    Ok(())
}

#[test]
fn native_camera_follow_faces_from_camera_target_toward_opponent() -> io::Result<()> {
    let origin = [30.0, -100.0, 80.0];
    for target in [
        [130.0, 0.0, 80.0],
        [-70.0, 0.0, 80.0],
        [30.0, 0.0, 180.0],
        [30.0, 0.0, -20.0],
    ] {
        let yaw = battle_camera_target_yaw(origin, target).unwrap();
        let mut orbit = crate::camera_runtime::orbit::OrbitCamera::default();
        orbit.radius = 400.0;
        orbit.height = -100.0;
        orbit.set_yaw(yaw, 0);
        let eye = orbit.pose(origin, |_, _, _| Ok((0.0, None)))?;
        let look = [origin[0] - eye[0], origin[2] - eye[2]];
        let toward = [target[0] - origin[0], target[2] - origin[2]];
        assert!(look[0] * toward[0] + look[1] * toward[1] > 0.0);
    }
    assert_eq!(battle_camera_target_yaw(origin, [30.5, 1000.0, 80.0]), None);
    assert!(battle_camera_target_yaw(origin, [31.0, 1000.0, 80.0]).is_some());
    Ok(())
}

#[test]
fn native_player_camera_uses_forward_axis_and_vertical_fallback() {
    let pi = f32::from_bits(0x4049_0fdb);
    assert_eq!(battle_camera_player_yaw([0.0, 0.0, 1.0]), pi);
    assert_eq!(
        battle_camera_player_yaw([1.0, -1.0, 0.0]),
        pi + 1.0f32.atan2(-1.0)
    );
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
fn action_facing_reads_captured_target_and_live_positions_instead_of_rotation_capture()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let owner = facing_actor(&mut world, 1, [20.0, 100.0, -30.0])?;
    let target = facing_actor(&mut world, 2, [120.0, -300.0, -30.0])?;
    let newer_target = facing_actor(&mut world, 3, [20.0, 0.0, 70.0])?;
    let character = world.battle.character_mut(owner).unwrap();
    character.action.attack_target = Some(target);
    character.target = Some(newer_target);
    // All BattleCharacter position caches remain at their default. Native
    // GetDirectionDif398180 reads the live field model positions instead.
    world
        .actors
        .get_mut(owner)
        .unwrap()
        .rotate
        .set_chara_posture(Posture::default());
    assert_eq!(
        world.actors.get(owner).unwrap().rotate.remaining_angle(),
        0.0
    );
    world.battle_rotation_difference(owner)?;
    assert!(
        (world.battle.plugins[&owner].direction_difference - std::f32::consts::FRAC_PI_2).abs()
            < 1.0e-5
    );

    // The retained target moves into view before RotateClass updates. Its
    // old smoothing target may still be a different direction entirely.
    let actor = world.actors.get_mut(owner).unwrap();
    actor
        .rotate
        .set_chara_posture_smooth(Posture::from_yaw(std::f32::consts::PI));
    world.actors.get_mut(target).unwrap().placement.position =
        crate::placement::Vector3::new(20.0, -300.0, 70.0);
    world.battle_rotation_difference(owner)?;
    assert_eq!(world.battle.plugins[&owner].direction_difference, 0.0);
    Ok(())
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

    // Source398180 wraps 350 degrees against a target at0, yielding10.
    // A completed RotateClass capture still reports0 and must not start it.
    world.actors.get_mut(owner).unwrap().placement.posture.yaw = 350.0f32.to_radians();
    world.battle_rotation_difference(owner)?;
    let angle = world.battle.plugins[&owner].direction_difference;
    assert!((angle - 10.0f32.to_radians()).abs() < 1.0e-5);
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

    // Once the live facing is within the native5-degree threshold, an old
    // RotateClass target180 degrees away cannot keep the backstep pending.
    let actor = world.actors.get_mut(owner).unwrap();
    actor.placement.posture.yaw = 358.0f32.to_radians();
    actor
        .rotate
        .set_chara_posture_smooth(Posture::from_yaw(std::f32::consts::PI));
    world.battle_rotation_difference(owner)?;
    let angle = world.battle.plugins[&owner].direction_difference;
    assert!((angle - 2.0f32.to_radians()).abs() < 1.0e-5);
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
fn action_facing_reads_model_locals_and_native_null_model_zeroes() -> io::Result<()> {
    use crate::placement::{AttachedTransform, Attachment, Placement, Vector3};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let owner = facing_actor(&mut world, 1, [-1000.0, 0.0, 1000.0])?;
    let target = facing_actor(&mut world, 2, [-1000.0, 0.0, 2000.0])?;
    world
        .battle
        .character_mut(owner)
        .unwrap()
        .action
        .attack_target = Some(target);
    let own_local = Placement {
        position: Vector3::new(20.0, 0.0, -30.0),
        posture: Posture::from_yaw(std::f32::consts::FRAC_PI_2),
    };
    for (id, local) in [
        (owner, own_local),
        (
            target,
            Placement {
                position: Vector3::new(120.0, 0.0, -30.0),
                ..Placement::default()
            },
        ),
    ] {
        world.actors.get_mut(id).unwrap().attachment = Some(Attachment::BackgroundRoot {
            name: [0; 16],
            transform: AttachedTransform {
                local,
                ..AttachedTransform::default()
            },
        });
    }
    // The native reader uses raw model+20/+30, not the composed+90 matrix.
    world.battle_rotation_difference(owner)?;
    assert!(world.battle.plugins[&owner].direction_difference.abs() < 1.0e-5);

    // A field character can outlive its model. Native substitutes zero PRS,
    // not its retained local/world placement or last RotateClass capture.
    world.actors.get_mut(target).unwrap().data_attached = false;
    world.battle_rotation_difference(owner)?;
    let expected = std::f32::consts::FRAC_PI_2 - (-20.0f32).atan2(30.0);
    assert!((world.battle.plugins[&owner].direction_difference - expected).abs() < 1.0e-5);
    world.actors.get_mut(owner).unwrap().data_attached = false;
    world.battle_rotation_difference(owner)?;
    assert_eq!(world.battle.plugins[&owner].direction_difference, 0.0);
    Ok(())
}

#[test]
fn escape_first_tick_enables_native_standard_action_invincibility() -> io::Result<()> {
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
        // The native write belongs to phase0, not every later Process call.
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
    // A target held by someone else does not satisfy Action.IsSucking.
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
fn dead_attack_target_stops_before_world_collision_geometry_is_loaded() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let owner = facing_actor(&mut world, 1, [0.0; 3])?;
    let target = facing_actor(&mut world, 2, [0.0, 0.0, 100.0])?;
    for id in [owner, target] {
        world.actors.get_mut(id).unwrap().collision_present = false;
    }
    let target_character = world.battle.character_mut(target).unwrap();
    target_character.hp_writable = true;
    target_character.hp = 0;
    let mut random = EngineRandom::from_seed(17);
    // No RTA body/model source is installed. Native IsLive rejects first.
    for class in [0, 1] {
        world
            .battle
            .plugins
            .get_mut(&owner)
            .unwrap()
            .movement
            .start(owner, movement_target_request(target, Some(class)), 0.0)?;
        world.battle_movement_run(&mut Assets, owner, 1.0, &mut random)?;
        let movement = &world.battle.plugins[&owner].movement;
        assert_eq!(movement.result, MovementResult::TargetLost);
        assert!(!movement.is_moving());
    }
    Ok(())
}
