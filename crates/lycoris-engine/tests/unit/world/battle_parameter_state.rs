use super::*;
use crate::{
    combat::{action::AttackProperties, assets::BattleSourceTables, setup::OrderFlags},
    personal::PersonalData,
};
use lycoris_core::GameBuild;
use std::sync::Arc;

fn fixture() -> World {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.managers_present = true;
    world.battle.tables = Some(Arc::new(BattleSourceTables {
        item_parameters: Arc::from(vec![0; 28]),
        ..BattleSourceTables::default()
    }));
    world
}

fn standard(world: &mut World, number: u32, hp: i32) -> io::Result<ActorId> {
    standard_with_flags(world, number, hp, OrderFlags(0))
}

fn standard_with_flags(
    world: &mut World,
    number: u32,
    hp: i32,
    flags: OrderFlags,
) -> io::Result<ActorId> {
    let order = BattleOrder {
        character: number,
        instance: 0,
        stand: 0,
        placement_a: 0,
        placement_b: 0,
        placement_c: 0,
        flags,
    };
    let id = world
        .battle_make_character(&mut NoAssets, None, order, None)?
        .ok_or_else(|| io::Error::other("fixture battle shell absent"))?;
    let mut person = PersonalData::cleared();
    for (offset, value) in [(0, hp), (4, 100), (12, 9999)] {
        person.prefix_mut()[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    for offset in [0x14, 0x18, 0x1c, 0x20] {
        person.prefix_mut()[offset..offset + 2].copy_from_slice(&25i16.to_le_bytes());
    }
    person.prefix_mut()[0x24] = 50;
    person.prefix_mut()[0x25] = 1;
    let parameters =
        BattleParameters::initialize(order, Some(&person), world.battle.tables.as_ref().unwrap())?;
    let character = world.battle.character_mut(id).unwrap();
    character.hp = parameters.hp();
    character.hp_max = parameters.hp_max();
    character.hp_writable = true;
    character.damage_stats = parameters.damage_stats();
    character.volty.set(i32::from(parameters.volty()));
    character.owned_volty = character.volty;
    character.volty_enabled = true;
    world.battle.parameters.insert(id, parameters);
    let plugin = world.battle.plugins.get_mut(&id).unwrap();
    plugin.ids[3] = 0x401;
    plugin.cached_ids[3].push(0x401);
    plugin.parameter_status = 4;
    Ok(id)
}

#[test]
fn inactive_shot_keeps_the_creators_restored_status_until_its_last_reference_releases()
-> io::Result<()> {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};

    let mut world = fixture();
    let shot = standard(&mut world, 1, 89)?;
    let owner = standard_with_flags(&mut world, 2, 37, OrderFlags(1 << 26))?;
    assert_eq!(world.battle.character(owner).unwrap().hp, 100);
    world
        .battle
        .character_mut(owner)
        .unwrap()
        .revisions
        .critical_bonus = 77;
    world.battle.character_mut(shot).unwrap().owner = Some(owner);
    world.battle_activate_plugin(&mut NoAssets, None, shot, 0x402, 0)?;
    world.battle_activate_plugin(&mut NoAssets, None, shot, 0x400, 0)?;
    world.battle.character_mut(owner).unwrap().hp = 4;
    world.battle.character_mut(owner).unwrap().owned_volty.value = 70;
    world.battle_activate_plugin(&mut NoAssets, None, owner, 0x400, 0)?;

    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "retired-status-fixture".into(),
        Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    for id in [shot, owner] {
        let person = seed
            .ready_mut()
            .unwrap()
            .state
            .people
            .get_mut(world.battle.character(id).unwrap().order.character)
            .unwrap();
        person
            .prefix_mut()
            .copy_from_slice(&world.battle_status_parameters(id).unwrap().life[..0x84]);
    }
    world.install_session_seed(seed.ready_mut().unwrap().clone());
    let mut random = EngineRandom::from_seed(9);
    let before = random.clone();
    world.battle_delete_character_with_random(
        &mut NoAssets,
        None,
        owner,
        true,
        Some(&mut random),
    )?;

    assert_eq!(random, before);
    assert!(world.battle.character(owner).is_none());
    assert!(!world.battle.plugins.contains_key(&owner));
    assert_eq!(world.battle_status_parameters(owner).unwrap().hp(), 37);
    assert_eq!(
        world.battle_status_revisions(owner).unwrap().critical_bonus,
        77
    );
    assert_eq!(
        world.battle.progression.retired_volty[&owner].gauge.value,
        50
    );
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(2)
            .unwrap()
            .prefix()[..4],
        37i32.to_le_bytes()
    );

    world.battle_sync_shared_volty()?;
    assert!(world.battle.progression.retired_status.contains_key(&owner));
    world
        .battle_status_parameters_mut(owner)
        .unwrap()
        .status2
        .attack = 123;
    world.battle_activate_plugin(&mut NoAssets, None, shot, 0x402, 0)?;
    world.battle_sync_parameter_aliases()?;
    let character = world.battle.character(shot).unwrap();
    assert_eq!(
        (
            character.hp,
            character.hp_max,
            character.damage_stats.attack
        ),
        (1, 1, 123)
    );
    assert_eq!(character.revisions.critical_bonus, 77);
    assert_eq!(character.status_reference, Some(owner));
    assert_eq!(world.battle.plugins[&shot].parameter_alias, Some(owner));
    assert_eq!(world.battle_status_parameters(shot).unwrap().hp(), 89);

    world.battle_delete_character_with_random(
        &mut NoAssets,
        None,
        shot,
        true,
        Some(&mut random),
    )?;
    world.battle_sync_shared_volty()?;
    assert!(world.battle.progression.retired_status.is_empty());
    assert!(world.battle.progression.retired_volty.is_empty());
    Ok(())
}

