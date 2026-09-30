use lycoris_engine::{
    flags::EventFlags,
    runtime::ScriptRuntime,
    script::{Cursor, StepEnd},
};
use lycoris_formats::evd::Script;

#[test]
fn equipment_owner_observes_current_defaults_and_updates_personal_state() -> std::io::Result<()> {
    use lycoris_engine::{
        abstraction::{self, CommonCharacters},
        equipment::{InventoryEquipmentUpdate, update_personal_equipment},
        inventory::ItemInfo,
        personal::PersonalStore,
    };
    use lycoris_formats::item_parameters::ItemParameters;
    let data: Vec<_> = [
        0x01445645u32,
        0,
        0,
        0x80010115,
        3,
        0x8002011a,
        1,
        0x00000110,
        0x10007,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let mut runtime = ScriptRuntime::new(
        Script::parse(&data, 1024, 0)?,
        EventFlags::from_words([0; 256]),
        Cursor(Some(12)),
    );
    let mut people = PersonalStore::cleared()?;
    people
        .get_mut(3)
        .ok_or_else(|| std::io::Error::other("missing person"))?
        .inventory
        .first[0] = ItemInfo([1, 0, 0, 0x81]);
    let mut bytes = [0u8; 56];
    bytes[28] = 9;
    bytes[48] = 0x20;
    bytes[50] = 8;
    let table = ItemParameters::parse(&bytes, 2)?;
    let common = CommonCharacters {
        current: 3,
        party: [3, 0, 0, 0, 0],
    };
    let report = runtime.step_with_owners(
        20,
        1.,
        false,
        || false,
        |_| unreachable!(),
        |request, defaults, values| {
            let (character, _) = abstraction::character(
                u32::from(request.character),
                u32::from(request.variant),
                defaults,
                values,
                |id| common.resolve(id, || unreachable!(), |_| unreachable!()),
                |_| unreachable!(),
            )?;
            let item = abstraction::item(u32::from(request.item), values)?;
            assert_eq!(request.display_operation, 0);
            update_personal_equipment(
                &mut people,
                &table,
                InventoryEquipmentUpdate {
                    character,
                    item,
                    flags: u32::from(request.equipment_flags)
                        | if common.contains_resolved(character) {
                            0x100
                        } else {
                            0
                        },
                    effects_available: false,
                },
                |_| unreachable!(),
                || unreachable!(),
            )
        },
    )?;
    assert_eq!(report.executed, 3);
    assert!(runtime.flags().get(7));
    assert_eq!(runtime.pending_equipment(), None);
    let person = people
        .get(3)
        .ok_or_else(|| std::io::Error::other("missing person"))?;
    assert_eq!(person.armor_model(), 9);
    assert_eq!(person.inventory.first[0].0[3], 0x80);
    assert!(common.contains_resolved(0));
    assert!(!common.contains_resolved(0x10003));
    Ok(())
}

#[test]
fn local_value_assignment_drives_indirect_map_and_noop_yield() -> std::io::Result<()> {
    let data: Vec<_> = [
        0x01445645u32,
        0,
        0,
        0x80000314,
        0xf10,
        1009,
        303,
        0x80820140,
        1009,
        0x0000000f,
        0x800000fe,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let mut runtime = ScriptRuntime::new(
        Script::parse(&data, 1024, 0)?,
        EventFlags::from_words([0; 256]),
        Cursor(Some(12)),
    );
    let mut requests = Vec::new();
    let report = runtime.step_with_background(
        10,
        1.,
        false,
        || false,
        |request| {
            requests.push(request);
            Ok(0)
        },
    )?;
    assert_eq!(report.executed, 3);
    assert_eq!(report.end, StepEnd::Yielded);
    assert_eq!(runtime.cursor(), Cursor(Some(40)));
    assert_eq!(
        requests,
        [lycoris_engine::background::BackgroundLoad {
            slot: 2,
            map: 303,
            option: false
        }]
    );
    assert!(!runtime.failed());
    Ok(())
}

#[test]
fn background_owner_runs_in_command_order_and_native_failure_does_not_yield() -> std::io::Result<()>
{
    use lycoris_engine::background::{BackgroundSlot, BackgroundSlots, LoadStart};
    let data: Vec<_> = [0x01445645u32, 0, 0, 0x80000140, 303, 0x00000110, 0x00010007]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for allocation_fails in [false, true] {
        let mut slots = BackgroundSlots::from_slots(std::array::from_fn(|_| BackgroundSlot {
            map: 0,
            status: 0,
            flags: 0,
            resource: None::<u32>,
        }));
        let mut runtime = ScriptRuntime::new(
            Script::parse(&data, 1024, 0)?,
            EventFlags::from_words([0; 256]),
            Cursor(Some(12)),
        );
        let mut calls = 0;
        let report = runtime.step_with_background(
            10,
            1.,
            false,
            || false,
            |request| {
                calls += 1;
                slots.load_ordinary(
                    request,
                    |map| {
                        assert_eq!(map, 303);
                        Ok(Some(509))
                    },
                    |_, slot| {
                        assert_eq!(slot.status, 0);
                        Ok(())
                    },
                    |file| {
                        Ok(if allocation_fails {
                            LoadStart::AllocationFailed
                        } else {
                            LoadStart::Started(file)
                        })
                    },
                )
            },
        )?;
        assert_eq!(calls, 1);
        assert_eq!(report.executed, 2);
        assert_eq!(report.end, StepEnd::Yielded);
        assert_eq!(runtime.cursor(), Cursor(Some(28)));
        assert_eq!(runtime.pending_background(), None);
        assert!(runtime.flags().get(7));
        assert!(!runtime.failed());
        assert_eq!(
            slots.slots()[0].status,
            if allocation_fails { 1 } else { 2 }
        );
    }
    let mut runtime = ScriptRuntime::new(
        Script::parse(&data, 1024, 0)?,
        EventFlags::from_words([0; 256]),
        Cursor(Some(12)),
    );
    assert!(
        runtime
            .step_with_background(
                10,
                1.,
                false,
                || false,
                |_| Err(std::io::Error::other("source changed"))
            )
            .is_err()
    );
    assert_eq!(
        runtime.pending_background().map(|request| request.map),
        Some(303)
    );
    assert_eq!(runtime.executed(), 0);
    assert!(!runtime.flags().get(7));
    assert!(
        runtime
            .step_with_background(10, 1., false, || false, |_| unreachable!())
            .is_err()
    );
    Ok(())
}

#[test]
fn shared_runtime_retains_state_and_latches_partial_failure() -> std::io::Result<()> {
    let data: Vec<_> = [
        0x01445645u32,
        0,
        0,
        0x80000110,
        0x00010000,
        0x00000167,
        0x00130000,
        0x800000fe,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let mut runtime = ScriptRuntime::new(
        Script::parse(&data, 1024, 0)?,
        EventFlags::from_words([0; 256]),
        Cursor(Some(12)),
    );
    assert_eq!(
        runtime.step(10, 1., false, || true)?.end,
        StepEnd::Cancelled
    );
    assert_eq!(runtime.cursor(), Cursor(Some(12)));
    assert_eq!(
        runtime.step(1, 1., false, || false)?.end,
        StepEnd::BudgetExhausted
    );
    assert_eq!(runtime.cursor(), Cursor(Some(20)));
    assert_eq!(runtime.step(10, 1., false, || false)?.end, StepEnd::Yielded);
    assert_eq!(runtime.executed(), 2);
    assert_eq!(runtime.fade_colors(), [Some([0x80000000; 4]), None, None]);
    assert!(runtime.step(10, 1., false, || false).is_err());
    assert!(runtime.failed());
    assert_eq!(runtime.cursor(), Cursor(Some(32)));
    assert!(runtime.flags().get(0));
    assert!(runtime.step(10, 1., false, || false).is_err());
    assert_eq!(runtime.executed(), 2);
    assert_eq!(runtime.cursor(), Cursor(Some(32)));
    Ok(())
}
