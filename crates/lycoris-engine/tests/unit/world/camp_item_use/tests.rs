use super::*;
use crate::{
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    interpreter::Interpreter,
    world::PlaybackPolicy,
};
use lycoris_core::GameBuild;

// The USA disc's 0023/kind5 row 823, all 28 bytes. Kernel fixtures deliberately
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
    // The effect words and values of Wellness and Power Stone.
    bytes[234 * 28 + 6..234 * 28 + 8].copy_from_slice(&0x2082u16.to_le_bytes());
    bytes[634 * 28 + 6..634 * 28 + 8].copy_from_slice(&0x2078u16.to_le_bytes());
    bytes[634 * 28 + 8..634 * 28 + 12].copy_from_slice(&60f32.to_le_bytes());
    bytes[823 * 28..824 * 28].copy_from_slice(&ROW823);
    bytes[827 * 28..828 * 28].copy_from_slice(&ROW827);
    bytes[846 * 28..847 * 28].copy_from_slice(&ROW846);
    let mut seed = SessionSeed::blank(GameBuild::Usa, "camp-use-kernel".into(), Arc::from(bytes))?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.config.set_party(party);
    for id in [1, 2, 3, 7, 45] {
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
        all: selection.mode() == 4,
        phase: CampUsePhase::AskResult,
        ask: Some(CampUseLastAsk {
            yes: true,
            result: 2,
            entry_clock_bits: 9f32.to_bits(),
            window: CampPafWindow::new(&empty_track()),
        }),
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
        return_point: 0,
        extra_cursor: false,
        geometry: CampUseGeometry {
            digest: [1; 32],
            tracks: [94, 258, 458, 460, 462]
                .map(|id| (id, empty_track()))
                .into(),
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
fn signed_recovery_caps_in_branch_order_without_reviving_state10() {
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
fn camp_sounds(world: &World, from: usize) -> Vec<u32> {
    world.audio_requests[from..]
        .iter()
        .filter_map(|request| match &request.kind {
            super::super::audio::AudioRequestKind::SePlay { bank: 0, id, .. } => Some(*id),
            _ => None,
        })
        .collect()
}
fn set_hp(world: &mut World, id: u32, value: i32) {
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(id)
        .unwrap()
        .prefix_mut()[..4]
        .copy_from_slice(&value.to_le_bytes());
}
fn inventory(world: &mut World) -> &mut crate::inventory::PersonalInventory {
    &mut world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .inventory
}
/// Hands an applied child to the list: TargetDone, then the action window's
/// result-4 Run, then the list's item-data Run.
fn finish_use(world: &mut World, mut child: CampItemUse, flags: &mut EventFlags) -> io::Result<()> {
    child.phase = CampUsePhase::TargetDone;
    world.game_mode.menu.items_use = Some(child);
    world.game_mode.menu.items_focus = Some(CampItemsFocus::Use);
    let mut random = EngineRandom::from_seed(0);
    for _ in 0..2 {
        world.advance_camp_item_use(flags, &mut random, 1.0)?;
    }
    Ok(())
}

fn install_gear(world: &mut World, character: u32, items: &[u16]) -> io::Result<()> {
    let seed = world.session_seed.as_mut().unwrap();
    let table = ItemParameters::parse(&seed.resources.item_parameters, 1024)?;
    let person = seed.state.people.get_mut(character).unwrap();
    for (slot, &id) in person.inventory.second.iter_mut().zip(items) {
        let [lo, hi] = id.to_le_bytes();
        *slot = ItemInfo([lo, hi, 1, 1]);
    }
    let effects = world.special_effects.as_mut().unwrap();
    effects.install_character_equipment(
        &mut seed.state,
        character,
        &table,
        &mut Default::default(),
    )?;
    for &item in items {
        let effect = table.record(u32::from(item))?.special_effect();
        assert!(effects.has_live_record((character, 0), u32::from(effect)));
    }
    Ok(())
}

// Use the kernel's empty tracks for the target cards. From the Yes press
// onward the full Items task owns both the effect and the return to the list.
fn confirm_heal(
    world: &mut World,
    mut flags: EventFlags,
    item: u16,
    selected: u8,
) -> io::Result<Interpreter> {
    let [lo, hi] = item.to_le_bytes();
    inventory(world).second[0] = ItemInfo([lo, hi, 2, 0]);
    flags.set(437, true);
    let seed = world.session_seed.as_ref().unwrap();
    let table = ItemParameters::parse(&seed.resources.item_parameters, 1024)?;
    let list = crate::message::window_items::CampItemsChild::start(
        &seed.state.people.get(1).unwrap().inventory,
        &table,
    )?;
    let facts = world.camp_item_actions(0, &flags)?;
    let mut child = kernel_child(world, &flags, 0)?;
    assert!(facts.can_use && child.selection.admitted());
    child.phase = CampUsePhase::Asking;
    child.ask.as_mut().unwrap().result = 0;
    child.selected = selected;
    let menu = &mut world.game_mode.menu;
    menu.page = super::super::game_mode::CampPage::Items;
    assert!(menu.start_items_child(list));
    assert!(menu.start_items_action(facts));
    menu.items_view.icons_armed = false;
    menu.items_action.as_mut().unwrap().use_source = Some(child.selection);
    menu.items_use = Some(child);
    menu.items_focus = Some(CampItemsFocus::Use);
    let mut scripts = Interpreter::new(flags, EngineRandom::from_seed(0));
    let pad = crate::pad::Ps2PadState {
        connected: true,
        held: crate::pad::confirm_button(),
        pressed: crate::pad::confirm_button(),
        ..Default::default()
    };
    world.run_camp_task(&mut scripts, pad, 0, 0, 1.)?;
    let menu = &world.game_mode.menu;
    assert_eq!(
        menu.items_use.as_ref().unwrap().phase,
        CampUsePhase::AskResult
    );
    assert!(menu.no_exit_shortcut);
    Ok(scripts)
}

fn complete_heal(world: &mut World, mut scripts: Interpreter) -> io::Result<()> {
    let effects = world.special_effects.clone();
    let sounds = world.audio_requests.len();
    world.run_camp_task(&mut scripts, Default::default(), 0, 0, 1.)?;
    let child = world.game_mode.menu.items_use.as_ref().unwrap();
    assert_eq!(child.phase, CampUsePhase::EffectVisible);
    assert_eq!(quantity(world, 0), 2);
    for slot in child.updated_slots() {
        let card = &child.cards[slot];
        assert_eq!(card.feedback, FEEDBACK_HP);
        assert_eq!(card.before_life, Some(card.admitted_life));
        assert_eq!(card.after_life.unwrap().hp, hp(world, card.character));
    }
    // Let both display timers expire without a skip, then run the list work.
    for _ in 0..55 {
        world.run_camp_task(&mut scripts, Default::default(), 0, 0, 1.)?;
    }
    assert_eq!(camp_sounds(world, sounds), vec![CampSound::UseItem.id()]);
    assert_eq!(world.special_effects, effects);
    assert_eq!(quantity(world, 0), 1);
    assert!(!scripts.flags.get(437));
    let menu = &mut world.game_mode.menu;
    assert!(menu.items_use.is_none() && menu.items_action.is_none());
    assert_eq!(menu.items_focus, Some(CampItemsFocus::List));
    assert!(menu.exit_shortcut());
    Ok(())
}

#[test]
fn herb_extract_on_jack_with_cornelias_wellness_and_power_stone() -> io::Result<()> {
    let (mut world, flags) = kernel_world([1, 45, 0, 0, 0])?;
    let people = &mut world.session_seed.as_mut().unwrap().state.people;
    people.get_mut(1).unwrap().prefix_mut()[4..8].copy_from_slice(&174i32.to_le_bytes());
    people.get_mut(45).unwrap().prefix_mut()[4..8].copy_from_slice(&155i32.to_le_bytes());
    set_hp(&mut world, 1, 1);
    set_hp(&mut world, 45, 155);
    install_gear(&mut world, 45, &[234, 634])?;
    let scripts = confirm_heal(&mut world, flags, 823, 0)?;
    complete_heal(&mut world, scripts)?;
    assert_eq!((hp(&world, 1), hp(&world, 45)), (91, 155));
    Ok(())
}

#[test]
fn herb_extract_heals_a_power_stone_wearer() -> io::Result<()> {
    let (mut world, flags) = kernel_world([1, 7, 0, 0, 0])?;
    install_gear(&mut world, 7, &[634])?;
    let scripts = confirm_heal(&mut world, flags, 823, 1)?;
    complete_heal(&mut world, scripts)?;
    assert_eq!((hp(&world, 1), hp(&world, 7)), (89, 179));
    Ok(())
}

#[test]
fn moon_stone_chip_with_a_full_hp_power_stone_wearer() -> io::Result<()> {
    let (mut world, flags) = kernel_world([1, 7, 0, 0, 0])?;
    install_gear(&mut world, 7, &[634])?;
    set_hp(&mut world, 7, 189);
    let scripts = confirm_heal(&mut world, flags, 827, 0)?;
    complete_heal(&mut world, scripts)?;
    assert_eq!((hp(&world, 1), hp(&world, 7)), (159, 189));
    Ok(())
}

#[test]
fn moon_stone_chip_heals_repeated_party_entries_in_order() -> io::Result<()> {
    let (mut world, flags) = kernel_world([1, 2, 1, 0, 0])?;
    set_hp(&mut world, 1, 1);
    let scripts = confirm_heal(&mut world, flags, 827, 0)?;
    complete_heal(&mut world, scripts)?;
    assert_eq!((hp(&world, 1), hp(&world, 2)), (141, 159));
    Ok(())
}

#[test]
fn all_target_recovery_writes_every_hp_at_once_and_an_outside_write_stays() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 2, 0, 0, 0])?;
    flags.set(437, true);
    let mut child = kernel_child(&world, &flags, 0)?;
    child.all = true;
    // The unowned cleanup Finish still refuses before any write.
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
    let mut random = EngineRandom::from_seed(0);
    assert!(
        world
            .apply_camp_use_field_effect(&mut child, &mut random)
            .is_err()
    );
    assert_eq!((hp(&world, 1), hp(&world, 2)), (89, 89));
    assert_eq!(world.special_effects, manager);
    world.special_effects.as_mut().unwrap().owners.clear();
    let sounds = world.audio_requests.len();
    // The work step's item effect writes both lives (89 + 90 = 179), then the
    // camp's UseItem sound (94) plays. The item is still there.
    world.apply_camp_use_field_effect(&mut child, &mut random)?;
    assert_eq!((hp(&world, 1), hp(&world, 2)), (179, 179));
    assert_eq!(camp_sounds(&world, sounds), vec![CampSound::UseItem.id()]);
    assert_eq!(child.phase, CampUsePhase::EffectVisible);
    assert_eq!(quantity(&world, 0), 2);
    // Another HP writer while the Use is on screen: there is no lock, so it
    // writes and nothing undoes either side.
    world.require_camp_use_write_access(Some(2), "test HP writer")?;
    set_hp(&mut world, 2, 5);
    let sounds = world.audio_requests.len();
    finish_use(&mut world, child, &mut flags)?;
    // The list's item data: possession (823, -1), flag 0x1B5 cleared.
    assert_eq!((hp(&world, 1), hp(&world, 2)), (179, 5));
    assert_eq!(quantity(&world, 0), 1);
    assert!(!flags.get(437));
    let warning = CampSound::Warning.id();
    assert!(!camp_sounds(&world, sounds).contains(&warning));
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    Ok(())
}

