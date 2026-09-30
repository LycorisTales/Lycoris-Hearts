use lycoris_engine::{defaults::ScriptDefaults, equipment::command_1a};
use lycoris_formats::evd::Instruction;

#[test]
fn synthetic_record_unequip_preserves_other_personal_state() -> std::io::Result<()> {
    use crate::common::equipment;
    use lycoris_engine::{
        equipment::{InventoryEquipmentUpdate, update_personal_equipment},
        personal::{PersonalData, PersonalStore},
    };

    let source = equipment::person().to_bytes();
    let table = equipment::parameters()?;
    let parameter = table.record(2)?;
    assert!(parameter.equippable());
    assert_eq!(parameter.kind(), 1);
    assert_eq!(parameter.modeling_value(), 3107);
    let mut people = PersonalStore::cleared()?;
    *people
        .get_mut(3)
        .ok_or_else(|| std::io::Error::other("person absent"))? =
        PersonalData::from_bytes(&source)?;
    update_personal_equipment(
        &mut people,
        &table,
        InventoryEquipmentUpdate {
            character: 3,
            item: 2,
            flags: 0,
            effects_available: false,
        },
        |_| Err(std::io::Error::other("unexpected effect")),
        || Err(std::io::Error::other("unexpected zero-item gate")),
    )?;
    let mut expected = source;
    expected[0xac + 3] &= !1;
    assert_eq!(
        people
            .get(3)
            .ok_or_else(|| std::io::Error::other("person absent"))?
            .to_bytes(),
        expected
    );
    Ok(())
}

#[test]
fn personal_equipment_reflects_absent_and_rejected_armor() -> std::io::Result<()> {
    use lycoris_engine::{
        equipment::{InventoryEquipmentUpdate, update_personal_equipment},
        inventory::ItemInfo,
        personal::PersonalStore,
    };
    use lycoris_formats::item_parameters::ItemParameters;
    let mut bytes = [0u8; 84];
    bytes[28] = 7;
    bytes[48] = 0x20; // armor, deliberately not equippable
    bytes[56] = 9;
    bytes[76] = 0x20;
    bytes[78] = 8;
    let table = ItemParameters::parse(&bytes, 3)?;
    let mut people = PersonalStore::cleared()?;
    let request = |item| InventoryEquipmentUpdate {
        character: 3,
        item,
        flags: 1,
        effects_available: false,
    };
    update_personal_equipment(
        &mut people,
        &table,
        request(1),
        |_| unreachable!(),
        || unreachable!(),
    )?;
    let person = people
        .get_mut(3)
        .ok_or_else(|| std::io::Error::other("missing fixture person"))?;
    assert_eq!(person.armor_model(), 7); // missing item still reflects
    person.inventory.first[0] = ItemInfo([1, 0, 0xab, 0x80]);
    person.set_armor_model(2);
    update_personal_equipment(
        &mut people,
        &table,
        request(1),
        |_| unreachable!(),
        || unreachable!(),
    )?;
    let person = people
        .get_mut(3)
        .ok_or_else(|| std::io::Error::other("missing fixture person"))?;
    assert_eq!(person.armor_model(), 7); // native -2 still reflects
    assert_eq!(person.inventory.first[0].0[3], 0x80);
    person.inventory.first[1] = ItemInfo([2, 0, 0xcd, 0x80]);
    update_personal_equipment(
        &mut people,
        &table,
        request(2),
        |_| unreachable!(),
        || unreachable!(),
    )?;
    let person = people
        .get(3)
        .ok_or_else(|| std::io::Error::other("missing fixture person"))?;
    assert_eq!(person.armor_model(), 9);
    assert_eq!(person.inventory.first[1].0[3], 0x81);
    Ok(())
}

