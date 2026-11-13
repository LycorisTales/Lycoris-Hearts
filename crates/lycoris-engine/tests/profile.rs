use lycoris_engine::{
    game_state::PersistentGameState,
    inventory::{ItemInfo, MAX_STACK, PersonalInventory},
    personal::PersonalData,
    profile::{ClockProfile, GameProfile},
};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

fn missing(what: &str) -> io::Error {
    io::Error::other(format!("test fixture has no {what}"))
}

fn item_table(rows: &[(u32, u8, bool, bool)]) -> Vec<u8> {
    let mut bytes = vec![0u8; 1024 * 28];
    for &(item, kind, special, individual) in rows {
        let at = item as usize * 28;
        bytes[at + 0x14] = kind << 4;
        bytes[at + 0x15] = u8::from(special);
        bytes[at + 0x16] = if individual { 0x10 } else { 0 } | 8;
    }
    bytes
}

fn empty_inventory() -> io::Result<PersonalInventory> {
    PersonalInventory::from_personal_bytes(&[0u8; 0x23c])
}

fn person(state: &PersistentGameState, id: u32) -> io::Result<&PersonalData> {
    state
        .people
        .get(id)
        .ok_or_else(|| missing("personal record"))
}

#[test]
fn applying_a_profile_writes_the_config_bytes_the_engine_reads() -> io::Result<()> {
    let mut state = PersistentGameState::blank()?;
    let mut profile = GameProfile {
        note: "audit".to_owned(),
        current_character: Some(7),
        party: Some([7, 1, 0, 0, 0]),
        clock: Some(ClockProfile {
            counters: [8_424_000, 5],
            selected: 1,
            running: [true, false],
            enabled: true,
        }),
        ..GameProfile::default()
    };
    profile.flags.insert(1750, true);
    profile.flags.insert(1751, false);
    profile.global_values.insert(17, 1);
    profile
        .characters
        .entry(1)
        .or_default()
        .fields
        .insert("money", 100);

    let report = profile.apply(&mut state)?;
    assert_eq!(report.flags_set, 1);
    assert_eq!(report.flags_cleared, 1);
    assert_eq!(report.global_values_written, 1);
    assert_eq!(report.fields_written, 1);
    assert!(report.corrections.is_empty());

    assert_eq!(state.config.current_character(), 7);
    assert_eq!(state.config.party(), [7, 1, 0, 0, 0]);
    // The typed flag/value copies and the config bytes must agree: the flags
    // live at config byte 0x10 and the globals at 0x410.
    let bytes = state.config.bytes();
    let word =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    assert!(state.flags.get(1750));
    assert_eq!(word(0x10 + (1750 / 32) * 4) >> (1750 % 32) & 1, 1);
    assert_eq!(word(0x410 + 17 * 4), 1);
    assert_eq!(state.config.world_clock().counters, [8_424_000, 5]);
    assert_eq!(
        person(&state, 1)?.money(),
        100,
        "character parameter 006 stores Money in the character record's word at 0x5C"
    );
    Ok(())
}

#[test]
fn the_profile_text_format_round_trips() -> io::Result<()> {
    let mut state = PersistentGameState::blank()?;
    state.config.set_current_character(1);
    state.config.set_party([1, 92, 0, 0, 0]);
    state.flags.set(928, true);
    state.flags.set(8191, true);
    state.global_values[17] = 1;
    {
        let jack = state.people.get_mut(1).ok_or_else(|| missing("Jack"))?;
        jack.set_money(100);
        jack.inventory.first[0] = ItemInfo([2, 0, 1, 0]);
        jack.inventory.second[0] = ItemInfo([0x51, 0, 1, 1]);
    }
    let flags = state.flags.clone();
    let values = state.global_values;
    state.update_script_domains(&flags, values);

    let captured = GameProfile::capture(&state);
    let text = captured.to_text();
    assert!(text.starts_with("lycoris-profile 1\n"));
    let parsed = GameProfile::parse(&text)?;
    assert_eq!(parsed, captured);

    // Applying the captured profile to a blank state reproduces the same
    // flags, values, party and inventory rows.
    let mut rebuilt = PersistentGameState::blank()?;
    parsed.apply(&mut rebuilt)?;
    assert_eq!(rebuilt.config.party(), [1, 92, 0, 0, 0]);
    assert!(rebuilt.flags.get(928) && rebuilt.flags.get(8191));
    assert_eq!(rebuilt.global_values[17], 1);
    let record = person(&rebuilt, 1)?;
    assert_eq!(record.money(), 100);
    assert_eq!(record.inventory.first[0].item(), 2);
    assert_eq!(record.inventory.second[0].item(), 0x51);
    assert!(record.inventory.second[0].equipped());
    Ok(())
}

