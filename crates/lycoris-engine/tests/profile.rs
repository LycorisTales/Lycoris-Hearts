use lycoris_engine::{
    condition::{ConditionContext, check_condition},
    event_values::EventValues,
    flags::EventFlags,
    game_state::PersistentGameState,
    inventory::{
        ItemInfo, MAX_STACK, NORMAL_BANK_CAPACITY, PersonalInventory, SPECIAL_BANK_CAPACITY,
    },
    personal::PersonalData,
    profile::{self, ClockProfile, EVENT_FLAG_COUNT, GameProfile, InventoryRow},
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
fn the_config_flag_array_is_exactly_8192_bits() -> io::Result<()> {
    assert_eq!(EVENT_FLAG_COUNT, 8192);
    let mut flags = EventFlags::from_words([0; 256]);
    flags.set(EVENT_FLAG_COUNT - 1, true);
    assert!(flags.get(EVENT_FLAG_COUNT - 1));
    flags.set(EVENT_FLAG_COUNT, true);
    assert!(
        !flags.get(EVENT_FLAG_COUNT),
        "an index at 0x2000 writes nothing"
    );

    let mut profile = GameProfile::default();
    profile.flags.insert(EVENT_FLAG_COUNT - 1, true);
    assert!(profile.validate().is_ok());
    profile.flags.insert(EVENT_FLAG_COUNT, true);
    assert!(profile.validate().is_err());
    Ok(())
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
    // live at `cfg+0x10` and the globals at `cfg+0x410`.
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
        "character parameter 006 stores Money at character data+0x5C"
    );
    Ok(())
}

#[test]
fn a_stat_outside_its_accessors_clamp_is_corrected_and_reported() -> io::Result<()> {
    let mut state = PersistentGameState::blank()?;
    let mut profile = GameProfile::default();
    {
        let fields = &mut profile.characters.entry(2).or_default().fields;

        fields.insert("money", 500_000_000);

        fields.insert("emotion", -5000);
    }
    let report = profile.apply(&mut state)?;
    assert_eq!(report.corrections.len(), 2);
    let record = person(&state, 2)?;
    assert_eq!(record.money(), 99_999_999);
    let emotion = profile::field("emotion").ok_or_else(|| missing("emotion field"))?;
    assert_eq!(profile::read_personal_field(record, emotion), -1000);
    Ok(())
}

