use super::*;
use crate::{
    combat::{
        action::ActionState,
        assets::BattleSourceTables,
        character::CharacterParameters,
        effects::{
            EffectActor, EffectCommand, EffectElement, EffectOwner, EffectRevisions, EffectRuntime,
        },
        parameters::BattleParameters,
        setup::{BattleOrder, OrderFlags},
    },
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    movement::{
        FloorFollow, FloorInput,
        battle_floor::{BattleBody, BattleGroundQuery, BattleHeight, character_run_battle},
    },
};
use std::sync::Arc;

// Exact eight bytes at USA battleoverlay29 3F3770, already retained inside
// production BattleSourceTables.battle_window_native. Fixtures retain the
// same source addressing; this test does not import a research CSV at Run.
const MODIFIERS: [u8; 8] = [0x1a, 0x1b, 0x1c, 0x1d, 0x1f, 0x20, 0x6c, 0x58];
fn id(index: u16) -> ActorId {
    ActorId {
        index,
        generation: 1,
    }
}
fn world() -> World {
    let items: Arc<[u8]> = Arc::from(vec![0; ITEM_PARAMETER_BYTES]);
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "formation-start-fixture".into(),
        items.clone(),
    )
    .unwrap();
    let ready = seed.ready_mut().unwrap();
    let mut native = vec![0; 0x3f3d68 - 0x3f2cc0];
    native[0x3f3770 - 0x3f2cc0..0x3f3778 - 0x3f2cc0].copy_from_slice(&MODIFIERS);
    let tables = BattleSourceTables {
        item_parameters: items,
        battle_window_native: Arc::from(native),
        ..Default::default()
    };
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    for index in 1..=3u16 {
        let person = ready.state.people.get_mut(u32::from(index)).unwrap();
        for at in [0, 4, 12] {
            person.prefix_mut()[at..at + 4].copy_from_slice(&100i32.to_le_bytes());
        }
        let order = BattleOrder {
            character: u32::from(index),
            instance: 0,
            stand: 0,
            placement_a: 0,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(0),
        };
        let parameter = BattleParameters::initialize(order, Some(person), &tables).unwrap();
        let mut character = BattleCharacter::new(
            id(index),
            order,
            CharacterParameters {
                hp: 100,
                hp_max: 100,
                damage: parameter.damage_stats(),
                volty: 50,
                ailment: 0,
            },
            ActionState::new(false, [0, 1, 2, 3, 4], 4),
        )
        .unwrap();
        character.attach_status = 4;
        character.position = [15.0 * f32::from(index - 1), 0.0, 0.0];
        let plugin = super::super::battle_actors::BattlePlugins {
            ids: [0x100, 0x200, 0x301, 0x401, 0x500, 0x600],
            attached: true,
            ..Default::default()
        };
        world.battle.characters.push(character);
        world.battle.parameters.insert(id(index), parameter);
        world.battle.plugins.insert(id(index), plugin);
    }
    world.battle.tables = Some(Arc::new(tables));
    world.install_session_seed(ready.clone());
    world
}

