use super::*;
use crate::{game_state::ConfigState, personal::PersonalStore};

#[test]
fn native_save_normalizes_copied_bonuses_without_clamping_original_hp() -> io::Result<()> {
    let mut config = ConfigState::cleared()?;
    config.set_current_character(1);
    config.set_party([1, 2, 0, 0, 0]);
    let mut state = PersistentGameState {
        flags: config.flags(),
        global_values: config.global_values(),
        config,
        people: PersonalStore::cleared()?,
        kh2_abilities: Default::default(),
        kh2_mp: None,
        kh2_shortcuts: Default::default(),
    };
    state.set_hero_speed_setting(9);
    state.set_config_event_flag(454, true);
    state.set_config_event_flag(458, true);
    let person = state.people.get_mut(1).unwrap();
    person.prefix_mut()[..4].copy_from_slice(&999i32.to_le_bytes());
    person.prefix_mut()[4..8].copy_from_slice(&10i32.to_le_bytes());
    person.prefix_mut()[8..12].copy_from_slice(&20i32.to_le_bytes());
    person.prefix_mut()[0x25] = 52;
    person.set_armor_model(17);
    for bonus in [0x16, 0x1a, 0x1e, 0x22] {
        person.prefix_mut()[bonus..bonus + 2].copy_from_slice(&42u16.to_le_bytes());
    }
    let before = state.people.get(1).unwrap().to_bytes();
    let metadata = NativeSaveMetadata {
        slot: 3,
        playtime: 380611,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 9,
            day: 27,
            hour: 17,
            minute: 29,
            second: 0,
        },
        bgm_bank: 2,
        bgm_bank2_track: 328,
        place: None,
    };
    let mut random = 0x12345678;
    let encoded = encode(&state, &metadata, &mut random, SaveEncoding::Native)?;
    let decoded = save::TitleSave::decode(&encoded)?;
    let bytes = decoded.bytes();
    assert_eq!(&bytes[0x560..0x564], &[0; 4]);
    assert_eq!(&bytes[0x8d0..0x8d4], &[2, 0, 72, 1]);
    assert_eq!(bytes[0x5a], 0x81);
    assert_eq!(bytes[0x5b], 52);
    assert_eq!(&bytes[0x5c..0x60], &0x11000001u32.to_le_bytes());
    assert!(
        bytes[save::PERSONAL_OFFSET..save::PERSONAL_OFFSET + save::PERSONAL_STRIDE]
            .iter()
            .all(|b| *b == 0)
    );
    let person = &bytes[save::PERSONAL_OFFSET + save::PERSONAL_STRIDE..][..save::PERSONAL_STRIDE];
    assert_eq!(&person[..4], &999i32.to_le_bytes());
    assert_eq!(&person[8..12], &[0; 4]);
    for bonus in [0x16, 0x1a, 0x1e, 0x22] {
        assert_eq!(&person[bonus..bonus + 2], &[0; 2]);
    }
    assert_eq!(state.people.get(1).unwrap().to_bytes(), before);
    assert_eq!(state.global_values[52], 9);
    assert_eq!(random, 0xc5b96fcb);
    Ok(())
}

/// The save list's place (header 0x58) is the config's own unless the
/// metadata names one: a camp save (mod feature `camp-save`) names 0,
/// "Other", and its config keeps event value 60.
#[test]
fn place_override_writes_only_the_header() -> io::Result<()> {
    let mut state = PersistentGameState::blank()?;
    state.config.set_current_character(1);
    state.config.set_party([1, 0, 0, 0, 0]);
    let mut values = state.global_values;
    values[60] = 0x0002_0011;
    let flags = state.flags.clone();
    state.update_script_domains(&flags, values);
    let mut metadata = NativeSaveMetadata {
        slot: 1,
        playtime: 1,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 11,
            day: 12,
            hour: 0,
            minute: 0,
            second: 0,
        },
        bgm_bank: 0xffff,
        bgm_bank2_track: 0,
        place: None,
    };
    let field = build_decoded_payload(&state, &metadata)?;
    assert_eq!(&field[0x58..0x5a], &[0x11, 0]);
    metadata.place = Some(0);
    let camp = build_decoded_payload(&state, &metadata)?;
    assert_eq!(&camp[0x58..0x5a], &[0, 0]);
    let config = save::CONFIG_OFFSET + 0x500;
    assert_eq!(&camp[config..config + 4], &0x0002_0011u32.to_le_bytes());
    assert_eq!(camp[..0x58], field[..0x58]);
    assert_eq!(camp[0x5a..], field[0x5a..]);
    Ok(())
}