#[test]
fn set_item_data_removes_one_from_a_stack_that_changed_after_the_effect() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
    let mut child = kernel_child(&world, &flags, 0)?;
    world.apply_camp_use_field_effect(&mut child, &mut EngineRandom::from_seed(0))?;
    assert_eq!(hp(&world, 1), 179);
    // Whatever stack is there loses one item (possession (item, -1)); nothing
    // is undone and nothing warns.
    inventory(&mut world).second[0] = ItemInfo([0x37, 3, 3, 0]);
    // LastAsk Yes set the no-exit shortcut; the list's work step clears it.
    world.game_mode.menu.no_exit_shortcut = true;
    let sounds = world.audio_requests.len();
    finish_use(&mut world, child, &mut flags)?;
    assert_eq!((hp(&world, 1), quantity(&world, 0)), (179, 2));
    let warning = CampSound::Warning.id();
    assert!(!camp_sounds(&world, sounds).contains(&warning));
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    assert!(!world.game_mode.menu.no_exit_shortcut);
    Ok(())
}

#[test]
fn set_item_data_returns_before_removal_and_flag_437_for_a_kept_row() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
    flags.set(437, true);
    let mut child = kernel_child(&world, &flags, 0)?;
    // Item byte +15 bit 0x40 clear returns before the flag loop.
    child.selection.parameter[0x15] &= !0x40;
    world.apply_camp_use_field_effect(&mut child, &mut EngineRandom::from_seed(0))?;
    finish_use(&mut world, child, &mut flags)?;
    assert_eq!((hp(&world, 1), quantity(&world, 0)), (179, 2));
    assert!(flags.get(437));
    Ok(())
}

