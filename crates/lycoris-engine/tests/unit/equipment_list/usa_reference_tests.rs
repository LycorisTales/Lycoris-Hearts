use super::*;
use crate::{character_lookup::CharacterIdentity, equipment_display::resolve_equipment_reference};

fn actor(number: u32, packed: u32) -> CharacterIdentity {
    CharacterIdentity { number, packed }
}
fn element(
    category: u8,
    primary: Option<usize>,
    secondary: Option<usize>,
) -> EquipmentElement<usize> {
    let mut element = EquipmentElement {
        category,
        ..Default::default()
    };
    element.models[0].character = primary;
    element.models[1].character = secondary;
    element
}
fn manager(elements: Vec<EquipmentElement<usize>>) -> EquipmentSlots<usize> {
    let mut manager = EquipmentSlots::default();
    manager.character_created(0, 1).unwrap();
    manager.get_mut(0).unwrap().elements = elements;
    manager
}

#[test]
fn borrowed_list_refuses_reentry_then_returns_or_releases() -> io::Result<()> {
    let actors = [actor(1, 7)];
    let mut slots = manager(vec![element(1, Some(4), None)]);
    let before = slots.clone();
    let list = slots.take(0)?.unwrap();
    assert!(slots.take(0).is_err());
    assert!(slots.find_for_display(&actors, 1, 7, Ok).is_err());
    assert!(slots.equipped_character(&actors, (1, 7), 1, 0, Ok).is_err());
    assert!(slots.character_created(0, 1).is_err());
    assert!(
        slots.clone().require_available(0).is_err(),
        "snapshot retains borrow qualification"
    );
    assert!(!slots.is_pristine());
    slots.put(0, list);
    assert_eq!(slots, before, "unwind returns the exact owned list");
    assert_eq!(
        slots.equipped_character(&actors, (1, 7), 1, 0, Ok)?,
        Some(&4)
    );
    let _released = slots.take(0)?.unwrap();
    slots.finish_release(0);
    assert!(
        slots.take(0)?.is_none(),
        "genuine absence is not a borrow error"
    );
    assert!(slots.is_pristine());
    Ok(())
}

#[test]
fn manager_order_ordinal_and_primary_null_are_preserved() -> io::Result<()> {
    let actors = [actor(1, 7), actor(3001, 0), actor(3002, 0)];
    let manager = manager(vec![
        element(3, Some(1), None),
        element(1, None, Some(1)),
        element(1, Some(2), None),
    ]);
    assert_eq!(manager.equipped_character(&actors, (1, 7), 1, 0, Ok)?, None);
    assert_eq!(
        manager.equipped_character(&actors, (1, 7), 1, 1, Ok)?,
        Some(&2)
    );
    assert_eq!(manager.equipped_character(&actors, (1, 7), 1, 2, Ok)?, None);
    assert_eq!(
        manager.equipped_character(&actors, (1, 7), u32::MAX, 0, Ok)?,
        None
    );
    assert_eq!(manager.equipped_character(&actors, (1, 8), 1, 0, Ok)?, None);
    Ok(())
}

#[test]
fn abstraction_prefers_manager_primary_over_earlier_fallback_actor() -> io::Result<()> {
    let actors = [
        actor(1, 7),
        actor(3001, 0x1070_0102),
        actor(3099, 0xdead_be09),
    ];
    let manager = manager(vec![element(1, Some(2), None)]);
    assert_eq!(
        resolve_equipment_reference(9950, (1, 7), &actors, Some(&manager), Ok, |handle| Ok(
            actors[*handle]
        ))?,
        (3099, 9)
    );
    Ok(())
}

#[test]
fn abstraction_null_primary_falls_back_without_skipping_to_next_element() -> io::Result<()> {
    let actors = [actor(1, 7), actor(3001, 0x1070_0102), actor(3099, 9)];
    let manager = manager(vec![element(1, None, Some(2)), element(1, Some(2), None)]);
    assert_eq!(
        resolve_equipment_reference(9950, (1, 7), &actors, Some(&manager), Ok, |_| panic!(
            "null primary must fall back"
        ))?,
        (3001, 2)
    );
    Ok(())
}

#[test]
fn abstraction_9951_uses_fallback_mask_slot_order_and_script_variant() -> io::Result<()> {
    let actors = [
        actor(1, 7),
        actor(3000, 0x2060_0101),
        actor(0, 0x2070_0100),
        actor(3001, 0xa070_01c8),
        actor(3002, 0x2070_0102),
    ];
    let manager = manager(vec![element(2, Some(1), None), element(255, Some(4), None)]);
    assert_eq!(
        resolve_equipment_reference(9951, (1, 7), &actors, Some(&manager), Ok, |_| panic!(
            "FFFFFFFF cannot equal an unsigned byte"
        ))?,
        (3001, 200)
    );
    assert_eq!(
        resolve_equipment_reference::<usize>(9951, (1, 7), &actors, None, Ok, |_| unreachable!())?,
        (3001, 200)
    );
    assert_eq!(
        resolve_equipment_reference::<usize>(9952, (1, 7), &actors, None, Ok, |_| unreachable!())?,
        (0, 0)
    );
    Ok(())
}

#[test]
fn abstraction_rejects_invalid_reference_and_stale_primary() {
    let actors = [actor(1, 7), actor(3001, 0x1070_0102)];
    let manager = manager(vec![element(1, Some(9), None)]);
    assert!(
        resolve_equipment_reference(9950, (1, 7), &actors, Some(&manager), Ok, |_| Err(
            io::Error::other("stale equipment actor handle")
        ))
        .is_err()
    );
    assert!(
        resolve_equipment_reference::<usize>(9949, (1, 7), &actors, None, Ok, |_| unreachable!())
            .is_err()
    );
}