#[test]
fn reactivation_reads_updated_status_and_restores_only_the_selected_parameter_receiver()
-> io::Result<()> {
    let mut world = fixture();
    let actor = standard(&mut world, 1, 89)?;
    let authored = AttackProperties {
        class: 10,
        target_filter: 2,
        script: 7,
    };
    let plugin = world.battle.plugins.get_mut(&actor).unwrap();
    plugin.catalog.motions.insert(26);
    plugin.catalog.attacks.insert(26, authored);
    world
        .battle
        .progression
        .tactics_acceptance
        .insert(actor, (true, Some(3)));
    world.battle.character_mut(actor).unwrap().attack_hit_times = 5;
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .action
        .untargetable = true;

    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x400, 0)?;
    assert_eq!(
        (
            world.battle.character(actor).unwrap().hp,
            world.battle.character(actor).unwrap().attack_hit_times
        ),
        (1, 0)
    );
    assert!(
        !world
            .battle
            .progression
            .tactics_acceptance
            .contains_key(&actor)
    );
    assert!(world.battle.plugins[&actor].catalog.motions.contains(&26));
    assert!(!world.battle.character(actor).unwrap().action.untargetable);
    assert!(!world.battle.character(actor).unwrap().targetable());
    assert_eq!(
        world.battle.plugins[&actor].catalog.attacks[&26],
        RuntimeAttack::native_dummy().properties()
    );

    let parameters = world.battle_status_parameters_mut(actor).unwrap();
    parameters.life[..4].copy_from_slice(&75i32.to_le_bytes());
    parameters.life[4..8].copy_from_slice(&140i32.to_le_bytes());
    parameters.status2.attack = 121;
    world.battle_selected_parameter_damage_count(actor, 0x401, 7)?;
    assert_eq!(world.battle.character(actor).unwrap().damage_count_mode, 0);

    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x401, 0)?;
    let character = world.battle.character(actor).unwrap();
    assert!(character.action.untargetable);
    assert!(!character.targetable());
    assert_eq!(
        (
            character.hp,
            character.hp_max,
            character.damage_stats.attack
        ),
        (75, 140, 121)
    );
    assert_eq!(
        (character.attack_hit_times, character.damage_count_mode),
        (5, 7)
    );
    assert_eq!(world.battle.plugins[&actor].catalog.attacks[&26], authored);
    assert_eq!(
        world.battle.progression.tactics_acceptance[&actor],
        (true, Some(3))
    );
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x301, 0)?;
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x300, 0)?;
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x301, 0)?;
    assert!(world.battle.character(actor).unwrap().action.untargetable);
    Ok(())
}