#[test]
fn set_item_data_deletes_the_whole_row_for_parameter_16_bit_10() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
    flags.set(437, true);
    let mut child = kernel_child(&world, &flags, 0)?;
    // Deletes the possession at the row index rather than setting it to -1.
    child.selection.parameter[0x16] |= 0x10;
    world.apply_camp_use_field_effect(&mut child, &mut EngineRandom::from_seed(0))?;
    finish_use(&mut world, child, &mut flags)?;
    assert!(inventory(&mut world).search(823, 0).is_none());
    assert!(!flags.get(437));
    Ok(())
}

#[test]
fn owner_change_keeps_the_applied_effect_and_the_unremoved_item() -> io::Result<()> {
    let (mut world, flags) = kernel_world([1, 0, 0, 0, 0])?;
    let mut child = kernel_child(&world, &flags, 0)?;
    world.apply_camp_use_field_effect(&mut child, &mut EngineRandom::from_seed(0))?;
    world.game_mode.menu.items_use = Some(child);
    world.game_mode.menu.items_focus = Some(CampItemsFocus::Use);
    world.cancel_camp_item_use_for_owner_change("test owner change")?;
    assert!(world.game_mode.menu.items_use.is_none());
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::Action)
    );
    assert_eq!((hp(&world, 1), quantity(&world, 0)), (179, 2));
    Ok(())
}

