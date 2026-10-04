use super::*;

fn fixture(kind: BattleSetKind, count: u16) -> Vec<u8> {
    let mut data = vec![0u8; 12];
    let (magic, version) = match kind {
        BattleSetKind::Item => (&b"0IPA"[..], 0x0001_0205u32),
        BattleSetKind::Tactics => (&b"0TPA"[..], 0x0001_0504u32),
    };
    data[..4].copy_from_slice(magic);
    data[4..8].copy_from_slice(&version.to_le_bytes());
    data[8..10].copy_from_slice(&count.to_le_bytes());
    for index in 0..count {
        let header_bytes = if kind == BattleSetKind::Tactics {
            24
        } else {
            16
        };
        let mut set = vec![0u8; header_bytes + 60];
        set[..2].copy_from_slice(&(823 + index).to_le_bytes());
        set[2] = 1;
        set[3] = 5;
        if kind == BattleSetKind::Tactics {
            set[16..24].copy_from_slice(&[10, 1, 2, 0xA4, 0xFF, 0xFF, 0x08, 0x20]);
        }
        set[header_bytes + 0x1C..header_bytes + 0x20].copy_from_slice(&u32::MAX.to_le_bytes());
        data.extend_from_slice(&set);
    }
    data
}

#[test]
fn tactics_extension_does_not_become_a_parameter_and_retains_native_metadata() -> io::Result<()> {
    let file = BattleSetFile::parse(
        &fixture(BattleSetKind::Tactics, 2),
        BattleSetKind::Tactics,
        ApcLimits::default(),
    )?;
    let metadata = file.tactics_metadata(824).unwrap();
    assert_eq!(metadata.cost, 10);
    assert_eq!(metadata.value_11, 1);
    assert_eq!(metadata.value_12, 2);
    assert_eq!(metadata.value_13, 0xA4);
    assert_eq!(metadata.lifetime_frames(), f32::MAX);
    assert_eq!(metadata.runtime_flags(), 0x2408);
    assert_eq!(
        TacticsMetadata {
            lifetime_seconds: 3,
            ..*metadata
        }
        .lifetime_frames(),
        180.0
    );
    assert!(file.tactics_metadata(822).is_none());
    assert!(
        BattleSetFile::parse(
            &fixture(BattleSetKind::Item, 1),
            BattleSetKind::Item,
            ApcLimits::default()
        )?
        .tactics_metadata(823)
        .is_none()
    );
    Ok(())
}

#[test]
fn parses_both_kinds_with_full_u16_ids_and_preserves_item_effect_replacement_sentinel()
-> io::Result<()> {
    for kind in [BattleSetKind::Item, BattleSetKind::Tactics] {
        let file = BattleSetFile::parse(&fixture(kind, 2), kind, ApcLimits::default())?;
        assert_eq!(
            file.counts(),
            ApcCounts {
                groups: 0,
                sets: 2,
                parameters: 2
            }
        );
        assert_eq!(file.set(824).map(|set| set.element), Some(5));
        assert_eq!(file.sets()[0].parameters()[0].add_effects[0].id, u32::MAX);
        assert!(file.set(822).is_none());
    }
    Ok(())
}

#[test]
fn bounds_counted_set_payloads_rejects_duplicates_and_enforces_aggregate_limits() {
    let bytes = fixture(BattleSetKind::Item, 2);
    for length in 0..bytes.len() {
        assert!(
            BattleSetFile::parse(&bytes[..length], BattleSetKind::Item, ApcLimits::default())
                .is_err()
        );
    }
    let mut duplicate = bytes.clone();
    duplicate[12 + 76..14 + 76].copy_from_slice(&823u16.to_le_bytes());
    assert!(BattleSetFile::parse(&duplicate, BattleSetKind::Item, ApcLimits::default()).is_err());
    for limits in [
        ApcLimits {
            groups: 0,
            sets: 1,
            parameters: 2,
        },
        ApcLimits {
            groups: 0,
            sets: 2,
            parameters: 1,
        },
    ] {
        assert!(BattleSetFile::parse(&bytes, BattleSetKind::Item, limits).is_err());
    }
    assert!(
        BattleSetFile::parse(
            &bytes,
            BattleSetKind::Item,
            ApcLimits {
                groups: 0,
                sets: 2,
                parameters: 2
            }
        )
        .is_ok()
    );
}

#[test]
fn rejects_wrong_kind_and_version_but_keeps_ignored_file_suffixes() {
    let mut bytes = fixture(BattleSetKind::Tactics, 1);
    assert!(BattleSetFile::parse(&bytes, BattleSetKind::Item, ApcLimits::default()).is_err());
    bytes.extend_from_slice(&[0xB1; 20]);
    assert!(BattleSetFile::parse(&bytes, BattleSetKind::Tactics, ApcLimits::default()).is_ok());
    bytes[4..8].copy_from_slice(&0u32.to_le_bytes());
    assert!(BattleSetFile::parse(&bytes, BattleSetKind::Tactics, ApcLimits::default()).is_err());
}