#[test]
fn formation_start_aborts_exact_source_modifiers_before_member_effects() -> io::Result<()> {
    let mut world = world();
    // Buff Finish presentation queries the genuinely live battle owner.
    world.application.records[0] = super::super::application::ProcessTask {
        status: 7,
        number: 4,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    let mut ids = Vec::new();
    for kind in MODIFIERS {
        for group in [0, 1, 9, 0xb] {
            ids.push(u32::from(kind) | (group << 12));
        }
    }
    // Character.AbortSpecialEffect must remove duplicate matches too, while
    // preserving an unlisted type and the skill/link categories C/D.
    ids.insert(1, 0x1a);
    ids.extend([0x55, 0xc01a, 0xd01a, 0xe01a]);
    world.battle.effects.owners.push(EffectOwner {
        identity: EffectActor {
            actor: id(1),
            character: 1,
            instance: 0,
        },
        revision_owner: None,
        revisions: EffectRevisions::default(),
        elements: ids
            .iter()
            .enumerate()
            .map(|(i, &id)| EffectElement {
                serial: i as u64 + 1,
                id,
                value: 0,
                runtime: EffectRuntime::Marker,
                buff_blinked: false,
            })
            .collect(),
    });
    let mut random = EngineRandom::from_seed(5);
    let before = random.clone();
    world.battle_initialize_formation_member(
        &mut BattleFormationRuntime::Random(&mut random),
        id(1),
        true,
    )?;
    assert_eq!(
        random, before,
        "native abort initialization consumes no RNG"
    );
    assert!(
        world
            .battle
            .character(id(1))
            .unwrap()
            .teammate_collision_disabled
    );
    assert!(
        world
            .battle
            .character(id(1))
            .unwrap()
            .action
            .formation_active
    );
    assert!(
        !world
            .battle
            .character(id(1))
            .unwrap()
            .action
            .formation_member,
        "AddMemberEffect has not run yet"
    );
    assert!(
        !world
            .battle
            .character(id(2))
            .unwrap()
            .teammate_collision_disabled
    );
    assert_eq!(
        world
            .battle
            .effects
            .owner(super::super::battle_effects::effect_identity(
                world.battle.character(id(1)).unwrap()
            ))
            .unwrap()
            .elements
            .iter()
            .map(|element| element.id)
            .collect::<Vec<_>>(),
        [0x55, 0xc01a, 0xd01a, 0xe01a]
    );
    assert_eq!(
        world
            .battle
            .progression
            .pending_effects
            .iter()
            .filter_map(|command| match command {
                EffectCommand::BuffFinished { id, .. } => Some(*id),
                _ => None,
            })
            .collect::<Vec<_>>(),
        ids[..33]
    );
    Ok(())
}

struct NoGround;
impl BattleGroundQuery for NoGround {
    fn battle_height(&mut self, _: [f32; 3]) -> io::Result<BattleHeight> {
        panic!("contact fixture does not enable terrain follow")
    }
}
fn contact(world: &World) -> bool {
    let bodies: Vec<_> = [id(1), id(2)]
        .into_iter()
        .map(|actor| {
            let character = world.battle.character(actor).unwrap();
            BattleBody {
                slot: usize::from(actor.index),
                position: character.position,
                radius: 10.0,
                eligible: true,
                team: Some(character.team),
                teammate_collision_disabled: character.teammate_collision_disabled,
            }
        })
        .collect();
    let mut floor = FloorFollow::default();
    floor.landscape_follow = false;
    character_run_battle(
        &mut floor,
        &FloorInput {
            sync_count: 1.0,
            world_position: bodies[0].position,
            differ: [0.0; 3],
            yaw: 0.0,
        },
        bodies[0],
        &bodies,
        false,
        false,
        &[],
        &mut NoGround,
    )
    .unwrap()
    .character_contacts[0]
        .is_some()
}

#[test]
fn positioning_flag_bypasses_only_teammates_and_unconditional_cleanup_restores_contact()
-> io::Result<()> {
    let mut world = world();
    assert!(contact(&world));
    let mut random = EngineRandom::from_seed(5);
    world.battle_initialize_formation_member(
        &mut BattleFormationRuntime::Random(&mut random),
        id(1),
        true,
    )?;
    assert!(
        !contact(&world),
        "AE bit3 suppresses same-team contact before cut-in"
    );
    world.battle.character_mut(id(2)).unwrap().team = 1;
    assert!(contact(&world), "opponents remain collidable");
    world.battle.character_mut(id(2)).unwrap().team = 0xf;
    world.battle.character_mut(id(1)).unwrap().team = 0xf;
    assert!(
        contact(&world),
        "team F never receives the Link pair bypass"
    );
    world.battle.character_mut(id(1)).unwrap().team = 0;
    world.battle.character_mut(id(2)).unwrap().team = 0;
    let checkpoint = world.battle.clone();
    world.battle.tables = None; // cleanup does not need startup source bytes
    world.battle_initialize_formation_member(
        &mut BattleFormationRuntime::Random(&mut random),
        id(1),
        false,
    )?;
    assert!(contact(&world));
    assert!(
        !world
            .battle
            .character(id(1))
            .unwrap()
            .action
            .formation_active
    );
    world.battle = checkpoint;
    assert!(
        !contact(&world),
        "checkpoint restores the actual per-character flag"
    );
    Ok(())
}

#[test]
fn formation_start_does_not_write_the_base_action_noop_virtual() -> io::Result<()> {
    let mut world = world();
    world.battle.plugins.get_mut(&id(1)).unwrap().ids[2] = 0x300;
    let mut random = EngineRandom::from_seed(5);
    world.battle_initialize_formation_member(
        &mut BattleFormationRuntime::Random(&mut random),
        id(1),
        true,
    )?;
    assert!(
        world
            .battle
            .character(id(1))
            .unwrap()
            .teammate_collision_disabled
    );
    assert!(
        !world
            .battle
            .character(id(1))
            .unwrap()
            .action
            .formation_active
    );
    Ok(())
}

struct NoAssets;
impl EventAssets for NoAssets {}

fn make_query_actor(scene: &mut World, number: u32) -> io::Result<ActorId> {
    scene.battle.managers_present = true;
    scene
        .battle_make_character(
            &mut NoAssets,
            None,
            BattleOrder {
                character: number,
                instance: 0,
                stand: 0,
                placement_a: -2,
                placement_b: 0,
                placement_c: 0,
                flags: OrderFlags(0x11),
            },
            None,
        )?
        .ok_or_else(|| io::Error::other("formation query actor creation failed"))
}

#[test]
fn formation_roster_accepts_reinforcement_before_parameter_activation() -> io::Result<()> {
    let mut scene = World::new(GameBuild::Usa, PlaybackPolicy::default());
    // Hunterwolf1534#3.1/53 creates a base shell;1534#7.20/2/3 waits for
    // its entrance animation before activating Standard parameters.
    let actor = make_query_actor(&mut scene, 1023)?;
    assert!(!scene.battle.parameters.contains_key(&actor));
    let actors = scene.battle_formation_actors()?;
    assert_eq!(actors.len(), 1);
    assert_eq!(actors[0].identity.actor, actor);
    assert_eq!((actors[0].skill, actors[0].skill_level), (0, 0));
    assert!(!actors[0].native_order);
    // The native searcher excludes unadmitted characters before eligibility;
    // taking a roster snapshot must not demand Standard-only life storage.
    assert!(
        eligible_members(
            1,
            &actors[0],
            &actors,
            &crate::flags::EventFlags::from_words([0; 256]),
            true
        )?
        .is_none()
    );
    Ok(())
}

#[test]
fn formation_skill_queries_follow_selected_parameter_virtuals() -> io::Result<()> {
    let mut scene = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = make_query_actor(&mut scene, 1)?;
    let mut parameter = world().battle.parameters[&id(1)].clone();
    parameter.persistent_person = None;
    parameter.life[0x58] = 17;
    parameter.life[0x59] = 3;
    scene.battle.parameters.insert(actor, parameter);
    for (plugin, expected) in [(0x400, (0, 0)), (0x402, (0, 0)), (0x401, (17, 3))] {
        scene.battle.plugins.get_mut(&actor).unwrap().ids[3] = plugin;
        let facts = scene.battle_formation_actor(actor)?;
        assert_eq!((facts.skill, facts.skill_level), expected);
    }
    // An enemy's bytes at these offsets are not personal skill fields.
    scene.battle.parameters.get_mut(&actor).unwrap().is_enemy = true;
    let facts = scene.battle_formation_actor(actor)?;
    assert_eq!((facts.skill, facts.skill_level), (0, 0));
    scene.battle.parameters.remove(&actor);
    assert!(scene.battle_formation_actor(actor).is_err());
    Ok(())
}
