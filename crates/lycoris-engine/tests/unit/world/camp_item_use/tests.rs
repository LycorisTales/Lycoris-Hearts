use super::*;
use crate::{
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    world::PlaybackPolicy,
};
use lycoris_core::GameBuild;

// Original USA0023/kind5, row823, all28 bytes. Kernel fixtures deliberately
// use a separate empty PAF owner; the opt-in case below loads actual PAF5.
const ROW823: [u8; 28] = [
    0, 0, 7, 0, 0x33, 0, 0x16, 0x90, 90, 0, 0, 0, 0x32, 0, 0, 0, 0x19, 0, 0, 0, 0x70, 0xd6, 7, 0,
    0, 0, 0, 0,
];
const ROW827: [u8; 28] = [
    0, 0, 0xba, 1, 0x33, 0, 0x16, 0x90, 70, 0, 0, 0, 0xa0, 0, 0, 0, 0x50, 0, 0, 0, 0x70, 0xe6, 7,
    0, 0, 0, 0, 0,
];

// USA0023 row846 Evasion Berry: kind7, SE902F, amount2, usage1 (field
// only), mode1 (grow), consumed.
const ROW846: [u8; 28] = [
    0, 0, 0x14, 0, 0x33, 0, 0x2f, 0x90, 2, 0, 0, 0, 0x10, 0x27, 0, 0, 0x32, 0, 0, 0, 0x71, 0xca, 7,
    0, 0, 0, 0, 0,
];