#[test]
fn japanese_native_writer_preserves_header_config_and_all_personal_records() -> io::Result<()> {
    use crate::personal::{PERSONAL_BYTES, PersonalData};
    let mut state = PersistentGameState::blank()?;
    state.config.set_current_character(1);
    state.config.set_party([1, 304, 0, 0, 0]);
    state.set_hero_speed_setting(29);
    state.set_config_event_flag(454, true);
    state.set_config_event_flag(458, true);
    for id in 1..305 {
        let mut bytes = [0; PERSONAL_BYTES];
        for (offset, byte) in bytes.iter_mut().enumerate() {
            *byte = ((id * 17 + offset * 37 + offset / 256) % 256) as u8;
        }
        bytes[0x3c..0x4c].fill(0);
        *state.people.get_mut(id as u32).unwrap() = PersonalData::from_bytes(&bytes)?;
    }
    let before = state.clone();
    let metadata = NativeSaveMetadata {
        slot: 99,
        playtime: 0x1234_5678,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 9,
            day: 29,
            hour: 12,
            minute: 34,
            second: 56,
        },
        bgm_bank: u16::MAX,
        bgm_bank2_track: 517,
        place: None,
    };
    let mut random = 0x1234_5678;
    let encoded = encode_for_build(
        &state,
        &metadata,
        GameBuild::Japan,
        &mut random,
        SaveEncoding::Native,
    )?;
    assert_eq!(
        random, 0xc5b9_6fcb,
        "both layouts consume the same random draws"
    );
    let decoded = save::TitleSave::decode(&encoded)?;
    assert_eq!(decoded.build(), GameBuild::Japan);
    let bytes = decoded.bytes();
    assert_eq!(bytes.len(), save::JAPAN_LAYOUT.total_size);
    assert_eq!(&bytes[0x49..0x4f], &[56, 34, 12, 29, 9, 0xea]);
    assert_eq!(&bytes[0x50..0x58], &[99, 0, 0, 0, 0x78, 0x56, 0x34, 0x12]);
    assert_eq!(bytes[0x5a], 0x81);
    assert_eq!(bytes[0x5b], state.people.get(1).unwrap().prefix()[0x25]);
    assert_eq!(
        &bytes[0x5c..0x60],
        &(1u32 | (u32::from(state.people.get(1).unwrap().armor_model()) << 24)).to_le_bytes()
    );
    assert_eq!(&bytes[0x8d0..0x8d4], &[0xff, 0xff, 5, 2]);
    assert!(
        bytes[save::PERSONAL_OFFSET..save::PERSONAL_OFFSET + save::JAPAN_LAYOUT.personal_stride]
            .iter()
            .all(|&byte| byte == 0)
    );
    let restored = PersistentGameState::from_decoded_title_save(bytes)?;
    let mut normalized = state.clone();
    normalized.normalize_normal_save();
    assert_eq!(restored.people, normalized.people);
    assert_eq!(restored.flags, normalized.flags);
    assert_eq!(restored.global_values, normalized.global_values);
    for offset in 0..save::CONFIG_SIZE {
        if !(0x850..0x854).contains(&offset) {
            assert_eq!(
                restored.config.bytes()[offset],
                normalized.config.bytes()[offset],
                "config byte {offset:#x}"
            );
        }
    }
    // A load reads the saved music back from the config.
    assert_eq!(restored.config.saved_bgm_bank(), 0xffff);
    assert_eq!(restored.config.saved_bank2_music(), 0x0205);
    assert_eq!(state, before, "save construction cannot change live state");
    Ok(())
}