#[test]
fn tactics_book_learns_its_tactic_at_item_consume_effect() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
    let mut child = kernel_child(&world, &flags, 0)?;
    // Kind 6, mode 1 row with SE 0x9056 and value 5 (+8).
    let parameter = &mut child.selection.parameter;
    parameter[0x14] = 0x60;
    parameter[0x15] = (parameter[0x15] & !0x38) | (1 << 3);
    parameter[6..8].copy_from_slice(&0x9056u16.to_le_bytes());
    parameter[8..12].copy_from_slice(&5i32.to_le_bytes());
    parameter[0x18] = 5;
    assert!(!flags.get(0x3b6 + 5));
    let sounds = world.audio_requests.len();
    world.apply_camp_use_book(&mut child, &mut flags, 1.0)?;
    // The work step's SE 0x56 sets config flag 0x3B6+value at once, before the
    // list removes the book; then the grow sound (18) plays.
    assert!(flags.get(0x3b6 + 5));
    let seed_flags = &world.session_seed.as_ref().unwrap().state.flags;
    assert!(seed_flags.get(0x3b6 + 5));
    assert_eq!(quantity(&world, 0), 2);
    assert_eq!(camp_sounds(&world, sounds), vec![CampSound::GrowItem.id()]);
    assert!(child.order_get.is_some());
    finish_use(&mut world, child, &mut flags)?;
    assert!(flags.get(0x3b6 + 5));
    assert_eq!(quantity(&world, 0), 1);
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
        // LastAsk: Cross on No plays the camp's OK sound.
        let expected = if matches!(control, CancelControl::LastAskNo) {
            CampSound::Ok
        } else {
            CampSound::Cancel
        };
        assert_eq!(child.input(button, button, 0, 1.0), Some(expected));
        assert!(!child.has_hp_lease());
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
fn item_846_evasion_berry_is_a_field_only_grow_use_with_its_target_rule() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 2, 0, 0, 0])?;
    let state = &mut world.session_seed.as_mut().unwrap().state;
    state.people.get_mut(1).unwrap().inventory.second[0] = ItemInfo([0x4e, 3, 2, 0]);
    state.people.get_mut(1).unwrap().prefix_mut()[0x1c..0x1e].copy_from_slice(&40i16.to_le_bytes());
    // An evasion already at 999 makes character 2 an invalid target.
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
    world.game_mode.menu.items_use.as_mut().unwrap().phase = CampUsePhase::TargetDone;
    for _ in 0..2 {
        world.advance_camp_item_use(&mut flags, &mut random, 1.0)?;
    }
    assert_eq!((prefix_i16(&world, 1, 0x1c), quantity(&world, 0)), (42, 1));
    Ok(())
}

