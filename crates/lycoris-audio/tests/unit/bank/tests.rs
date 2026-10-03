use super::*;

#[test]
fn localized_vocal_program_preserves_active_sequences_and_other_effects() -> io::Result<()> {
    let mut original = container();
    for zone in [0x44, 0x64] {
        original[zone..zone + 2].copy_from_slice(&(-1i16).to_le_bytes());
    }
    let mut localized = original.clone();
    localized[0xa0..0xc0].fill(0x22);
    let mut bank = SeBank::load(1, "active", original.clone())?;
    let other = SeBank::load(1, "alternate", localized)?;
    assert_eq!(bank.replace_voice_programs(&other, &[0x20])?, 1);
    assert_eq!(&bank.bytes()[..original.len()], original.as_slice());
    let speech = bank.program(0x20).unwrap();
    assert_eq!(
        &bank.zone_body(&speech.zones[0]).unwrap()[..32],
        &[0x22; 32]
    );
    let effect = bank.program(0x40).unwrap();
    assert_eq!(
        &bank.zone_body(&effect.zones[0]).unwrap()[..32],
        &[0x11; 32]
    );
    assert!(
        bank.zone_body(&lycoris_formats::seqw::Zone {
            sample_offset: Some(0x10),
            ..effect.zones[0]
        })
        .is_none()
    );
    Ok(())
}

#[test]
fn bank_snapshots_share_body_bytes_and_localization_is_copy_on_write() -> io::Result<()> {
    let mut original = container();
    for zone in [0x44, 0x64] {
        original[zone..zone + 2].copy_from_slice(&(-1i16).to_le_bytes());
    }
    let mut bank = SeBank::load(-1, "voice", original.clone())?;
    let checkpoint = bank.clone();
    assert!(Arc::ptr_eq(&bank.bytes, &checkpoint.bytes));
    let mut localized = original.clone();
    localized[0xa0..0xc0].fill(0x22);
    let alternate = SeBank::load(-1, "alternate", localized)?;
    bank.replace_voice_programs(&alternate, &[0x20])?;
    assert!(!Arc::ptr_eq(&bank.bytes, &checkpoint.bytes));
    assert_eq!(checkpoint.bytes(), original);
    assert_eq!(
        &bank
            .zone_body(&bank.program(0x20).unwrap().zones[0])
            .unwrap()[..32],
        &[0x22; 32]
    );
    assert_eq!(
        &checkpoint
            .zone_body(&checkpoint.program(0x20).unwrap().zones[0])
            .unwrap()[..32],
        &[0x11; 32]
    );
    Ok(())
}

#[test]
fn private_source_indexes_survive_replacement_until_safe_collection_and_are_bounded()
-> io::Result<()> {
    let mut banks = SeBankSet::new();
    let make = || SeBank::load(-1, "fixture", container());
    let first = banks.insert_file_incarnation(-1, 1001, make()?, 2, 4096)?;
    let second = banks.insert_file_incarnation(-1, 1001, make()?, 2, 4096)?;
    assert_ne!(first, second);
    assert!(banks.bank(first).is_some());
    assert_eq!(banks.file_index(-1, 1001), Some(second));
    assert!(
        banks
            .insert_file_incarnation(-1, 1002, make()?, 2, 4096)
            .is_err()
    );
    assert!(
        banks
            .insert_file_incarnation(-1, 1002, make()?, 3, 1)
            .is_err()
    );
    banks.release_file_index(first);
    assert_eq!(banks.file_index(-1, 1001), Some(second));
    let reused = banks.insert_file_incarnation(-1, 1002, make()?, 2, 4096)?;
    assert_eq!(reused, first);
    assert_eq!(banks.index_capacity(), 2);
    Ok(())
}

/// A minimal well-formed container: header, WAV block, two records and an
/// ADPCM area of four blocks split two and two.
fn container() -> Vec<u8> {
    let wav_offset = 0x20u32;
    let header_bytes = 0x60u32;
    let adpcm_bytes = 64u32;
    let mut data = vec![0u8; 0x20];
    data[0..4].copy_from_slice(b"SEQW");
    data[4..8].copy_from_slice(&wav_offset.to_le_bytes());
    let mut wav = vec![0u8; 0x60];
    wav[0..4].copy_from_slice(b"WAV ");
    wav[0x08..0x0c].copy_from_slice(&header_bytes.to_le_bytes());
    wav[0x14..0x18].copy_from_slice(&adpcm_bytes.to_le_bytes());
    wav[0x18..0x1c].copy_from_slice(&0x0002_0002u32.to_le_bytes());
    for (record, relative) in [(0x20usize, 32u32), (0x40, 0u32)] {
        wav[record..record + 2].copy_from_slice(&0x20u16.to_le_bytes());
        wav[record + 2..record + 4].copy_from_slice(&(record as u16).to_le_bytes());
        wav[record + 0x14..record + 0x18].copy_from_slice(&relative.to_le_bytes());
    }
    data.extend_from_slice(&wav);
    data.extend(std::iter::repeat_n(0x11u8, 64));
    data
}

#[test]
fn derives_body_extents_from_the_next_greater_offset() -> io::Result<()> {
    let data = container();
    let bank = Bank::parse(&data)?;
    assert_eq!(bank.adpcm_offset(), 0x80);
    assert_eq!(bank.declared_entries(), 2);
    assert_eq!(bank.samples().len(), 2);
    // Record 0 stores the later half, record 1 the earlier one.
    assert_eq!(
        (bank.samples()[0].offset, bank.samples()[0].bytes),
        (0xa0, 32)
    );
    assert_eq!(
        (bank.samples()[1].offset, bank.samples()[1].bytes),
        (0x80, 32)
    );
    assert_eq!(bank.adpcm_area().len(), 64);
    assert_eq!(bank.playable_bodies().count(), 2);

    // Two records on the same offset are aliases: both run to the next
    // strictly greater offset, here the end of the area.
    let mut aliased = container();
    aliased[0x20 + 0x40 + 0x14..0x20 + 0x40 + 0x18].copy_from_slice(&32u32.to_le_bytes());
    let bank = Bank::parse(&aliased)?;
    assert_eq!(
        (bank.samples()[0].offset, bank.samples()[0].bytes),
        (0xa0, 32)
    );
    assert_eq!(
        (bank.samples()[1].offset, bank.samples()[1].bytes),
        (0xa0, 32)
    );
    Ok(())
}

#[test]
fn rejects_bad_magic_and_out_of_range_extents() -> io::Result<()> {
    let mut data = container();
    assert!(Bank::parse(&data[..4]).is_err());
    data[0] = b'X';
    assert!(Bank::parse(&data).is_err());
    let mut data = container();
    // An ADPCM area longer than the container is refused, not truncated.
    data[0x20 + 0x14..0x20 + 0x18].copy_from_slice(&4096u32.to_le_bytes());
    assert!(Bank::parse(&data).is_err());
    let mut data = container();
    data[4..8].copy_from_slice(&0x4000u32.to_le_bytes());
    assert!(Bank::parse(&data).is_err());
    Ok(())
}