fn kernel_world(party: [u16; 5]) -> io::Result<(World, EventFlags)> {
    let mut bytes = vec![0; ITEM_PARAMETER_BYTES];
    bytes[823 * 28..824 * 28].copy_from_slice(&ROW823);
    bytes[827 * 28..828 * 28].copy_from_slice(&ROW827);
    bytes[846 * 28..847 * 28].copy_from_slice(&ROW846);
    let mut seed = SessionSeed::blank(GameBuild::Usa, "camp-use-kernel".into(), Arc::from(bytes))?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.config.set_party(party);
    for id in [1, 2, 3] {
        let prefix = ready.state.people.get_mut(id).unwrap().prefix_mut();
        for (offset, value) in [(0, 89i32), (4, 189), (8, 0), (12, 999)] {
            prefix[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    ready.state.people.get_mut(1).unwrap().inventory.second[0] = ItemInfo([0x37, 3, 2, 0]);
    let flags = ready.state.flags.clone();
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.special_effects = Some(super::super::special_effects::SpecialEffectCollection {
        equipment_owned: true,
        ..Default::default()
    });
    world.game_mode.menu.active = true;
    world.game_mode.menu.kind = 3;
    world.capture_camp_use_provider()?;
    Ok((world, flags))
}
fn empty_track() -> Arc<Paf> {
    Arc::new(Paf {
        offset: 0,
        attribute: 0,
        unknown: 0,
        duration: 1,
        primitive_count: 23,
        last_block_words: 0,
        blocks: vec![],
        end: 16,
    })
}
fn kernel_child(world: &World, flags: &EventFlags, index: u8) -> io::Result<CampItemUse> {
    let selection = world.capture_camp_use_selection(index, flags)?;
    let provider = world.game_mode.menu.items_use_provider.unwrap();
    let cards = provider
        .entries()
        .iter()
        .map(|&character| {
            let life = CampUseLife::from_prefix(
                world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .people
                    .get(character)
                    .unwrap()
                    .prefix(),
            );
            CampUseTargetCard {
                character,
                eligible: life.eligible(),
                admitted_life: life,
                before_life: None,
                after_life: None,
                presentation: None,
                feedback: 0,
                window: CampPafWindow::new(&empty_track()),
                before_status: None,
                hp_number: None,
            }
        })
        .collect();
    Ok(CampItemUse {
        selection,
        token: 1,
        provider,
        cards,
        battle_targets: Vec::new(),
        selected: 0,
        all: false,
        phase: CampUsePhase::AskResult,
        ask: Some(CampUseLastAsk {
            yes: true,
            result: 2,
            entry_clock_bits: 9f32.to_bits(),
            window: CampPafWindow::new(&empty_track()),
        }),
        applied: None,
        effect_timer_bits: 0,
        fx_clock_bits: 0,
        return_timer_bits: 0,
        result: 0,
        input_release: false,
        order_get: None,
        order_get_deleted: false,
        warning: None,
        warning_exit: None,
        ability: None,
        ability_exits: Vec::new(),
        geometry: CampUseGeometry {
            digest: [1; 32],
            tracks: [94, 258, 458].map(|id| (id, empty_track())).into(),
            anchor_alias: 0,
            card_alias: 0,
            ask_alias: 0,
            fx_alias: 0,
            enemy_alias: 0,
        },
    })
}
fn hp(world: &World, id: u32) -> i32 {
    CampUseLife::from_prefix(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(id)
            .unwrap()
            .prefix(),
    )
    .hp
}
fn quantity(world: &World, index: u32) -> u8 {
    world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .inventory
        .get(index)
        .unwrap()
        .quantity()
}

#[test]
fn native_signed_recovery_caps_in_branch_order_without_reviving_state10() {
    let life = CampUseLife {
        hp: 89,
        base: 189,
        modifier: 0,
        cap: 999,
        state: 0,
    };
    assert!(life.eligible());
    assert_eq!(life.recover(90), 179);
    assert_eq!(CampUseLife { hp: 179, ..life }.recover(90), 189);
    assert!(!CampUseLife { hp: 189, ..life }.eligible());
    assert!(CampUseLife { hp: 0, ..life }.eligible());
    assert!(
        !CampUseLife {
            hp: 0,
            state: 10,
            ..life
        }
        .eligible()
    );
    assert_eq!(
        CampUseLife {
            hp: i32::MAX,
            ..life
        }
        .recover(90),
        0
    );
    assert_eq!(
        CampUseLife {
            hp: 0,
            cap: -4,
            ..life
        }
        .recover(90),
        -4
    );
    assert_eq!(
        CampUseLife {
            base: i32::MAX,
            modifier: 1,
            ..life
        }
        .ceiling(),
        0
    );
}
#[test]
fn all_target_undo_preflights_every_hp_and_cleanup_refuses_before_first_write() -> io::Result<()> {
    let (mut world, flags) = kernel_world([1, 2, 0, 0, 0])?;
    let mut child = kernel_child(&world, &flags, 0)?;
    child.all = true;
    world.special_effects.as_mut().unwrap().owners.push(
        super::super::special_effects::CharacterEffects {
            character: 2,
            variant: 0,
            elements: vec![super::super::special_effects::SpecialEffectElement {
                id: 0x1016,
                value: 0,
                runtime: [0; 2],
            }],
        },
    );
    let manager = world.special_effects.clone();
    assert!(world.apply_camp_use_recovery(&mut child, &flags).is_err());
    assert_eq!((hp(&world, 1), hp(&world, 2)), (89, 89));
    assert_eq!(world.special_effects, manager);
    world.special_effects.as_mut().unwrap().owners.clear();
    world.apply_camp_use_recovery(&mut child, &flags)?;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap()
        .prefix_mut()[..4]
        .copy_from_slice(&5i32.to_le_bytes());
    assert!(world.rollback_camp_use(&mut child).is_err());
    assert_eq!((hp(&world, 1), hp(&world, 2)), (179, 5));
    assert!(child.has_hp_lease());
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum CancelControl {
    TargetCircle,
    LastAskCircle,
    LastAskNo,
}

#[test]
fn target_circle_and_lastask_circle_or_no_preserve_all_persistent_domains() -> io::Result<()> {
    for control in [
        CancelControl::TargetCircle,
        CancelControl::LastAskCircle,
        CancelControl::LastAskNo,
    ] {
        let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
        flags.set(437, true);
        let before = world.session_seed.as_ref().unwrap().state.clone();
        let before_flags = flags.clone();
        let manager = world.special_effects.clone();
        let mut child = kernel_child(&world, &flags, 0)?;
        child.input_release = false;
        match control {
            CancelControl::TargetCircle => {
                child.phase = CampUsePhase::Selecting;
                child.ask = None;
            }
            CancelControl::LastAskCircle | CancelControl::LastAskNo => {
                child.phase = CampUsePhase::Asking;
            }
        }
        if matches!(control, CancelControl::LastAskNo) {
            assert_eq!(
                child.input(crate::pad::DOWN, crate::pad::DOWN, crate::pad::DOWN, 1.0),
                Some(CampSound::Cursor)
            );
            assert!(!child.ask.as_ref().unwrap().yes);
        }
        let button = if matches!(control, CancelControl::LastAskNo) {
            crate::pad::CROSS
        } else {
            crate::pad::CIRCLE
        };
        // LastAsk OnPush408450: Cross on No plays CampSound+8 (OK).
        let expected = if matches!(control, CancelControl::LastAskNo) {
            CampSound::Ok
        } else {
            CampSound::Cancel
        };
        assert_eq!(child.input(button, button, 0, 1.0), Some(expected));
        assert!(!child.has_hp_lease());
        assert!(child.applied.is_none());
        assert!(child.fx_pose().is_none());
        assert!(child.cards.iter().all(|card| card.feedback == 0));
        world.game_mode.menu.items_use = Some(child);
        world.game_mode.menu.items_focus = Some(CampItemsFocus::Use);
        world.advance_camp_item_use(&mut flags, &mut EngineRandom::from_seed(0), 1.0)?;
        if !matches!(control, CancelControl::TargetCircle) {
            let child = world.game_mode.menu.items_use.as_ref().unwrap();
            assert_eq!(child.phase, CampUsePhase::Selecting);
            assert_eq!(child.ask.as_ref().unwrap().result, 1);
        }
        for _ in 0..4 {
            if let Some(child) = world.game_mode.menu.items_use.as_mut() {
                child.run_primitives(1.0);
                child.run_windows(1.0);
            }
            world.advance_camp_item_use(&mut flags, &mut EngineRandom::from_seed(0), 1.0)?;
            assert_eq!(
                world.session_seed.as_ref().unwrap().state,
                before,
                "{control:?} mutated persistent personal/inventory/config/flags"
            );
            assert_eq!(flags, before_flags);
            assert_eq!(world.special_effects, manager);
        }
        if !matches!(control, CancelControl::TargetCircle) {
            let child = world.game_mode.menu.items_use.as_mut().unwrap();
            child.input(0, 0, 0, 1.0);
            assert_eq!(
                child.input(crate::pad::CIRCLE, crate::pad::CIRCLE, 0, 1.0),
                Some(CampSound::Cancel)
            );
            for _ in 0..4 {
                if let Some(child) = world.game_mode.menu.items_use.as_mut() {
                    child.run_primitives(1.0);
                    child.run_windows(1.0);
                }
                world.advance_camp_item_use(&mut flags, &mut EngineRandom::from_seed(0), 1.0)?;
            }
        }
        assert!(world.game_mode.menu.items_use.is_none());
        assert_eq!(
            world.game_mode.menu.items_focus,
            Some(CampItemsFocus::Action)
        );
        assert_eq!(world.session_seed.as_ref().unwrap().state, before);
        assert_eq!(flags, before_flags);
    }
    Ok(())
}

fn prefix_i16(world: &World, id: u32, offset: usize) -> i16 {
    let prefix = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(id)
        .unwrap()
        .prefix();
    i16::from_le_bytes([prefix[offset], prefix[offset + 1]])
}

#[test]
fn usa_846_evasion_berry_is_a_field_only_grow_use_with_the_native_target_rule() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 2, 0, 0, 0])?;
    let state = &mut world.session_seed.as_mut().unwrap().state;
    state.people.get_mut(1).unwrap().inventory.second[0] = ItemInfo([0x4e, 3, 2, 0]);
    state.people.get_mut(1).unwrap().prefix_mut()[0x1c..0x1e].copy_from_slice(&40i16.to_le_bytes());
    // 41A8C0: an evasion already at 999 makes character 2 an invalid target.
    state.people.get_mut(2).unwrap().prefix_mut()[0x1c..0x1e]
        .copy_from_slice(&999i16.to_le_bytes());
    let selection = world.capture_camp_use_selection(0, &flags)?;
    assert_eq!(
        (
            selection.row.raw.item(),
            selection.effect(),
            selection.mode(),
            selection.amount()
        ),
        (846, 0x902f, 1, 2)
    );
    assert!(
        selection.admitted(),
        "the playtest FL02 target-admission refusal"
    );
    // Parameter usage1 is field-only: battle Act/Use stays closed.
    let mut battle = flags.clone();
    battle.set(220, true);
    assert!(!world.camp_item_actions(0, &battle)?.can_use);
    assert!(!world.capture_camp_use_selection(0, &battle)?.admitted());
    let people = &world.session_seed.as_ref().unwrap().state.people;
    let life = |id| people.get(id).map(|p| p.prefix());
    assert!(field_item_used(life(1), life(1), 0x902f));
    assert!(!field_item_used(life(2), life(1), 0x902f));
    assert!(!field_item_used(life(1), None, 0x902f));

    world.game_mode.menu.items_use = Some(kernel_child(&world, &flags, 0)?);
    world.game_mode.menu.items_focus = Some(CampItemsFocus::Use);
    let mut random = EngineRandom::from_seed(0);
    world.advance_camp_item_use(&mut flags, &mut random, 1.0)?;
    assert_eq!(
        (prefix_i16(&world, 1, 0x1c), prefix_i16(&world, 2, 0x1c)),
        (42, 999)
    );
    let child = world.game_mode.menu.items_use.as_ref().unwrap();
    assert_eq!(child.phase, CampUsePhase::EffectVisible);
    assert_eq!(
        child.cards.iter().map(|c| c.feedback).collect::<Vec<_>>(),
        vec![0x100, 0]
    );
    assert_eq!(child.fx_member(), 456);
    assert!(
        child.fx_objects(0).is_empty(),
        "PlayUseEffect has no +1C FX"
    );
    assert_eq!(quantity(&world, 0), 2);
    let mut undone = world.clone();
    let mut rolled = child.clone();
    undone.rollback_camp_use(&mut rolled)?;
    assert_eq!(prefix_i16(&undone, 1, 0x1c), 40);
    world.game_mode.menu.items_use.as_mut().unwrap().phase = CampUsePhase::TargetDone;
    for _ in 0..2 {
        world.advance_camp_item_use(&mut flags, &mut random, 1.0)?;
    }
    assert_eq!((prefix_i16(&world, 1, 0x1c), quantity(&world, 0)), (42, 1));
    Ok(())
}

#[test]
fn battle_item_use_mode_follows_the_retail_branches() {
    // USA CRadiCampBasic::BtlItemUse 40ED80..40EE98.
    const NONE: u32 = u32::MAX;
    // Byte +0x15 bits 3..5 of 4 or 5: s3 = 2 for target -1, else 1.
    assert_eq!(battle_item_use_target_type(4, 0x9016, NONE), 2);
    assert_eq!(battle_item_use_target_type(5, 0x9016, 1), 1);
    assert_eq!(battle_item_use_target_type(5, 0x907c, 1), 1);
    // Any other form is 3; 40EE90 `andi v1, s4, 0xfff` == 0x7C makes it 4.
    assert_eq!(battle_item_use_target_type(0, 0x9016, 1), 3);
    assert_eq!(battle_item_use_target_type(0, 0x907c, 1), 4);
    assert_eq!(battle_item_use_target_type(3, 0xb07c, 0), 4);
    // 40EDC0..40EE08: target -1 branches to 40EED8 without the 0x7C test.
    assert_eq!(battle_item_use_target_type(0, 0x907c, NONE), 3);
    assert_eq!(battle_item_use_target_type(0, 0x9016, NONE), 3);
}
