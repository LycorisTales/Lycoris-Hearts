use lycoris_formats::gs::Clut32;
#[test]
fn cld_history_is_ordered_and_failed_loads_are_atomic() -> std::io::Result<()> {
    let tex =
        |cbp: u64, csa: u64, cld: u64| (0x14u64 << 20) | (cbp << 37) | (csa << 56) | (cld << 61);
    let mut cache = Clut32::default();
    let first = [[10, 20, 30, 128]; 16];
    let second = [[40, 50, 60, 128]; 16];
    assert!(cache.apply_i4(tex(3, 0, 4), &first).is_err());
    assert!(cache.apply_i4(tex(3, 0, 2), &first)?);
    assert!(!cache.apply_i4(tex(3, 0, 4), &second)?);
    assert_eq!(cache.read_i4(0, 0)?, first[0]);
    assert!(cache.apply_i4(tex(4, 0, 4), &second[..15]).is_err());
    assert!(cache.apply_i4(tex(4, 0, 4), &second)?);
    assert_eq!(cache.read_i4(0, 0)?, second[0]);
    assert!(cache.apply_i4(tex(9, 1, 5), &first).is_err());
    assert!(cache.apply_i4(tex(9, 1, 3), &first)?);
    assert!(!cache.apply_i4(tex(9, 1, 5), &second)?);
    for mode in [0, 6, 7] {
        assert!(!cache.apply_i4(tex(10, 1, mode), &[])?);
    }
    assert!(!cache.apply_i4(2u64 << 61, &[])?);
    Ok(())
}
#[test]
fn csa_selects_cache_destination_not_source_offset() -> std::io::Result<()> {
    let source: Vec<_> = (0..16).map(|i| [i, 0, 0, 128]).collect();
    let mut cache = Clut32::default();
    assert!(cache.read_i4(1, 0).is_err());
    cache.load_i4(&source, 1)?;
    assert!(cache.read_i4(0, 0).is_err());
    assert_eq!(cache.read_i4(1, 2)?, [4, 0, 0, 128]);
    assert_eq!(cache.read_i4(1, 8)?, [2, 0, 0, 128]);
    cache.load_i4(&source, 0)?;
    for i in 0..16 {
        assert_eq!(cache.read_i4(0, i)?, cache.read_i4(1, i)?);
    }
    assert!(cache.read_i4(0, 16).is_err());
    assert!(cache.load_i4(&source[..15], 2).is_err());
    assert!(cache.read_i4(2, 0).is_err());
    Ok(())
}
