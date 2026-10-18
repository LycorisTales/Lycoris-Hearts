use lycoris_engine::character_lookup::{CharacterIdentity, find_character};
#[test]
fn lookup_preserves_native_signed_and_masked_search() -> std::io::Result<()> {
    let slots = [
        CharacterIdentity::default(),
        CharacterIdentity {
            number: 3,
            packed: 0x12340007,
        },
        CharacterIdentity {
            number: 3,
            packed: 0x56780007,
        },
        CharacterIdentity {
            number: 90,
            packed: 8,
        },
    ];
    assert_eq!(
        find_character(&slots, 3, 7, None, 255, |_| unreachable!())?,
        Some(1)
    );
    assert_eq!(
        find_character(&slots, 3, 7, Some(1), 255, |_| unreachable!())?,
        Some(2)
    );
    assert_eq!(
        find_character(&slots, 3, 7, Some(2), 255, |_| unreachable!())?,
        None
    );
    assert_eq!(
        find_character(&slots, -1, 8, None, 255, |_| unreachable!())?,
        Some(3)
    );
    assert_eq!(
        find_character(&slots, 3, 0x56780007, None, u32::MAX, |_| unreachable!())?,
        Some(2)
    );
    assert_eq!(
        find_character(&slots, 9901, 7, None, 255, |n| {
            assert_eq!(n, 9901);
            Ok(3)
        })?,
        Some(1)
    );
    assert_eq!(find_character(&slots, 9901, 0, None, 0, |_| Ok(0))?, None);
    assert!(find_character(&slots, 0, 0, None, 0, |_| unreachable!()).is_err());
    assert!(find_character(&slots, 3, 0, Some(4), 0, |_| unreachable!()).is_err());
    assert!(
        find_character(
            &[CharacterIdentity::default(); 197],
            3,
            0,
            None,
            0,
            |_| unreachable!()
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn empty_variant_finds_gap_preserves_upper_bits_and_masks_exhaustion() -> std::io::Result<()> {
    use lycoris_engine::character_lookup::empty_variant;
    let slots = [
        CharacterIdentity {
            number: 3042,
            packed: 0xab000002,
        },
        CharacterIdentity {
            number: 3042,
            packed: 0x10000000,
        },
        CharacterIdentity {
            number: 7,
            packed: 1,
        },
        CharacterIdentity {
            number: 3042,
            packed: 0xff000001,
        },
    ];
    assert_eq!(
        empty_variant(&slots, 3042, 0x12340000, 255, |_| unreachable!())?,
        0x12340003
    );
    assert_eq!(
        empty_variant(&slots, 3043, 0x12345678, 255, |_| unreachable!())?,
        0x12345678
    );
    assert_eq!(
        empty_variant(&slots, 3042, 0x12340008, 255, |_| unreachable!())?,
        0x12340008
    );
    // USA2810A8 masks the exhausted candidate; mask0 keeps the exact ID.
    assert_eq!(empty_variant(&slots, 3042, 0, 1, |_| unreachable!())?, 0);
    assert_eq!(empty_variant(&slots, 3042, 5, 0, |_| unreachable!())?, 5);
    assert!(empty_variant(&slots, 0, 0, 255, |_| unreachable!()).is_err());
    let mut resolutions = 0;
    assert_eq!(
        empty_variant(&slots, 9901, 0, 255, |_| {
            resolutions += 1;
            Ok(3042)
        })?,
        3
    );
    assert_eq!(resolutions, 4); // every continuation re-resolves the authored ID
    Ok(())
}
#[test]
fn creation_selection_distinguishes_duplicate_active_range_and_full_pool() -> std::io::Result<()> {
    use lycoris_engine::character_lookup::{CharacterCreationSlot as C, creation_slot};
    let mut slots = [CharacterIdentity {
        number: 7,
        packed: 0,
    }; 196];
    slots[0] = CharacterIdentity {
        number: 3042,
        packed: 0xab000003,
    };
    slots[10] = CharacterIdentity::default();
    assert_eq!(creation_slot(&slots, 5, 3042, 0xcd000003)?, C::Duplicate(0));
    assert_eq!(creation_slot(&slots, 5, 3042, 4)?, C::Free(10));
    assert_eq!(creation_slot(&slots, 0, 3042, 3)?, C::Free(10));
    assert_eq!(creation_slot(&slots, 196, 0, 0)?, C::InvalidNumber);
    assert_eq!(creation_slot(&slots, 196, 9900, 0)?, C::InvalidNumber);
    assert_eq!(creation_slot(&slots, 196, 9899, 0)?, C::Free(10));
    slots[10].number = 7;
    assert_eq!(creation_slot(&slots, 196, 3042, 4)?, C::Full);
    assert!(creation_slot(&slots, 197, 3, 0).is_err());
    Ok(())
}