#[test]
fn armor_reflection_keeps_zero_item_index_and_truncates_after_nonzero_gate() -> std::io::Result<()>
{
    use lycoris_engine::equipment::reflect_armor_model;
    use lycoris_formats::item_parameters::ItemParameters;
    let mut bytes = [0u8; 84];
    bytes[1] = 1; // full value256, byte store0
    bytes[0x14] = 0x20;
    bytes[28] = 7;
    bytes[28 + 0x14] = 0x10; // weapon: leave model untouched
    bytes[56 + 0x14] = 0x20; // zero armor: leave untouched
    let table = ItemParameters::parse(&bytes, 3)?;
    let mut written = None;
    reflect_armor_model(
        Some(&table),
        0,
        || Ok(true),
        |value| {
            written = Some(value);
            Ok(())
        },
    )?;
    assert_eq!(written, Some(0));
    reflect_armor_model(Some(&table), 0, || Ok(false), |_| unreachable!())?;
    reflect_armor_model(Some(&table), 1, || unreachable!(), |_| unreachable!())?;
    reflect_armor_model(Some(&table), 2, || unreachable!(), |_| unreachable!())?;
    reflect_armor_model(None, 0, || unreachable!(), |_| unreachable!())?;
    assert!(
        reflect_armor_model(
            Some(&table),
            0,
            || Ok(true),
            |_| Err(std::io::Error::other("owner failed"))
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn equipment_replacement_orders_effects_and_preserves_other_flags() -> std::io::Result<()> {
    use lycoris_engine::{
        equipment::{EquipmentEffect, set_equipped_index},
        inventory::{ItemInfo, PersonalInventory},
    };
    use lycoris_formats::item_parameters::ItemParameters;
    let mut raw = [0u8; 112];
    for id in 1..4 {
        raw[id * 28 + 0x14] = if id == 3 { 0x20 } else { 0x10 };
        raw[id * 28 + 0x16] = 8;
        raw[id * 28 + 6] = id as u8;
    }
    let table = ItemParameters::parse(&raw, 4)?;
    let mut inventory = PersonalInventory {
        first: [ItemInfo([0; 4]); 10],
        second: [ItemInfo([0; 4]); 100],
    };
    inventory.first[..3].copy_from_slice(&[
        ItemInfo([1, 0, 0xaa, 0x81]),
        ItemInfo([2, 0, 0xbb, 0x80]),
        ItemInfo([3, 0, 0xcc, 0x81]),
    ]);
    let mut events = Vec::new();
    assert_eq!(
        set_equipped_index(Some(&mut inventory), &table, 3, 1, 0x101, true, |event| {
            events.push(event);
            Ok(())
        })?,
        0
    );
    assert_eq!(
        events,
        [
            EquipmentEffect::Abort {
                id: 1,
                character: 3,
                parameter: 0
            },
            EquipmentEffect::Execute {
                id: 2,
                character: 3,
                parameter: 0
            }
        ]
    );
    assert_eq!(
        inventory.first[..3]
            .iter()
            .map(|item| item.0[3])
            .collect::<Vec<_>>(),
        [0x80, 0x81, 0x81]
    );
    events.clear();
    set_equipped_index(Some(&mut inventory), &table, 3, 1, 0x100, true, |event| {
        events.push(event);
        Ok(())
    })?;
    assert_eq!(
        events,
        [
            EquipmentEffect::Abort {
                id: 2,
                character: 3,
                parameter: 0
            },
            EquipmentEffect::Execute {
                id: 2,
                character: 3,
                parameter: 0
            }
        ]
    );
    assert_eq!(inventory.first[1].0[3], 0x80);
    set_equipped_index(
        Some(&mut inventory),
        &table,
        3,
        1,
        2,
        true,
        |_| unreachable!(),
    )?;
    assert_eq!(inventory.first[1].0[3], 0x81);
    assert!(
        set_equipped_index(Some(&mut inventory), &table, 3, 0, 0x101, true, |_| Err(
            std::io::Error::other("effect failed")
        ))
        .is_err()
    );
    assert_eq!(inventory.first[1].0[3], 0x80); // preceding clear remains
    assert_eq!(inventory.first[0].0[3], 0x80); // target was not set after error
    assert_eq!(
        set_equipped_index(None, &table, 3, 0, 0, false, |_| unreachable!())?,
        -3
    );
    assert_eq!(
        set_equipped_index(
            Some(&mut inventory),
            &table,
            3,
            99,
            0,
            false,
            |_| unreachable!()
        )?,
        -1
    );
    Ok(())
}

#[test]
fn equipment_request_retains_defaults_and_independent_controls() -> std::io::Result<()> {
    let defaults = ScriptDefaults {
        status: 0,
        character: 304,
        variant: 1000,
        object_name: [0; 16],
    };
    let bytes = 0xabcd00d2u32.to_le_bytes();
    let request = command_1a(
        &Instruction {
            offset: 12,
            header: 0x0082011a,
            operands: &bytes,
        },
        &defaults,
    )?;
    assert_eq!(
        (request.character, request.variant, request.item),
        (304, 1000, 210)
    );
    assert!(request.update_inventory_equipment);
    assert_eq!(
        (
            request.equipment_flags,
            request.display_type,
            request.display_operation
        ),
        (0xcd, 0xab, 2)
    );
    let bytes: Vec<_> = [0xff070131u32, 0x12345678]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let mut command = Instruction {
        offset: 12,
        header: 0x0041021a,
        operands: &bytes,
    };
    let request = command_1a(&command, &defaults)?;
    assert_eq!(
        (request.character, request.variant, request.item),
        (305, 7, 0x5678)
    );
    assert!(!request.update_inventory_equipment);
    assert_eq!(request.display_operation, 1);
    command.operands = &bytes[..7];
    assert!(command_1a(&command, &defaults).is_err());
    Ok(())
}
#[test]
fn resolved_command_routes_native_gates_and_stops_on_owner_error() -> std::io::Result<()> {
    use lycoris_engine::equipment::{EquipmentCommandOwner, EquipmentRequest, execute_resolved};
    #[derive(Default)]
    struct Owner {
        available: bool,
        fail: bool,
        calls: Vec<(u8, u32, u32, u32, u32)>,
    }
    impl EquipmentCommandOwner for Owner {
        fn manager_available(&self) -> bool {
            self.available
        }
        fn is_party(&mut self, c: u32) -> std::io::Result<bool> {
            self.calls.push((0, c, 0, 0, 0));
            Ok(true)
        }
        fn update_inventory(&mut self, c: u32, i: u32, f: u32) -> std::io::Result<()> {
            self.calls.push((1, c, i, f, 0));
            if self.fail {
                Err(std::io::Error::other("inventory failed"))
            } else {
                Ok(())
            }
        }
        fn display_all(&mut self, c: u32, v: u32, k: u8, m: u8) -> std::io::Result<()> {
            self.calls.push((2, c, v, u32::from(k), u32::from(m)));
            Ok(())
        }
        fn display_item(&mut self, c: u32, v: u32, i: u32, k: u8, m: u8) -> std::io::Result<()> {
            self.calls
                .push((3, c, v, i, (u32::from(k) << 8) | u32::from(m)));
            Ok(())
        }
    }
    let mut request = EquipmentRequest {
        character: 3,
        variant: 0,
        item: 210,
        update_inventory_equipment: true,
        equipment_flags: 0x81,
        display_type: 7,
        display_operation: 3,
    };
    let mut owner = Owner::default();
    execute_resolved(request, 3, 0x10002, 0x100d2, &mut owner)?;
    assert!(owner.calls.is_empty());
    owner.available = true;
    execute_resolved(request, 3, 0x10002, 0x100d2, &mut owner)?;
    assert_eq!(
        owner.calls,
        [
            (0, 3, 0, 0, 0),
            (1, 3, 0x100d2, 0x181, 0),
            (2, 3, 0x10002, 7, 2)
        ]
    );
    owner.calls.clear();
    execute_resolved(request, 305, 0x10002, 0x100d2, &mut owner)?;
    assert_eq!(owner.calls, [(3, 305, 0x10002, 0x100d2, 0x702)]);
    owner.calls.clear();
    owner.fail = true;
    assert!(execute_resolved(request, 3, 0, 210, &mut owner).is_err());
    assert_eq!(owner.calls, [(0, 3, 0, 0, 0), (1, 3, 210, 0x181, 0)]);
    owner.calls.clear();
    request.update_inventory_equipment = false;
    execute_resolved(request, 3, 0, 210, &mut owner)?;
    assert_eq!(owner.calls, [(2, 3, 0, 7, 2)]);
    owner.calls.clear();
    request.display_operation = 0;
    execute_resolved(request, 3, 0, 210, &mut owner)?;
    execute_resolved(request, u32::MAX, 0, 210, &mut owner)?;
    assert!(owner.calls.is_empty());
    Ok(())
}
#[test]
fn equipped_display_selection_uses_synthetic_inventory_and_preserves_call_order()
-> std::io::Result<()> {
    use lycoris_engine::equipment::display_equipped_items;
    let mut person = crate::common::equipment::person();
    let mut calls = Vec::new();
    display_equipped_items(&person.inventory, -1, 0x102, |item, kind, mode| {
        calls.push((item, kind, mode));
        Ok(())
    })?;
    assert_eq!(calls, [(2, -1, 0x102), (5, -1, 0x102), (7, -1, 0x102)]);
    calls.clear();
    person.inventory.second[0].0[3] &= !1;
    assert!(
        display_equipped_items(&person.inventory, 2, 0, |item, kind, mode| {
            calls.push((item, kind, mode));
            Err(std::io::Error::other("display failed"))
        })
        .is_err()
    );
    assert_eq!(calls, [(5, 2, 0)]);
    Ok(())
}