#[test]
fn battle_item_use_mode_follows_form_effect_and_target() {
    // The camp's battle item use.
    const NONE: u32 = u32::MAX;
    // Byte +0x15 bits 3..5 of 4 or 5: s3 = 2 for target -1, else 1.
    assert_eq!(battle_item_use_target_type(4, 0x9016, NONE), 2);
    assert_eq!(battle_item_use_target_type(5, 0x9016, 1), 1);
    assert_eq!(battle_item_use_target_type(5, 0x907c, 1), 1);
    // Any other form is 3; `andi v1, s4, 0xfff` == 0x7C makes it 4.
    assert_eq!(battle_item_use_target_type(0, 0x9016, 1), 3);
    assert_eq!(battle_item_use_target_type(0, 0x907c, 1), 4);
    assert_eq!(battle_item_use_target_type(3, 0xb07c, 0), 4);
    // Target -1 branches past the 0x7C test.
    assert_eq!(battle_item_use_target_type(0, 0x907c, NONE), 3);
    assert_eq!(battle_item_use_target_type(0, 0x9016, NONE), 3);
}

// The item party status cursor points and push, followed by the camp cursor's
// Run (points: two party cards and the enemy).
#[test]
fn use_target_cursor_follows_the_point_links() {
    use crate::pad::{DOWN, LEFT, RIGHT, UP};
    // One target at a time: Up/Down ring every point.
    assert_eq!(target_cursor_step(false, 3, Some(2), 0, 0, 0, UP), (2, 1));
    assert_eq!(target_cursor_step(false, 3, Some(2), 2, 0, 0, DOWN), (0, 1));
    // Left leads every other point to the enemy; Right does not.
    assert_eq!(target_cursor_step(false, 3, Some(2), 1, 0, 0, LEFT), (2, 1));
    assert_eq!(
        target_cursor_step(false, 3, Some(2), 1, 0, 0, RIGHT),
        (1, 0)
    );
    // On the enemy, a new Right returns to the saved point (id 2 = card 1) and
    // the links are skipped; with the saved point still 0 it plays Cursor and
    // the enemy's Right link leads to point 0 with a second Cursor.
    assert_eq!(
        target_cursor_step(false, 3, Some(2), 2, 2, RIGHT, RIGHT),
        (1, 1)
    );
    assert_eq!(
        target_cursor_step(false, 3, Some(2), 2, 0, RIGHT, RIGHT),
        (0, 2)
    );
    // A held Right (repeat word only) is not a press for the push handler.
    assert_eq!(
        target_cursor_step(false, 3, Some(2), 2, 2, 0, RIGHT),
        (0, 1)
    );
    // A one-card ring links the point to itself: Cursor, no move.
    assert_eq!(target_cursor_step(false, 1, None, 0, 0, 0, DOWN), (0, 1));
    // All targets: card 0 and the enemy, Down/Right there, Up/Left back.
    assert_eq!(target_cursor_step(true, 3, Some(2), 0, 0, 0, RIGHT), (2, 1));
    assert_eq!(target_cursor_step(true, 3, Some(2), 2, 0, 0, UP), (0, 1));
    assert_eq!(target_cursor_step(true, 3, Some(2), 0, 0, 0, UP), (0, 0));
    assert_eq!(target_cursor_step(true, 3, None, 0, 0, 0, DOWN), (0, 0));
}

