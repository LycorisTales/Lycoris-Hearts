use super::*;
use crate::{
    checkpoint::WorldState,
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

fn kernel_world(party: [u16; 5]) -> io::Result<(World, EventFlags)> {
    let mut bytes = vec![0; ITEM_PARAMETER_BYTES];
    bytes[823 * 28..824 * 28].copy_from_slice(&ROW823);
    bytes[827 * 28..828 * 28].copy_from_slice(&ROW827);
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
        return_timer_bits: 0,
        result: 0,
        input_release: false,
        order_get: None,
        order_get_deleted: false,
        warning: None,
        warning_exit: None,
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
fn provider_stops_at_first_nonpositive_and_never_uses_fifth_config_entry() -> io::Result<()> {
    assert_eq!(
        CampUseProvider::from_native_entries(&[1, 0, 2, 3, 4])?.entries(),
        &[1]
    );
    assert_eq!(
        CampUseProvider::from_native_entries(&[1, -1, 2])?.entries(),
        &[1]
    );
    assert_eq!(
        CampUseProvider::from_native_entries(&[1, 2, 3, 4, 5])?.entries(),
        &[1, 2, 3, 4]
    );
    assert!(CampUseProvider::from_native_entries(&[305]).is_err());
    assert!(CampUseProvider::from_native_entries(&[1, 1]).is_err());
    Ok(())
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
fn admitted_target_becoming_full_still_uses_live_hp_at_yes_work() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
    let mut child = kernel_child(&world, &flags, 0)?;
    assert!(child.cards[0].eligible);
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .prefix_mut()[..4]
        .copy_from_slice(&189i32.to_le_bytes());
    world.apply_camp_use_recovery(&mut child, &flags)?;
    assert_eq!(hp(&world, 1), 189);
    assert_eq!(child.applied.as_ref().unwrap().patches[0].before, 189);
    child.phase = CampUsePhase::ConsumePending;
    assert!(world.consume_camp_use(&mut child, &mut flags)?);
    assert_eq!(quantity(&world, 0), 1);
    Ok(())
}
#[test]
fn recovery_and_count1_commit_are_distinct_checkpointed_work_calls() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
    flags.set(437, true);
    world.game_mode.menu.items_use = Some(kernel_child(&world, &flags, 0)?);
    world.game_mode.menu.items_focus = Some(CampItemsFocus::Use);
    world.advance_camp_item_use(&mut flags, 1.0)?;
    assert_eq!((hp(&world, 1), quantity(&world, 0)), (179, 2));
    let child = world.game_mode.menu.items_use.as_ref().unwrap();
    assert_eq!(child.phase, CampUsePhase::EffectVisible);
    assert_eq!(child.cards[0].feedback, 0x10);
    assert!(flags.get(437));
    let cut = WorldState::capture(&world);
    for run in 0..2 {
        let child = world.game_mode.menu.items_use.as_mut().unwrap();
        if run == 0 {
            child.phase = CampUsePhase::TargetDone;
        }
        world.advance_camp_item_use(&mut flags, 1.0)?;
        if run == 0 {
            assert_eq!(quantity(&world, 0), 2);
        }
    }
    assert_eq!((hp(&world, 1), quantity(&world, 0)), (179, 1));
    assert!(!flags.get(437));
    cut.restore(&mut world)?;
    flags = world.session_seed.as_ref().unwrap().state.flags.clone();
    assert_eq!((hp(&world, 1), quantity(&world, 0)), (179, 2));
    let mut child = world.game_mode.menu.items_use.take().unwrap();
    world.apply_camp_use_recovery(&mut child, &flags)?; // idempotent token, never heals twice
    assert_eq!(hp(&world, 1), 179);
    child.phase = CampUsePhase::ConsumePending;
    assert!(world.consume_camp_use(&mut child, &mut flags)?);
    assert!(world.consume_camp_use(&mut child, &mut flags)?);
    assert_eq!(quantity(&world, 0), 1);
    Ok(())
}
#[test]
fn selected_identity_and_current_first_stack_bind_removal_without_clobbering_other_edits()
-> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
    let inv = &mut world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .inventory;
    inv.second[0] = ItemInfo([0x37, 3, 5, 0]);
    inv.second[1] = ItemInfo([0x37, 3, 2, 0]);
    let mut child = kernel_child(&world, &flags, 1)?;
    world.apply_camp_use_recovery(&mut child, &flags)?;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .inventory
        .second[2] = ItemInfo([1, 0, 3, 0]);
    child.phase = CampUsePhase::ConsumePending;
    assert!(world.consume_camp_use(&mut child, &mut flags)?);
    assert_eq!(
        (
            quantity(&world, 0),
            quantity(&world, 1),
            quantity(&world, 2)
        ),
        (4, 2, 3)
    );
    Ok(())
}
#[test]
fn stale_row_rolls_back_only_owned_hp_and_writer_guard_prevents_aba() -> io::Result<()> {
    let (mut world, mut flags) = kernel_world([1, 0, 0, 0, 0])?;
    let mut child = kernel_child(&world, &flags, 0)?;
    world.apply_camp_use_recovery(&mut child, &flags)?;
    let person = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap();
    person.prefix_mut()[0x54] = 7;
    person.inventory.second[0].set_flags(4);
    child.phase = CampUsePhase::ConsumePending;
    assert!(!world.consume_camp_use(&mut child, &mut flags)?);
    assert_eq!((hp(&world, 1), quantity(&world, 0)), (89, 2));
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .prefix()[0x54],
        7
    );
    assert_eq!(child.phase, CampUsePhase::RolledBack);
    world.rollback_camp_use(&mut child)?;
    assert_eq!(hp(&world, 1), 89);
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .inventory
        .second[0]
        .set_flags(0);
    let mut child = kernel_child(&world, &flags, 0)?;
    world.apply_camp_use_recovery(&mut child, &flags)?;
    world.game_mode.menu.items_use = Some(child);
    world.require_camp_use_write_access(Some(1), "test writer")?;
    assert_eq!(hp(&world, 1), 89); // writer sees restored HP, before its own write
    assert_eq!(
        world.game_mode.menu.items_use.as_ref().unwrap().phase,
        CampUsePhase::RolledBack
    );
    Ok(())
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
        world.advance_camp_item_use(&mut flags, 1.0)?;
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
            world.advance_camp_item_use(&mut flags, 1.0)?;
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
                world.advance_camp_item_use(&mut flags, 1.0)?;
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