#[test]
fn a_stack_stops_at_ninety_nine_and_reports_the_overflow() -> io::Result<()> {
    let bytes = item_table(&[(823, 4, false, false)]);
    let table = ItemParameters::parse(&bytes, 1024)?;
    let mut inventory = empty_inventory()?;
    assert_eq!(inventory.set_possession_item(&table, 823, 95)?, 0);
    assert_eq!(
        inventory.set_possession_item(&table, 823, 10)?,
        -6,
        "95 + 10 clamps to 99 and reports the six that did not fit"
    );
    assert_eq!(inventory.second[0].quantity(), MAX_STACK as u8);
    Ok(())
}

#[test]
fn delete_possession_item_indexes_across_both_bank_sentinels() -> io::Result<()> {
    let bytes = item_table(&[
        (2, 4, true, false),
        (7, 4, true, false),
        (823, 4, false, false),
        (832, 4, false, false),
    ]);
    let table = ItemParameters::parse(&bytes, 1024)?;
    let mut inventory = empty_inventory()?;
    for item in [2, 7, 823, 832] {
        inventory.set_possession_item(&table, item, 1)?;
    }
    assert_eq!(inventory.search(832, 0).map(|(index, _)| index), Some(3));
    assert!(
        inventory.delete_possession_item(2),
        "logical index 2 is 823"
    );
    assert_eq!(inventory.second[0].item(), 832);
    assert_eq!(inventory.normal_count(), 1);
    assert_eq!(inventory.first[0].item(), 2);
    assert!(!inventory.delete_possession_item(9), "past the last entry");
    Ok(())
}

/// A header bit 0 initializer mutates personal data during installation.
/// This covers both a yield into ordinary Run and an entry ending immediately;
/// neither may discard its prologue or replay its grants a second time.
#[test]
fn title_initializer_keeps_personal_writes_from_its_immediate_entry() -> io::Result<()> {
    use crate::common;
    use lycoris_core::GameBuild;
    use lycoris_engine::profile_init::run_title_initializer;
    use std::sync::Arc;

    for yields in [false, true] {
        let mut state = PersistentGameState::blank()?;
        state.config.set_current_character(1);
        let mut words = vec![
            1,
            0,
            common::header(0x15, 1, 1, true),
            1,
            common::header(0x19, 1, 0, true),
            823 | (2 << 16),
            common::header(0x14, 3, 0, true),
            0x0000_0f20,
            0x0600_0000,
            100,
            common::header(0x10, 1, 0, !yields),
            146 | 0x10000,
            0,
        ];
        if yields {
            // The resumed slot must retain its default character and existing
            // inventory instead of restarting the opening grant.
            words.pop();
            words.extend([common::header(0x19, 1, 0, true), 823 | (1 << 16), 0]);
        }
        let items: Arc<[u8]> = Arc::from(item_table(&[(823, 4, false, false)]));
        let report = run_title_initializer(
            &mut state,
            Arc::clone(&items),
            Arc::from(common::evd(&words)),
            GameBuild::Usa,
        )?;
        assert!(report.finished);
        // RunReport.active lists slots visited at the start of a Run. A
        // resumed entry ends during that Run; the following empty Run is the
        // initializer's completion observation. Immediate completion needs
        // neither call. This is host report accounting, not a second grant.
        assert_eq!(report.ticks, if yields { 2 } else { 0 });
        assert_eq!(report.inventory_add, if yields { 2 } else { 1 });
        assert_eq!(report.parameter_writes, 1);
        let table = ItemParameters::parse(&items, 1024)?;
        assert_eq!(
            person(&state, 1)?.inventory.one_item_num(&table, 823)?,
            if yields { 3 } else { 2 }
        );
        assert_eq!(person(&state, 1)?.money(), 100);
        assert!(state.flags.get(146));
        assert_ne!(state.config.bytes()[0x10 + 146 / 8] & (1 << (146 % 8)), 0);
        assert_eq!(state.global_values[17], if yields { 1 } else { 2 });
    }
    Ok(())
}
