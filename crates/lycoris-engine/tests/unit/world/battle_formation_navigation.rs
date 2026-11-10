use super::*;
use crate::{
    combat::{
        assets::BattleSourceTables,
        collision::RuntimeAttack,
        parameters::BattleParameters,
        setup::{BattleOrder, OrderFlags},
    },
    flags::EventFlags,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    world::{NoAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;
use std::sync::Arc;

struct EffectScripts;
impl EventAssets for EffectScripts {
    fn person_act_script(
        &mut self,
        character: u16,
        _: u16,
        member: u8,
        script: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        assert!(matches!(
            (character, member, script),
            (4050, 2, Some(1)) | (4136, 2, Some(4))
        ));
        // Keep a real global interpreter slot, without a model/particle loader
        // in this focused factory test. Original scripts own those separately.
        let mut bytes = b"EVD\x01".to_vec();
        bytes.extend_from_slice(&[0; 12]);
        Ok(Some(bytes.into()))
    }
}

#[test]
fn kamikaze_explosion_selects_damage_attack_instead_of_contact_probe() -> io::Result<()> {
    let items: Arc<[u8]> = vec![0; ITEM_PARAMETER_BYTES].into();
    let mut seed = SessionSeed::blank(GameBuild::Usa, "kamikaze-explosion".into(), items.clone())?;
    let person = seed.ready_mut().unwrap().state.people.get_mut(1).unwrap();
    for at in [0, 4, 12] {
        person.prefix_mut()[at..at + 4].copy_from_slice(&100i32.to_le_bytes());
    }
    let tables = BattleSourceTables {
        item_parameters: items,
        ..Default::default()
    };
    let order = BattleOrder {
        character: 1,
        instance: 0,
        stand: 0,
        placement_a: 0,
        placement_b: 0,
        placement_c: 0,
        flags: OrderFlags(0),
    };
    let parameters = BattleParameters::initialize(order, Some(person), &tables)?;
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: crate::accuracy::AccuracyPolicy::Preview,
            ..Default::default()
        },
    );
    world.battle.managers_present = true;
    world.battle.tables = Some(Arc::new(tables));
    let owner = world
        .battle_make_character(&mut NoAssets, None, order, None)?
        .unwrap();
    world.battle.plugins.get_mut(&owner).unwrap().ids[3] = 0x401;
    world.battle.parameters.insert(owner, parameters);
    // Original APT5 distinguishes a zero-damage contact detector (0) from
    // its damaging explosion (1), selected at USA3C7B5C..6C via Param vt13C.
    let mut contact = RuntimeAttack::native_dummy();
    contact.damage.damage_type = 0;
    contact.damage.power = 0.0;
    let mut damage = RuntimeAttack::native_dummy();
    damage.damage.power = 1.7;
    world
        .battle
        .progression
        .tactics_attacks
        .insert(5, vec![contact.clone(), damage.clone()]);
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let mut assets = EffectScripts;
    let mut create = |world: &mut World, command| {
        BattleNavigationHost {
            base: BattleFormationHost::new_for_actor_with_scripts(
                world,
                &mut assets,
                &mut interpreter,
                owner,
            ),
            move_box: None,
            hit_geometry: None,
        }
        .execute_navigation(command)
    };
    let NavigationReply::Actor(Some(torpedo)) = create(
        &mut world,
        NavigationCommand::TorpedoCreate { actor: owner },
    )?
    else {
        panic!("torpedo absent")
    };
    assert_eq!(world.battle_current_attack(torpedo)?, contact);
    for point in [None, Some([120.0, -30.0, 90.0])] {
        let NavigationReply::Actor(Some(explosion)) = create(
            &mut world,
            NavigationCommand::ExplosionCreate {
                actor: owner,
                point,
            },
        )?
        else {
            panic!("explosion absent")
        };
        assert_eq!(world.battle.plugins[&explosion].attack_parameter, 1);
        assert_eq!(world.battle_current_attack(explosion)?, damage);
        assert_eq!(
            world.battle.character(explosion).unwrap().damage_count_mode,
            0
        );
        assert_eq!(
            world.battle.character(explosion).unwrap().owner,
            Some(owner)
        );
        if let Some(point) = point {
            assert_eq!(
                world
                    .actors
                    .get(explosion)
                    .unwrap()
                    .local_position()
                    .as_array(),
                point
            );
        }
    }
    Ok(())
}

#[test]
fn wave_direction_is_atan2f_of_previous_minus_own_even_when_stacked() {
    // 3CA480..3CA484: no equal-position special case; atan2f(+0, +0) is +0.
    assert_eq!(
        wave_direction([5.0, 1.0, 5.0], [5.0, 9.0, 5.0]).to_bits(),
        0
    );
    assert_eq!(
        wave_direction([4.0, 0.0, 6.0], [1.0, 0.0, 2.0]).to_bits(),
        crate::world::fall_ground::atan2f(3.0, 4.0).to_bits()
    );
}

#[test]
fn wave_distance_to_measures_own_minus_collision_point_with_sqrt_s() {
    // GetDistanceTo 3D3DCC..3D3DE0: XZ only, sqrt.s of 1 + 4 rounded to
    // nearest (ee-division-rounding.md case C).
    assert_eq!(
        wave_distance_to([1.0, 50.0, 2.0], [0.0, -3.0, 0.0]).to_bits(),
        0x400f_1bbd
    );
}