// The card's push tests Cross before Circle, and so does LastAsk's.
#[test]
fn use_cross_wins_over_circle_in_the_same_run() -> io::Result<()> {
    let (world, flags) = kernel_world([1, 0, 0, 0, 0])?;
    let both = crate::pad::CROSS | crate::pad::CIRCLE;
    let mut child = kernel_child(&world, &flags, 0)?;
    child.phase = CampUsePhase::Selecting;
    child.ask = None;
    // The LastAsk Setup (136) and entry (92) the Cross path creates.
    child.geometry.tracks.push((136, empty_track()));
    child.geometry.tracks.push((92, empty_track()));
    assert!(child.cards[0].eligible);
    assert_eq!(child.input(both, both, 0, 1.0), Some(CampSound::Ok));
    assert_eq!(child.phase, CampUsePhase::Asking);
    let mut child = kernel_child(&world, &flags, 0)?;
    child.phase = CampUsePhase::Asking;
    // Cross on Yes: result 2, no sound (the no-exit shortcut).
    assert_eq!(child.input(both, both, 0, 1.0), None);
    assert_eq!(child.ask.as_ref().unwrap().result, 2);
    let mut child = kernel_child(&world, &flags, 0)?;
    child.phase = CampUsePhase::Asking;
    child.ask.as_mut().unwrap().yes = false;
    // Cross on No: result 1 with OK, not Circle's Cancel.
    assert_eq!(child.input(both, both, 0, 1.0), Some(CampSound::Ok));
    assert_eq!(child.ask.as_ref().unwrap().result, 1);
    Ok(())
}

// The list's item data, mode 4 in battle: a consumed row (+15 bit 0x40) ends
// the camp directly, plays OK and clears flag 0x1B5; a kept row returns early
// and Camp stays on the list.
#[test]
fn battle_set_item_data_ends_camp_only_for_a_consumed_row() -> io::Result<()> {
    use super::super::game_mode::CampRequest;
    for consumed in [true, false] {
        let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
        flags.set(437, true);
        world.game_mode.menu.no_exit_shortcut = true;
        let mut child = kernel_child(&world, &flags, 0)?;
        child.selection.battle = true;
        if !consumed {
            child.selection.parameter[0x15] &= !0x40;
        }
        let sounds = world.audio_requests.len();
        finish_use(&mut world, child, &mut flags)?;
        let ok = camp_sounds(&world, sounds).contains(&CampSound::Ok.id());
        assert_eq!(ok, consumed);
        assert_eq!(flags.get(437), !consumed);
        assert_eq!(
            world.game_mode.menu.request == Some(CampRequest::Exit),
            consumed
        );
        // No possession change in battle either way.
        assert_eq!(quantity(&world, 0), 2);
        assert!(!world.game_mode.menu.no_exit_shortcut);
        assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    }
    Ok(())
}

// Starting a cursor move: leaving a party point plays 0x106 on it and saves
// its id; reaching the enemy moves every card right: a party card's 0x10C,
// the enemy's 0x1F0.
#[test]
fn use_target_move_to_the_enemy_slides_every_card() -> io::Result<()> {
    let (world, flags) = kernel_world([1, 2, 3, 0, 0])?;
    let mut child = kernel_child(&world, &flags, 0)?;
    assert_eq!(child.cards.len(), 3);
    child.battle_targets = (0..3)
        .map(|slot| BattleCampTarget {
            actor: None,
            character: slot + 1,
            instance: 0,
            model_variant: 0,
            enemy: slot == 2,
        })
        .collect();
    // Only the party slide is loaded: the enemy card's 0x1F0 is left out.
    child.geometry.tracks = vec![(268, empty_track())];
    child.move_target_cursor(0, 2, 1.0);
    assert_eq!((child.selected, child.return_point), (2, 1));
    assert!(!child.cards[0].window.idle());
    assert!(!child.cards[1].window.idle());
    assert!(child.cards[2].window.idle());
    Ok(())
}