#[test]
fn cached_shot_refreshes_its_captured_status_without_replacing_the_actors_own_status()
-> io::Result<()> {
    let mut world = fixture();
    let actor = standard(&mut world, 1, 89)?;
    let owner = standard(&mut world, 2, 50)?;
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .revisions
        .critical_bonus = 17;
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x400, 0)?;

    let mut shot = world.battle.parameters[&owner].clone();
    shot.persistent_person = None;
    world.battle.parameters.insert(actor, shot);
    let plugin = world.battle.plugins.get_mut(&actor).unwrap();
    plugin.ids[3] = 0x402;
    plugin.cached_ids[3].push(0x402);
    plugin.parameter_alias = Some(owner);
    plugin.leader_status_owner = Some(owner);
    let character = world.battle.character_mut(actor).unwrap();
    character.hp = 50;
    character.hp_max = 100;
    character.damage_count_mode = 2;
    character.revisions.critical_bonus = 31;
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x400, 0)?;

    assert_eq!(
        world.battle.plugins[&actor].retained_parameters[&0x402].status_reference_owners(),
        [Some(owner), Some(owner)]
    );
    let owner_parameters = world.battle_status_parameters_mut(owner).unwrap();
    owner_parameters.life[..4].copy_from_slice(&7i32.to_le_bytes());
    owner_parameters.life[4..8].copy_from_slice(&180i32.to_le_bytes());
    owner_parameters.status2.attack = 88;
    world
        .battle
        .character_mut(owner)
        .unwrap()
        .revisions
        .critical_bonus = 77;
    world.battle_selected_parameter_damage_count(actor, 0x402, 9)?;
    world.battle_selected_parameter_damage_count(actor, 0x401, 6)?;

    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x402, 0)?;
    let character = world.battle.character(actor).unwrap();
    assert_eq!(
        (
            character.hp,
            character.hp_max,
            character.damage_stats.attack
        ),
        (1, 1, 88)
    );
    assert_eq!(
        (
            character.damage_count_mode,
            character.revisions.critical_bonus
        ),
        (9, 77)
    );
    assert_eq!(world.battle.parameters[&actor].persistent_person, None);
    assert_eq!(world.battle_status_parameters(actor).unwrap().hp(), 89);
    assert_eq!(world.battle_own_status_owner(actor)?, owner);

    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x401, 0)?;
    let character = world.battle.character(actor).unwrap();
    assert_eq!(
        (
            character.hp,
            character.hp_max,
            character.revisions.critical_bonus
        ),
        (89, 100, 17)
    );
    assert_eq!(character.damage_count_mode, 6);
    assert_eq!(character.status_reference, None);
    assert_eq!(world.battle.parameters[&actor].persistent_person, Some(1));
    Ok(())
}

#[test]
fn base_parameter_hit_uses_constant_getters_then_restores_retained_standard_stats() -> io::Result<()>
{
    use crate::combat::collision::{HitFacts, HitRequest, NoHitEffects, resolve_hit};

    let mut world = fixture();
    let attacker = standard(&mut world, 1, 89)?;
    let victim = standard_with_flags(&mut world, 2, 37, OrderFlags(1))?;
    let retained_stats = world.battle.character(victim).unwrap().damage_stats;
    world.battle_activate_plugin(&mut NoAssets, None, victim, 0x400, 0)?;
    assert_eq!(world.battle.plugins[&victim].ids[3], 0x400);
    assert_eq!(
        world.battle.character(victim).unwrap().damage_stats.defence,
        1
    );

    let mut attack = RuntimeAttack::native_dummy();
    attack.damage.damage_type = 4;
    attack.damage.power = 7.0;
    attack.damage.flags = 8;
    let request = HitRequest {
        attacker,
        victim,
        attack,
        point: [0.0; 3],
        volty_index: None,
        equipment_effects: Vec::new(),
    };
    // DoDamage computes victim Volty even when its Param400 AddVolty is
    // empty. A zero-filled portable getter view used to divide by zero here.
    let outcome = resolve_hit(
        &mut world.battle.characters,
        &request,
        HitFacts::default(),
        &mut EngineRandom::from_seed(19),
        &mut NoHitEffects,
    )?;
    assert_eq!(outcome.damage, 7);
    let character = world.battle.character(victim).unwrap();
    assert_eq!(character.hp, 1);
    assert_eq!(character.volty.value, 0);
    assert!(!character.hp_writable);
    assert!(!character.volty_enabled);

    world.battle_activate_plugin(&mut NoAssets, None, victim, 0x401, 0)?;
    let character = world.battle.character(victim).unwrap();
    assert_eq!(character.hp, 37);
    assert_eq!(character.damage_stats, retained_stats);
    assert!(character.hp_writable);
    assert!(character.volty_enabled);
    Ok(())
}
