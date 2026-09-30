use crate::common::equipment;
use lycoris_engine::{
    equipment_element::{EquipmentModelOwner, EquipmentRemovalOwner, EquipmentResourceOwner},
    equipment_list::{EquipmentDisplay, EquipmentList},
};
#[derive(Default)]
struct Owner {
    calls: Vec<(u8, u16)>,
}
impl EquipmentModelOwner<u16> for Owner {
    fn request_data(&mut self, n: u16) -> std::io::Result<()> {
        self.calls.push((0, n));
        Ok(())
    }
    fn empty_variant(&mut self, _: u16) -> std::io::Result<u32> {
        Ok(0)
    }
    fn create_character(&mut self, n: u16, _: u32) -> std::io::Result<Option<u16>> {
        self.calls.push((1, n));
        Ok(Some(n))
    }
    fn load_character(&mut self, n: &u16) -> std::io::Result<()> {
        self.calls.push((2, *n));
        Ok(())
    }
}
impl EquipmentRemovalOwner<u16> for Owner {
    type FadeContext = ();
    fn prepare_fade(&mut self, _: &u16) -> std::io::Result<Option<()>> {
        Ok(None)
    }
    fn play_fade(&mut self, _: &(), _: f32) -> std::io::Result<()> {
        unreachable!()
    }
    fn queue_delete(&mut self, _: &(), _: &u16) -> std::io::Result<()> {
        unreachable!()
    }
    fn delete_immediately(&mut self, n: &u16) -> std::io::Result<()> {
        self.calls.push((3, *n));
        Ok(())
    }
}
impl EquipmentResourceOwner<u16> for Owner {
    fn release_model(&mut self, n: u16) -> std::io::Result<()> {
        self.calls.push((4, n));
        Ok(())
    }
    fn release_animation(&mut self, n: u16) -> std::io::Result<()> {
        self.calls.push((5, n));
        Ok(())
    }
}
#[test]
fn display_list_creates_hides_recreates_and_unlinks() -> std::io::Result<()> {
    let table = equipment::parameters()?;
    let mut list = EquipmentList::default();
    let mut o = Owner::default();
    let req = |item, mode| EquipmentDisplay {
        item,
        kind: 0,
        mode,
        parent: 3,
        fade_duration: 0.,
    };
    list.display(req(2, 1), &table, &mut o)?;
    assert_eq!(list.elements().len(), 1);
    assert_eq!(list.elements()[0].models[0].number, 3107);
    assert_eq!(o.calls, [(0, 3107), (1, 3107), (2, 3107)]);
    list.display(req(2, 1), &table, &mut o)?;
    assert_eq!(o.calls.len(), 3);
    list.display(req(2, 2), &table, &mut o)?;
    assert_eq!(o.calls.last(), Some(&(3, 3107)));
    assert!(list.elements()[0].models[0].character.is_none());
    list.display(req(2, 1), &table, &mut o)?;
    assert_eq!(&o.calls[4..], [(1, 3107), (2, 3107)]);
    list.display(req(7, 2), &table, &mut o)?;
    assert_eq!(
        list.elements().iter().map(|e| e.item).collect::<Vec<_>>(),
        [2, 7]
    );
    o.calls.clear();
    list.display(req(-1, 0), &table, &mut o)?;
    assert!(list.elements().is_empty());
    assert_eq!(o.calls, [(3, 3107), (4, 3107), (5, 3107)]);
    list.display(req(2, 0), &table, &mut o)?;
    assert!(list.elements().is_empty());
    assert!(list.display(req(i32::MAX, 1), &table, &mut o).is_err());
    assert!(list.failed());
    assert!(list.display(req(2, 1), &table, &mut o).is_err());
    Ok(())
}
#[test]
fn character_slots_gate_creation_and_release_before_reuse() -> std::io::Result<()> {
    use lycoris_engine::equipment_list::EquipmentSlots;
    let mut slots = EquipmentSlots::<u16>::default();
    let mut o = Owner::default();
    assert!(slots.get(0).is_none());
    slots.character_created(0, 2251)?;
    assert!(slots.get(0).is_none());
    slots.character_created(0, 2250)?;
    assert!(slots.get(0).is_some());
    assert!(slots.character_created(0, 3).is_err());
    assert!(slots.character_created(196, 3).is_err());
    let table = equipment::parameters()?;
    slots
        .get_mut(0)
        .ok_or_else(|| std::io::Error::other("missing list"))?
        .display(
            EquipmentDisplay {
                item: 2,
                kind: 0,
                mode: 1,
                parent: 3,
                fade_duration: 0.,
            },
            &table,
            &mut o,
        )?;
    o.calls.clear();
    slots.character_released(0, 0., &mut o)?;
    assert!(slots.get(0).is_none());
    assert_eq!(o.calls, [(3, 3107), (4, 3107), (5, 3107)]);
    slots.character_released(0, 0., &mut o)?;
    assert_eq!(o.calls.len(), 3);
    slots.character_created(0, 3)?;
    assert!(slots.get(0).is_some());
    Ok(())
}
#[test]
fn display_state_composes_live_lookup_with_synthetic_equipped_inventory() -> std::io::Result<()> {
    use lycoris_engine::{
        character_lookup::CharacterIdentity,
        equipment_display::{DisplaySelection, DisplayTarget, EquipmentDisplayState},
        equipment_list::EquipmentSlots,
        personal::PersonalStore,
    };
    let mut people = PersonalStore::cleared()?;
    *people
        .get_mut(3)
        .ok_or_else(|| std::io::Error::other("missing person"))? = equipment::person();
    let table = equipment::parameters()?;
    let identities = [CharacterIdentity {
        number: 3,
        packed: 7,
    }];
    let mut slots = EquipmentSlots::default();
    slots.character_created(0, 3)?;
    let mut owner = Owner::default();
    let mut state = EquipmentDisplayState {
        identities: &identities,
        slots: &mut slots,
        people: &people,
        parameters: &table,
        fade_duration: 0.,
    };
    state.display(
        DisplayTarget {
            character: 9901,
            variant: 7,
            kind: 0,
            mode: 1,
        },
        DisplaySelection::AllEquipped,
        |n| {
            assert_eq!(n, 9901);
            Ok(3)
        },
        &mut owner,
    )?;
    assert_eq!(
        state
            .slots
            .get(0)
            .ok_or_else(|| std::io::Error::other("missing list"))?
            .elements()
            .iter()
            .map(|e| e.item)
            .collect::<Vec<_>>(),
        [2, 5, 7]
    );
    assert_eq!(owner.calls, [(0, 3107), (1, 3107), (2, 3107)]);
    state.display(
        DisplayTarget {
            character: 3,
            variant: 8,
            kind: 0,
            mode: 0,
        },
        DisplaySelection::Item(2),
        |_| unreachable!(),
        &mut owner,
    )?;
    assert_eq!(owner.calls.len(), 3);
    state.display(
        DisplayTarget {
            character: 3,
            variant: 7,
            kind: 0,
            mode: 0,
        },
        DisplaySelection::Item(2),
        |_| unreachable!(),
        &mut owner,
    )?;
    assert_eq!(&owner.calls[3..], [(3, 3107), (4, 3107), (5, 3107)]);
    Ok(())
}
#[test]
fn script_equipment_command_composes_inventory_and_display() -> std::io::Result<()> {
    use lycoris_engine::{
        character_lookup::CharacterIdentity, equipment_list::EquipmentSlots,
        equipment_session::SessionEquipment, flags::EventFlags, personal::PersonalStore,
        runtime::ScriptRuntime, script::Cursor,
    };
    use lycoris_formats::evd::Script;
    let mut people = PersonalStore::cleared()?;
    *people
        .get_mut(3)
        .ok_or_else(|| std::io::Error::other("missing person"))? = equipment::person();
    let table = equipment::parameters()?;
    let identities = [CharacterIdentity {
        number: 3,
        packed: 0,
    }];
    let mut slots = EquipmentSlots::default();
    slots.character_created(0, 3)?;
    let mut owner = Owner::default();
    let data: Vec<u8> = [
        0x01445645u32,
        0,
        0,
        0x80010115,
        3,
        0x8082011a,
        0x10002,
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
    let mut common = |n| Ok(n);
    let mut party = |n| {
        assert_eq!(n, 3);
        Ok(false)
    };
    let mut effect = |_| Err(std::io::Error::other("unexpected effect"));
    let mut gate = || Err(std::io::Error::other("unexpected zero gate"));
    let mut session = SessionEquipment {
        available: true,
        effects_available: false,
        identities: &identities,
        slots: &mut slots,
        people: &mut people,
        parameters: &table,
        fade_duration: 0.,
        scene: &mut owner,
        common: &mut common,
        party: &mut party,
        effect: &mut effect,
        zero_item_gate: &mut gate,
    };
    let report = runtime.step_with_owners(
        20,
        1.,
        false,
        || false,
        |_| unreachable!(),
        |r, d, v| session.execute(r, d, v, |_| unreachable!()),
    )?;
    assert_eq!(report.executed, 3);
    assert!(runtime.flags().get(7));
    assert!(runtime.pending_equipment().is_none());
    assert_eq!(
        session
            .slots
            .get(0)
            .ok_or_else(|| std::io::Error::other("missing list"))?
            .elements()
            .iter()
            .map(|e| e.item)
            .collect::<Vec<_>>(),
        [2, 5, 7]
    );
    assert_eq!(owner.calls, [(0, 3107), (1, 3107), (2, 3107)]);
    Ok(())
}

impl lycoris_engine::equipment_element::EquipmentRunOwner<u16> for Owner {
    fn is_loading(&mut self, child: &u16, mask: u16) -> std::io::Result<i32> {
        assert_eq!(mask, 0xffff);
        self.calls.push((6, *child));
        Ok(0)
    }
    fn parent_no_render(&mut self, parent: &u16) -> std::io::Result<bool> {
        self.calls.push((7, *parent));
        Ok(false)
    }
    fn attach_data(&mut self, child: &u16, _: bool) -> std::io::Result<()> {
        self.calls.push((8, *child));
        Ok(())
    }
    fn attach_parent(&mut self, child: &u16, _: &u16, _: &[u8; 9]) -> std::io::Result<bool> {
        self.calls.push((9, *child));
        Ok(true)
    }
    fn delete_character(&mut self, child: &u16) -> std::io::Result<()> {
        self.calls.push((10, *child));
        Ok(())
    }
    fn reset_transform(&mut self, child: &u16) -> std::io::Result<()> {
        self.calls.push((11, *child));
        Ok(())
    }
    fn clear_collision(&mut self, child: &u16) -> std::io::Result<()> {
        self.calls.push((12, *child));
        Ok(())
    }
    fn clear_render_flags(&mut self, child: &u16) -> std::io::Result<()> {
        self.calls.push((13, *child));
        Ok(())
    }
    fn play_attach_fade(&mut self, child: &u16, _: f32) -> std::io::Result<()> {
        self.calls.push((14, *child));
        Ok(())
    }
}

#[test]
fn usa_manager_run_prunes_only_zero_packed_people_and_latches_failure() -> std::io::Result<()> {
    use lycoris_engine::character_lookup::CharacterIdentity;
    let table = equipment::parameters()?;
    let mut owner = Owner::default();
    for (number, packed, prunes) in [
        (1, 0, true),
        (304, 0, true),
        (305, 0, false),
        (1, 1, false),
        (1, 0x100, false),
    ] {
        let mut list = EquipmentList::default();
        list.display(
            EquipmentDisplay {
                item: 2,
                kind: 0,
                mode: 1,
                parent: number,
                fade_duration: 0.,
            },
            &table,
            &mut owner,
        )?;
        owner.calls.clear();
        let mut queries = 0;
        list.run(
            &1,
            CharacterIdentity { number, packed },
            0.,
            |item| {
                assert_eq!(item, 2);
                queries += 1;
                Ok(false)
            },
            &mut owner,
        )?;
        assert_eq!(queries, usize::from(prunes));
        assert_eq!(list.elements().is_empty(), prunes);
        if prunes {
            assert_eq!(owner.calls, [(3, 3107), (4, 3107), (5, 3107)]);
        } else {
            assert!(owner.calls.contains(&(9, 3107)));
        }
    }
    let mut list = EquipmentList::default();
    list.display(
        EquipmentDisplay {
            item: 2,
            kind: 0,
            mode: 1,
            parent: 1,
            fade_duration: 0.,
        },
        &table,
        &mut owner,
    )?;
    assert!(
        list.run(
            &1,
            CharacterIdentity {
                number: 1,
                packed: 0
            },
            0.,
            |_| Err(std::io::Error::other("inventory unavailable")),
            &mut owner
        )
        .is_err()
    );
    assert!(list.failed());
    assert_eq!(list.elements().len(), 1);
    assert!(
        list.run(
            &1,
            CharacterIdentity {
                number: 1,
                packed: 0
            },
            0.,
            |_| Ok(true),
            &mut owner
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn usa_external_release_reaches_last_manager_slot_and_retains_model_resources()
-> std::io::Result<()> {
    use lycoris_engine::equipment_list::EquipmentSlots;
    let table = equipment::parameters()?;
    let mut slots = EquipmentSlots::default();
    let mut owner = Owner::default();
    for slot in [0, 195] {
        slots.character_created(slot, 1)?;
        slots.get_mut(slot).unwrap().display(
            EquipmentDisplay {
                item: 2,
                kind: 0,
                mode: 1,
                parent: 1,
                fade_duration: 0.,
            },
            &table,
            &mut owner,
        )?;
    }
    owner.calls.clear();
    slots.release_external(&3107);
    for slot in [0, 195] {
        let element = &slots.get(slot).unwrap().elements()[0];
        assert_eq!(element.models[0].number, 3107);
        assert_eq!(element.models[0].character, None);
        assert_eq!(element.models[0].flags, 6);
    }
    assert!(
        owner.calls.is_empty(),
        "external release does not release element resources"
    );
    Ok(())
}

#[test]
fn usa_model_detach_selects_personal_rows_and_broadcasts_without_own_list() -> std::io::Result<()> {
    use lycoris_engine::{
        character_lookup::CharacterIdentity,
        equipment_list::{EquipmentModelDetach, EquipmentSlots},
    };
    let table = equipment::parameters()?;
    for (number, packed, left) in [(1, 0, vec![7]), (1, 0x100, vec![]), (305, 0, vec![])] {
        let mut slots = EquipmentSlots::default();
        let mut owner = Owner::default();
        slots.character_created(0, number)?;
        slots.character_created(195, 1)?;
        for (slot, items) in [(0, vec![2, 7]), (195, vec![2])] {
            for item in items {
                slots.get_mut(slot).unwrap().display(
                    EquipmentDisplay {
                        item,
                        kind: 0,
                        mode: 1,
                        parent: number,
                        fade_duration: 0.,
                    },
                    &table,
                    &mut owner,
                )?;
            }
        }
        let request = |mode| EquipmentModelDetach {
            slot: 0,
            identity: CharacterIdentity { number, packed },
            mode,
            equipped: &[2, 2],
            fade_duration: 0.,
        };
        owner.calls.clear();
        slots.character_detached(&3107, request(4), &table, &mut owner)?;
        assert_eq!(slots.get(0).unwrap().elements().len(), 2);
        assert!(
            slots.get(195).unwrap().elements()[0].models[0]
                .character
                .is_some()
        );
        assert!(owner.calls.is_empty());
        slots.character_detached(&3107, request(1), &table, &mut owner)?;
        assert_eq!(
            slots
                .get(0)
                .unwrap()
                .elements()
                .iter()
                .map(|e| e.item)
                .collect::<Vec<_>>(),
            left
        );
        assert_eq!(owner.calls, [(3, 3107), (4, 3107), (5, 3107)]);
        let retained = &slots.get(195).unwrap().elements()[0].models[0];
        assert_eq!(retained.number, 3107);
        assert_eq!(retained.character, None);
        assert_eq!(retained.flags & 3, 2);
        // Absent source list still broadcasts; no model resources are released.
        slots.get_mut(195).unwrap().display(
            EquipmentDisplay {
                item: 2,
                kind: 0,
                mode: 1,
                parent: 1,
                fade_duration: 0.,
            },
            &table,
            &mut owner,
        )?;
        owner.calls.clear();
        slots.character_detached(
            &3107,
            EquipmentModelDetach {
                slot: 100,
                ..request(1)
            },
            &table,
            &mut owner,
        )?;
        assert!(
            slots.get(195).unwrap().elements()[0].models[0]
                .character
                .is_none()
        );
        assert!(owner.calls.is_empty());
    }
    Ok(())
}

#[test]
fn usa_model_attach_runs_immediately_and_repeats_without_recreating() -> std::io::Result<()> {
    use lycoris_engine::{character_lookup::CharacterIdentity, equipment_list::EquipmentSlots};
    let table = equipment::parameters()?;
    let mut slots = EquipmentSlots::default();
    let mut owner = Owner::default();
    slots.character_created(0, 1)?;
    slots.get_mut(0).unwrap().display(
        EquipmentDisplay {
            item: 2,
            kind: 0,
            mode: 1,
            parent: 1,
            fade_duration: 0.,
        },
        &table,
        &mut owner,
    )?;
    let identity = CharacterIdentity {
        number: 1,
        packed: 0,
    };
    owner.calls.clear();
    slots.character_attached(
        0,
        &1,
        identity,
        4,
        0.,
        |_| panic!("wrong mask reached personal query"),
        &mut owner,
    )?;
    assert!(owner.calls.is_empty());
    for _ in 0..2 {
        slots.character_attached(0, &1, identity, 1, 0., |_| Ok(true), &mut owner)?;
        assert_eq!(slots.get(0).unwrap().elements()[0].models[0].flags & 15, 9);
    }
    assert_eq!(
        owner.calls.iter().filter(|&&(call, _)| call == 8).count(),
        2
    );
    assert!(!owner.calls.iter().any(|&(call, _)| call <= 2));
    owner.calls.clear();
    slots.character_attached(0, &1, identity, 1, 0., |_| Ok(false), &mut owner)?;
    assert_eq!(owner.calls, [(3, 3107), (4, 3107), (5, 3107)]);
    assert!(slots.get(0).unwrap().elements().is_empty());
    slots.character_attached(
        0,
        &1,
        identity,
        1,
        0.,
        |_| panic!("empty list queried inventory"),
        &mut owner,
    )?;
    assert!(slots.get(0).unwrap().elements().is_empty());
    Ok(())
}
