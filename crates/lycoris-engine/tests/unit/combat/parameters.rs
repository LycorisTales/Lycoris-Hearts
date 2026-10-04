use super::*;
use crate::combat::setup::OrderFlags;
use crate::inventory::ItemInfo;
use std::sync::Arc;

fn fixture() -> (BattleSourceTables, PersonalData, BattleOrder) {
    let mut person = PersonalData::cleared();
    let bytes = person.prefix_mut();
    bytes[4..8].copy_from_slice(&100i32.to_le_bytes());
    bytes[0x0c..0x10].copy_from_slice(&9999i32.to_le_bytes());
    for (at, stat) in [0x14, 0x18, 0x1c, 0x20]
        .into_iter()
        .zip([25i16, 30, 15, 35])
    {
        bytes[at..at + 2].copy_from_slice(&stat.to_le_bytes());
    }
    bytes[0x24] = 80;
    bytes[0x25] = 1;
    bytes[0x54] = 10;
    person.inventory.first[0] = ItemInfo([1, 0, 1, 1]);
    person.inventory.first[1] = ItemInfo([2, 0, 1, 1]);
    let mut items = vec![0; 28 * 3];
    items[28 + 0x14] = 0x10;
    items[28 + 0x18..28 + 0x1c].copy_from_slice(&(8u32 << 11).to_le_bytes());
    items[56 + 0x14] = 0x20;
    items[56 + 0x1a..56 + 0x1c].copy_from_slice(&(5u16 << 7).to_le_bytes());
    let sources = BattleSourceTables {
        item_parameters: Arc::from(items),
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
    (sources, person, order)
}

#[test]
fn initializes_live_person_with_equipment_and_clears_carried_knockout() -> io::Result<()> {
    let (source, person, order) = fixture();
    let parameters = BattleParameters::initialize(order, Some(&person), &source)?;
    assert_eq!(parameters.persistent_person, Some(1));
    assert_eq!(
        (parameters.hp(), parameters.hp_max(), parameters.ailment()),
        (1, 100, 0)
    );
    assert_eq!(
        parameters.status2,
        Status2 {
            attack: 33,
            defence: 49,
            queer_resist: 2,
            dexterous: 2,
            luck: 4
        }
    );
    assert_eq!(parameters.equipment, [Some(1), Some(2), None, None]);
    assert_eq!(
        word(person.prefix(), 0),
        0,
        "initialization publishes only when its owner commits"
    );
    Ok(())
}

#[test]
fn equipment_changed_reuses_item_decode_without_reinitializing_life_or_fresh_restore()
-> io::Result<()> {
    let (mut sources, mut person, mut order) = fixture();
    person.prefix_mut()[..4].copy_from_slice(&37i32.to_le_bytes());
    person.prefix_mut()[0x54] = 3;
    order.flags = OrderFlags((1 << 26) | 1);
    let mut parameters = BattleParameters::initialize(order, Some(&person), &sources)?;
    let life = parameters.life.clone();
    let fresh = parameters.fresh_state;
    let source = Arc::make_mut(&mut sources.item_parameters);
    source[28 + 0x18..28 + 0x1c]
        .copy_from_slice(&(77u32 << 11 | 4 | 3 << 7 | 2 << 19).to_le_bytes());
    let items = ItemParameters::parse(source, 1024)?;
    parameters.refresh_equipment(Some(&person), &items, true)?;
    assert_eq!(parameters.life, life);
    assert_eq!(parameters.fresh_state, fresh);
    assert_eq!(parameters.equipment_stats.weapon_attack, 77);
    assert_eq!(parameters.status2.attack, 102);
    assert_eq!(parameters.status2.defence, 0);
    assert_eq!(parameters.attack_element, 4);
    assert_eq!(parameters.weapon_class, 3);
    assert_eq!(parameters.weapon_reach, 20.0);
    parameters.finish(Some(&mut person));
    assert_eq!(word(person.prefix(), 0), 37);
    assert_eq!((person.prefix()[0x24], person.prefix()[0x54]), (80, 3));
    Ok(())
}

#[test]
fn equipment_changed_admits_every_item_before_mutating_cached_status() -> io::Result<()> {
    let (sources, mut person, order) = fixture();
    let mut parameters = BattleParameters::initialize(order, Some(&person), &sources)?;
    let before = parameters.clone();
    person.inventory.first[1] = ItemInfo([255, 3, 1, 1]);
    let items = ItemParameters::parse(&sources.item_parameters, 1024)?;
    assert!(
        parameters
            .refresh_equipment(Some(&person), &items, false)
            .is_err()
    );
    assert_eq!(parameters, before);
    Ok(())
}

#[test]
fn private_instances_do_not_write_back_and_live_writes_preserve_other_changes() -> io::Result<()> {
    let (source, mut person, mut order) = fixture();
    order.instance = 1;
    let mut private = BattleParameters::initialize(order, Some(&person), &source)?;
    private.publish(Some(&mut person), 50, 20, 2);
    assert_eq!(word(person.prefix(), 0), 0);
    order.instance = 0;
    let mut live = BattleParameters::initialize(order, Some(&person), &source)?;
    person.set_money(456);
    live.publish(Some(&mut person), 50, 20, 2);
    assert_eq!(word(person.prefix(), 0), 50);
    assert_eq!(person.money(), 456);
    assert_eq!((person.prefix()[0x24], person.prefix()[0x54]), (20, 2));
    Ok(())
}

#[test]
fn fresh_opponent_temporary_parameters_restore_after_combat() -> io::Result<()> {
    let (source, mut person, mut order) = fixture();
    person.prefix_mut()[..4].copy_from_slice(&37i32.to_le_bytes());
    person.prefix_mut()[0x54] = 3;
    person.prefix_mut()[0x7a..0x7c].copy_from_slice(&(-25i16).to_le_bytes());
    order.flags = OrderFlags((1 << 26) | 1);
    let mut parameters = BattleParameters::initialize(order, Some(&person), &source)?;
    assert_eq!(
        (parameters.hp(), parameters.volty(), parameters.ailment()),
        (100, 50, 0)
    );
    parameters.publish(Some(&mut person), 0, 0, 10);
    person.prefix_mut()[0x7a..0x7c].copy_from_slice(&77i16.to_le_bytes());
    assert_eq!(
        parameters.finish(Some(&mut person)),
        Some(RestoredEmotion { value: 231 })
    );
    assert_eq!(
        (
            word(person.prefix(), 0),
            person.prefix()[0x24],
            person.prefix()[0x54]
        ),
        (37, 80, 3)
    );
    assert_eq!(
        i16::from_le_bytes([person.prefix()[0x7a], person.prefix()[0x7b]]),
        231,
        "USA Push/Pop preserves only the unsigned low byte of emotion"
    );
    Ok(())
}

#[test]
fn fresh_private_instance_returns_field_emotion_without_publishing_its_life_copy() -> io::Result<()>
{
    let (source, mut person, mut order) = fixture();
    person.prefix_mut()[..4].copy_from_slice(&37i32.to_le_bytes());
    person.prefix_mut()[0x54] = 3;
    person.prefix_mut()[0x7a..0x7c].copy_from_slice(&(-25i16).to_le_bytes());
    order.instance = 1;
    order.flags = OrderFlags((1 << 26) | 1);
    let mut parameters = BattleParameters::initialize(order, Some(&person), &source)?;
    parameters.publish(None, 0, 0, 10);
    assert_eq!(
        parameters.finish(None),
        Some(RestoredEmotion { value: 231 })
    );
    assert_eq!(
        (parameters.hp(), parameters.volty(), parameters.ailment()),
        (37, 80, 3)
    );
    assert_eq!(
        (
            word(person.prefix(), 0),
            person.prefix()[0x24],
            person.prefix()[0x54]
        ),
        (37, 80, 3)
    );
    assert_eq!(
        parameters.finish(None),
        None,
        "PopParams restores a snapshot only once"
    );
    Ok(())
}

#[test]
fn usa_status74_and_raw_life54_diverge_across_publish_clone_and_reinitialize() -> io::Result<()> {
    let (sources, mut person, order) = fixture();
    person.prefix_mut()[0x54] = 8;
    let mut parameters = BattleParameters::initialize(order, Some(&person), &sources)?;
    assert_eq!(parameters.ailment(), 8);

    // USA2E9FFC writes the shared PersonalData byte through a NULL first-owner
    // callback. The live pointer mirror changes raw life only, not status+74.
    person.prefix_mut()[0x54] = 0;
    parameters.life[0x54] = 0;
    let mut restored = parameters.clone();
    for _ in 0..3 {
        parameters.publish(Some(&mut person), 1, 80, 8);
        restored.publish(None, 1, 80, 8);
    }
    assert_eq!(parameters, restored);
    assert_eq!(
        (
            parameters.ailment(),
            parameters.life[0x54],
            person.prefix()[0x54]
        ),
        (8, 0, 0)
    );

    let reentered = BattleParameters::initialize(order, Some(&person), &sources)?;
    assert_eq!(
        reentered.ailment(),
        0,
        "new status seeds its cache from current raw life"
    );
    let mut retained_digest = Vec::new();
    let mut new_digest = Vec::new();
    parameters.fold_digest(&mut |word| retained_digest.push(word));
    reentered.fold_digest(&mut |word| new_digest.push(word));
    assert_ne!(
        retained_digest, new_digest,
        "cached status+74 is retained future state"
    );

    // USA3AD984/3AD998 writes both bytes even for q8 -> q8.
    parameters.set_ailment_only(Some(&mut person), 8);
    assert_eq!(
        (
            parameters.ailment(),
            parameters.life[0x54],
            person.prefix()[0x54]
        ),
        (8, 8, 8)
    );
    Ok(())
}

#[test]
fn usa_popparams_explicitly_restores_raw_q_when_cached_q_already_matches() -> io::Result<()> {
    let (sources, mut person, mut order) = fixture();
    person.prefix_mut()[..4].copy_from_slice(&37i32.to_le_bytes());
    person.prefix_mut()[0x54] = 3;
    order.flags = OrderFlags((1 << 26) | 1);
    let mut parameters = BattleParameters::initialize(order, Some(&person), &sources)?;
    parameters.set_ailment_only(Some(&mut person), 3);
    parameters.life[0x54] = 0;
    person.prefix_mut()[0x54] = 0;
    assert_eq!(parameters.ailment(), 3);
    parameters.finish(Some(&mut person));
    assert_eq!(
        (
            parameters.ailment(),
            parameters.life[0x54],
            person.prefix()[0x54]
        ),
        (3, 3, 3)
    );
    Ok(())
}