#[test]
fn a_read_only_field_is_refused_by_validation() -> io::Result<()> {
    let mut profile = GameProfile::default();
    profile
        .characters
        .entry(1)
        .or_default()
        .fields
        .insert("level", 12);
    let Err(error) = profile.validate() else {
        return Err(missing("a refusal for the read-only Level row"));
    };
    assert!(
        error.to_string().contains("character parameter 067"),
        "{error}"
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
fn a_flag_range_and_a_hex_value_parse() -> io::Result<()> {
    let text = "lycoris-profile 1\nflag 1750..1753 = 1\nvalue 0x11 = 0x2a\n";
    let profile = GameProfile::parse(text)?;
    assert_eq!(profile.flags.len(), 4);
    assert!(profile.flags.values().all(|value| *value));
    assert_eq!(profile.global_values.get(&17), Some(&42));
    Ok(())
}

#[test]
fn a_wrong_version_header_is_refused() {
    assert!(GameProfile::parse("lycoris-profile 2\n").is_err());
    assert!(GameProfile::parse("something-else 1\n").is_err());
    assert!(GameProfile::parse("").is_err());
}

#[test]
fn the_bank_predicate_is_the_item_tables_own_byte() -> io::Result<()> {
    let bytes = item_table(&[(2, 1, true, false), (823, 3, false, false)]);
    let table = ItemParameters::parse(&bytes, 1024)?;
    assert!(lycoris_engine::inventory::special_bank(&table, 2)?);
    assert!(!lycoris_engine::inventory::special_bank(&table, 823)?);
    Ok(())
}

#[test]
fn set_possession_item_reproduces_the_console_jack_rows() -> io::Result<()> {
    // Jack's console record: items 2 and 7 in the ten-entry special bank and
    // 823 x2, 832, 866, 867, 81, 338, 584, 586 in the hundred-entry normal
    // bank.
    let bytes = item_table(&[
        (2, 4, true, false),
        (7, 4, true, false),
        (823, 4, false, false),
        (832, 4, false, false),
        (81, 1, false, true),
        (338, 2, false, true),
    ]);
    let table = ItemParameters::parse(&bytes, 1024)?;
    let mut inventory = empty_inventory()?;
    for (item, count) in [(2, 1), (7, 1), (823, 2), (832, 1), (81, 1), (338, 1)] {
        assert_eq!(inventory.set_possession_item(&table, item, count)?, 0);
    }
    assert_eq!(inventory.first[0].item(), 2);
    assert_eq!(inventory.first[1].item(), 7);
    assert_eq!(inventory.second[0].item(), 823);
    assert_eq!(
        inventory.second[0].quantity(),
        2,
        "a stacking item counts up"
    );
    assert_eq!(inventory.second[1].item(), 832);
    assert_eq!(inventory.second[2].item(), 81);
    assert_eq!(inventory.special_count(), 2);
    assert_eq!(inventory.normal_count(), 4);
    assert_eq!(inventory.one_item_num(&table, 823)?, 2);
    Ok(())
}

#[test]
fn a_kind_zero_item_is_refused_with_its_own_count() -> io::Result<()> {
    let bytes = item_table(&[(9, 0, false, false)]);
    let table = ItemParameters::parse(&bytes, 1024)?;
    let mut inventory = empty_inventory()?;
    assert_eq!(inventory.set_possession_item(&table, 9, 3)?, -3);
    assert_eq!(inventory.normal_count(), 0);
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
fn an_individual_item_takes_one_entry_per_unit_and_fills_its_bank() -> io::Result<()> {
    let bytes = item_table(&[(81, 1, true, true)]);
    let table = ItemParameters::parse(&bytes, 1024)?;
    let mut inventory = empty_inventory()?;
    assert_eq!(
        inventory.set_possession_item(&table, 81, 12)?,
        -2,
        "a ten-entry bank takes ten and reports the two that did not fit"
    );
    assert_eq!(inventory.special_count(), SPECIAL_BANK_CAPACITY);
    assert!(inventory.first.iter().all(|entry| entry.quantity() == 1));
    Ok(())
}

#[test]
fn removing_an_individual_item_skips_the_equipped_entry() -> io::Result<()> {
    let bytes = item_table(&[(81, 1, false, true)]);
    let table = ItemParameters::parse(&bytes, 1024)?;
    let mut inventory = empty_inventory()?;
    inventory.set_possession_item(&table, 81, 3)?;
    inventory.second[0].set_flags(1);

    inventory.set_possession_item(&table, 81, -1)?;
    assert_eq!(inventory.normal_count(), 3);
    inventory.set_possession_item(&table, 81, -2)?;
    assert_eq!(inventory.normal_count(), 2);
    assert!(inventory.second[0].equipped(), "the equipped row survives");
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

#[test]
fn a_full_normal_bank_reports_what_did_not_fit() -> io::Result<()> {
    let rows: Vec<(u32, u8, bool, bool)> = (1..=(NORMAL_BANK_CAPACITY as u32 + 2))
        .map(|item| (item, 1u8, false, false))
        .collect();
    let bytes = item_table(&rows);
    let table = ItemParameters::parse(&bytes, 1024)?;
    let mut inventory = empty_inventory()?;
    for item in 1..=NORMAL_BANK_CAPACITY as u32 {
        assert_eq!(inventory.set_possession_item(&table, item, 1)?, 0);
    }
    assert_eq!(inventory.normal_count(), NORMAL_BANK_CAPACITY);
    assert_eq!(
        inventory.set_possession_item(&table, NORMAL_BANK_CAPACITY as u32 + 1, 4)?,
        -4,
        "a full bank returns the whole unplaced request"
    );
    Ok(())
}

#[test]
fn every_named_field_has_an_accessor_and_a_distinct_key() {
    let mut keys: Vec<&str> = profile::PERSONAL_FIELDS.iter().map(|f| f.key).collect();
    keys.sort_unstable();
    let count = keys.len();
    keys.dedup();
    assert_eq!(keys.len(), count, "field keys are unique");
    for field in profile::PERSONAL_FIELDS {
        assert!(!field.evidence.is_empty(), "{} has no evidence", field.key);
        assert!(
            field.offset < 0x84,
            "{} is inside CPersonalData's prefix",
            field.key
        );
        assert!(field.min <= field.max);
    }

    for (code, key) in profile::CHARA_PARA_CODE_FIELDS {
        assert!(
            *code < 75,
            "character parameter {code} is outside the table"
        );
        assert!(profile::field(key).is_some(), "{key} has no field row");
    }
    assert_eq!(
        profile::chara_para_code_field(6).map(|field| field.offset),
        Some(0x5c),
        "character parameter 006 is Money at character data+0x5C"
    );
    assert_eq!(
        profile::chara_para_code_field(72).map(|field| field.key),
        Some("field_11_bits34"),
        "character parameter 072 is the +0x11 bits 3-4 field condition 07 reads in event 800/2"
    );
}

#[test]
fn level_and_raw_ailment_use_distinct_native_personal_bytes() -> io::Result<()> {
    let mut state = PersistentGameState::blank()?;
    let record = state.people.get_mut(1).ok_or_else(|| missing("person1"))?;
    record.prefix_mut()[0x25] = 37;
    record.prefix_mut()[0x54] = 10;
    let level = profile::field("level").ok_or_else(|| missing("level field"))?;
    let ailment = profile::chara_para_code_field(12).ok_or_else(|| missing("ailment field"))?;
    assert_eq!(profile::read_personal_field(record, level), 37);
    assert_eq!(profile::read_personal_field(record, ailment), 10);
    assert_eq!(
        profile::chara_para_code_field(67).unwrap().offset,
        level.offset
    );
    assert_eq!(ailment.key, "ailment");
    assert!(level.read_only && ailment.read_only);
    Ok(())
}

#[test]
fn an_inventory_bank_larger_than_the_engines_is_refused() {
    let mut profile = GameProfile::default();
    profile.characters.entry(1).or_default().special_bank = Some(
        (0..SPECIAL_BANK_CAPACITY + 1)
            .map(|index| InventoryRow {
                item: index as u16 + 1,
                quantity: 1,
                flags: 0,
            })
            .collect(),
    );
    assert!(profile.validate().is_err());
}

#[test]
fn a_profile_flag_decides_a_corpus_branch() {
    let mut values = EventValues { global: [0; 256] };
    let mut draw = || 0u32;
    let mut decide = |flag: u32, word0: u64, set: bool| {
        let mut flags = EventFlags::from_words([0; 256]);
        if set {
            flags.set(flag, true);
        }
        let mut context = ConditionContext {
            flags: &flags,
            values: &mut values,
            slot: None,
            random: &mut draw,
        };
        let outcome = check_condition(1, word0, &mut context);
        (outcome.left, outcome.right, outcome.result)
    };
    assert_eq!(decide(4740, 0x0001_1284, false), (0, 0, true));
    assert_eq!(decide(4740, 0x0001_1284, true), (1, 0, false));
    assert_eq!(decide(4736, 0x0000_1280, false), (0, 0, true));
    assert_eq!(decide(4736, 0x0000_1280, true), (1, 0, false));
}

/// A native header-bit0 initializer mutates personal data during installation.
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