// These are source-qualified kernel/PAF fixtures. Their explicit roster and
// inventory are not described as a FreshR1 initializer or an ordinary-pad grant.
fn actual_usa_source_world(party: [u16; 5]) -> io::Result<(World, EventFlags)> {
    use lycoris_formats::{paf, source};
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?;
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)
        .map_err(|e| io::Error::other(e.to_string()))?;
    let archive = paf::read_archive(source.as_ref(), 5, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("original PAF5 missing"))?;
    let layout = CampCursorLayout::load(&archive)?;
    let disk = lycoris_core::DiskIndex(23);
    let encoded = source.read_range(disk, 0, source.size(disk)?)?;
    let mut decoded = lycoris_formats::slz::decode_chain(&encoded, 1024 * 1024, 1)?;
    let table = decoded
        .pop()
        .ok_or_else(|| io::Error::other("original USA item table missing"))?;
    assert_eq!(
        Sha256::digest_hex(&table),
        "5d9532403c20e18d4a793efd952609cbc631fa5cb130c08535abb8558c8586a8"
    );
    assert_eq!(&table[823 * 28..824 * 28], &ROW823);
    assert_eq!(&table[827 * 28..828 * 28], &ROW827);
    let (mut world, flags) = kernel_world(party)?;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .resources
        .item_parameters = Arc::from(table);
    world.camp_cursor_layout = Some(Arc::new(layout));
    Ok((world, flags))
}
fn open_source_use(world: &mut World, flags: &EventFlags) -> io::Result<()> {
    let facts = world.camp_item_actions(0, flags)?;
    let mut action = super::super::game_mode::CampItemsAction::new(facts);
    action.use_source = Some(world.capture_camp_use_selection(0, flags)?);
    world.game_mode.menu.items_action = Some(action);
    assert!(world.start_camp_item_use(flags, 1.0)?);
    let child = world.game_mode.menu.items_use.as_mut().unwrap();
    child.input(0, 0, 0, 1.0);
    for _ in 0..36 {
        child.run_primitives(1.0);
        child.run_windows(1.0);
    }
    assert!(child.windows_idle());
    Ok(())
}
fn open_source_lastask(world: &mut World) {
    let child = world.game_mode.menu.items_use.as_mut().unwrap();
    assert_eq!(
        child.input(crate::pad::CROSS, crate::pad::CROSS, 0, 1.0),
        Some(CampSound::Ok)
    );
    child.input(0, 0, 0, 1.0);
    for _ in 0..12 {
        child.run_primitives(1.0);
        child.run_windows(1.0);
    }
    assert_eq!(child.phase, CampUsePhase::Asking);
    assert!(
        child.ask.as_ref().unwrap().yes,
        "Target40A42C zero+E8 selects native userdata1/Yes"
    );
}
fn advance_source_use(world: &mut World, flags: &mut EventFlags, runs: usize) -> io::Result<()> {
    for _ in 0..runs {
        if let Some(child) = world.game_mode.menu.items_use.as_mut() {
            child.run_primitives(1.0);
            child.run_windows(1.0);
        }
        world.advance_camp_item_use(flags, 1.0)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires actual original USA PAF5; missing source is an error when explicitly run"]
fn actual_usa_target_entry_invalid_warning_lastask_and_recovery_fx() -> io::Result<()> {
    let (mut world, flags) = actual_usa_source_world([1, 2, 0, 0, 0])?;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap()
        .prefix_mut()[..4]
        .copy_from_slice(&189i32.to_le_bytes());
    open_source_use(&mut world, &flags)?;
    let child = world.game_mode.menu.items_use.as_mut().unwrap();
    assert_eq!(child.cards.len(), 2);
    assert_eq!(
        child.input(crate::pad::DOWN, crate::pad::DOWN, crate::pad::DOWN, 1.0),
        Some(CampSound::Cursor)
    );
    for _ in 0..8 {
        child.run_primitives(1.0);
        child.run_windows(1.0);
    }
    assert_eq!(
        child.input(crate::pad::CROSS, crate::pad::CROSS, 0, 1.0),
        Some(CampSound::Warning)
    );
    assert!(child.ask.is_none());
    child.input(crate::pad::UP, crate::pad::UP, crate::pad::UP, 1.0);
    for _ in 0..8 {
        child.run_primitives(1.0);
        child.run_windows(1.0);
    }
    assert_eq!(
        child
            .point_object(CampCursorPoint::ItemsUseCard(0), false)
            .unwrap()
            .target(),
        Some([-65, -127])
    );
    assert_eq!(
        child
            .point_object(CampCursorPoint::ItemsUseCard(0), true)
            .unwrap()
            .target(),
        Some([42, -127])
    );
    assert_eq!(child.fx_anchor(0, false), Some([106, -187]));
    open_source_lastask(&mut world);
    assert_eq!(
        world.game_mode.menu.items_use.as_mut().unwrap().input(
            crate::pad::CROSS,
            crate::pad::CROSS,
            0,
            1.0
        ),
        Some(CampSound::GrowItem)
    );
    let mut flags = flags;
    world.advance_camp_item_use(&mut flags, 1.0)?;
    let child = world.game_mode.menu.items_use.as_ref().unwrap();
    let fx = child.fx_pose().unwrap().evaluate(0.0, [0, 0]);
    assert_eq!(fx.primitives[0].size, Some([41, 40]));
    assert_eq!(fx.primitives[0].source_uv, Some([352, 0]));
    assert_eq!(
        (hp(&world, 1), hp(&world, 2), quantity(&world, 0)),
        (179, 189, 2)
    );
    Ok(())
}

#[test]
#[ignore = "requires actual original USA PAF5/items823; missing source is an error when explicitly run"]
fn actual_usa_target_circle_lastask_circle_and_no_never_publish_recovery_or_consume()
-> io::Result<()> {
    let (mut world, mut flags) = actual_usa_source_world([1, 0, 0, 0, 0])?;
    flags.set(437, true);
    let before = world.session_seed.as_ref().unwrap().state.clone();
    let before_flags = flags.clone();
    let manager = world.special_effects.clone();
    for control in [
        CancelControl::TargetCircle,
        CancelControl::LastAskCircle,
        CancelControl::LastAskNo,
    ] {
        open_source_use(&mut world, &flags)?;
        if !matches!(control, CancelControl::TargetCircle) {
            open_source_lastask(&mut world);
        }
        let child = world.game_mode.menu.items_use.as_mut().unwrap();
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
        assert!(child.applied.is_none());
        assert!(child.fx_pose().is_none());
        assert_eq!(world.session_seed.as_ref().unwrap().state, before);
        world.advance_camp_item_use(&mut flags, 1.0)?;
        if !matches!(control, CancelControl::TargetCircle) {
            let child = world.game_mode.menu.items_use.as_ref().unwrap();
            assert_eq!(child.phase, CampUsePhase::Selecting);
            assert_eq!(child.ask.as_ref().unwrap().result, 1);
        }
        advance_source_use(&mut world, &mut flags, 14)?;
        assert_eq!(world.session_seed.as_ref().unwrap().state, before);
        assert_eq!(flags, before_flags);
        assert_eq!(world.special_effects, manager);
        assert_eq!((hp(&world, 1), quantity(&world, 0)), (89, 2));
        if !matches!(control, CancelControl::TargetCircle) {
            let child = world.game_mode.menu.items_use.as_mut().unwrap();
            assert!(child.windows_idle());
            assert!(!child.has_hp_lease());
            assert!(child.cards.iter().all(|card| card.feedback == 0));
            child.input(0, 0, 0, 1.0);
            assert_eq!(
                child.input(crate::pad::CIRCLE, crate::pad::CIRCLE, 0, 1.0),
                Some(CampSound::Cancel)
            );
            advance_source_use(&mut world, &mut flags, 14)?;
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

#[test]
#[ignore = "requires actual original USA PAF5/item827; missing source is an error when explicitly run"]
fn actual_usa_827_admits_full_and_state10_all_targets_but_consumes_only_one() -> io::Result<()> {
    let (mut world, mut flags) = actual_usa_source_world([1, 2, 3, 0, 4])?;
    let seed = world.session_seed.as_mut().unwrap();
    seed.state.people.get_mut(1).unwrap().inventory.second[0] = ItemInfo([0x3b, 3, 2, 0]);
    seed.state.people.get_mut(2).unwrap().prefix_mut()[..4].copy_from_slice(&189i32.to_le_bytes());
    let prefix = seed.state.people.get_mut(3).unwrap().prefix_mut();
    prefix[..4].copy_from_slice(&0i32.to_le_bytes());
    prefix[0x54] = 10;
    flags.set(437, true);
    let before = world.session_seed.as_ref().unwrap().state.clone();
    let before_flags = flags.clone();
    let manager = world.special_effects.clone();
    open_source_use(&mut world, &flags)?;
    let child = world.game_mode.menu.items_use.as_ref().unwrap();
    assert_eq!(
        (
            child.selection.row.raw.item(),
            child.selection.amount(),
            child.selection.mode()
        ),
        (827, 70, 4)
    );
    assert!(
        child.all,
        "all must derive from source827 mode4, without manually overriding child.all"
    );
    assert_eq!(child.provider.entries(), &[1, 2, 3]);
    assert_eq!(
        child.cards.iter().map(|c| c.eligible).collect::<Vec<_>>(),
        vec![true, false, false]
    );
    assert_eq!(child.cursor_point(), Some(CampCursorPoint::ItemsUseAll));
    assert!(
        child
            .point_object(CampCursorPoint::ItemsUseAll, false)
            .is_some()
    );
    open_source_lastask(&mut world);
    assert_eq!(world.session_seed.as_ref().unwrap().state, before);
    assert_eq!(flags, before_flags);
    let child = world.game_mode.menu.items_use.as_mut().unwrap();
    assert_eq!(
        child.input(crate::pad::CROSS, crate::pad::CROSS, 0, 1.0),
        Some(CampSound::GrowItem)
    );
    assert_eq!(child.phase, CampUsePhase::AskResult);
    assert!(!child.has_hp_lease());
    assert_eq!(
        world.session_seed.as_ref().unwrap().state,
        before,
        "Yes input itself must not apply B1"
    );
    world.advance_camp_item_use(&mut flags, 1.0)?;
    let child = world.game_mode.menu.items_use.as_ref().unwrap();
    assert_eq!(child.phase, CampUsePhase::EffectVisible);
    assert!(child.has_hp_lease());
    assert_eq!(
        child
            .applied
            .as_ref()
            .unwrap()
            .patches
            .iter()
            .map(|p| (p.character, p.before, p.after))
            .collect::<Vec<_>>(),
        vec![(1, 89, 159), (2, 189, 189), (3, 0, 70)]
    );
    assert!(child.cards.iter().all(|card| card.feedback == 0x10));
    assert_eq!(
        (
            hp(&world, 1),
            hp(&world, 2),
            hp(&world, 3),
            quantity(&world, 0)
        ),
        (159, 189, 70, 2)
    );
    for character in [1, 2, 3] {
        assert_eq!(
            &world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(character)
                .unwrap()
                .prefix()[4..],
            &before.people.get(character).unwrap().prefix()[4..],
            "9016 must preserve life state54, including target3 state10"
        );
    }
    assert_eq!(world.special_effects, manager);
    assert_eq!(flags, before_flags);
    advance_source_use(&mut world, &mut flags, 16)?;
    assert_eq!(
        world.game_mode.menu.items_use.as_ref().unwrap().phase,
        CampUsePhase::EffectVisible
    );
    advance_source_use(&mut world, &mut flags, 1)?;
    assert_eq!(
        world.game_mode.menu.items_use.as_ref().unwrap().phase,
        CampUsePhase::ReturnVisible
    );
    advance_source_use(&mut world, &mut flags, 29)?;
    assert_eq!(
        world.game_mode.menu.items_use.as_ref().unwrap().phase,
        CampUsePhase::ReturnVisible
    );
    advance_source_use(&mut world, &mut flags, 1)?;
    assert_eq!(
        world.game_mode.menu.items_use.as_ref().unwrap().phase,
        CampUsePhase::TargetDone
    );
    assert_eq!(quantity(&world, 0), 2);
    world.advance_camp_item_use(&mut flags, 1.0)?;
    assert_eq!(
        world.game_mode.menu.items_use.as_ref().unwrap().phase,
        CampUsePhase::ConsumePending
    );
    let action = world.game_mode.menu.items_action.unwrap();
    assert_eq!((action.result, action.count), (4, 1));
    assert_eq!(quantity(&world, 0), 2);
    world.advance_camp_item_use(&mut flags, 1.0)?;
    assert_eq!(
        (
            hp(&world, 1),
            hp(&world, 2),
            hp(&world, 3),
            quantity(&world, 0)
        ),
        (159, 189, 70, 1)
    );
    assert!(!flags.get(437));
    advance_source_use(&mut world, &mut flags, 14)?;
    assert!(world.game_mode.menu.items_use.is_none());
    assert_eq!(
        quantity(&world, 0),
        1,
        "completed Work must never consume a second item"
    );
    // Same exact source827 and source PAF owner, now an all-invalid roster:
    // full1/full2/state10 must warn without even allocating LastAsk.
    let (mut invalid, invalid_flags) = kernel_world([1, 2, 3, 0, 4])?;
    invalid
        .session_seed
        .as_mut()
        .unwrap()
        .resources
        .item_parameters = world
        .session_seed
        .as_ref()
        .unwrap()
        .resources
        .item_parameters
        .clone();
    invalid.camp_cursor_layout = world.camp_cursor_layout.clone();
    let state = &mut invalid.session_seed.as_mut().unwrap().state;
    state.people.get_mut(1).unwrap().inventory.second[0] = ItemInfo([0x3b, 3, 2, 0]);
    for character in [1, 2] {
        state.people.get_mut(character).unwrap().prefix_mut()[..4]
            .copy_from_slice(&189i32.to_le_bytes());
    }
    state.people.get_mut(3).unwrap().prefix_mut()[0x54] = 10;
    let invalid_before = state.clone();
    open_source_use(&mut invalid, &invalid_flags)?;
    let child = invalid.game_mode.menu.items_use.as_mut().unwrap();
    assert!(child.all);
    assert!(child.cards.iter().all(|card| !card.eligible));
    assert_eq!(
        child.input(crate::pad::CROSS, crate::pad::CROSS, 0, 1.0),
        Some(CampSound::Warning)
    );
    assert!(child.ask.is_none());
    assert!(child.applied.is_none());
    assert!(child.fx_pose().is_none());
    assert_eq!(invalid.session_seed.as_ref().unwrap().state, invalid_before);
    Ok(())
}
