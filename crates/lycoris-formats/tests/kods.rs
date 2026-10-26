use lycoris_formats::kods::{Kods, Slice};
fn table(control: u32, entries: &[u32]) -> Vec<u8> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&control.to_le_bytes());
    for entry in entries {
        if (control >> 20) & 3 == 1 {
            bytes.extend_from_slice(&(*entry as u16).to_le_bytes());
        } else {
            bytes.extend_from_slice(&entry.to_le_bytes());
        }
    }
    bytes
}
#[test]
fn internal_sparse_aliases_and_second_table() -> std::io::Result<()> {
    let mut bytes = vec![0; 3];
    bytes.extend(table(0x2011_0004, &[0, 0xffff, 0, 2, 7, 8, 9, 10]));
    bytes.extend_from_slice(b"abcdef");
    let k = Kods::parse(&bytes, 3)?;
    assert_eq!(k.payload_offset, 27);
    assert_eq!(k.internal_address(0)?, Some(27));
    assert_eq!(k.internal_address(1)?, None);
    assert_eq!(k.internal_address(2)?, Some(27));
    assert_eq!(k.internal_address(3)?, Some(31));
    assert_eq!(k.raw(3, true)?, 10);
    // Past the count is absent, as `GetKodsAddress` answers (see below).
    assert_eq!(k.internal_address(4)?, None);
    assert!(k.raw(4, false).is_err());
    Ok(())
}
/// `GetKodsAddress` (USA 0x304DFC..0x304E10) compares the slot number with the
/// count and answers -1, a sentinel's answer, without reading the table. A
/// packer that drops trailing sentinel slots from the count (ReMiX's group 3
/// stops at entity 3186's second slot) leaves the rest absent, not unreadable:
/// what follows the table is payload, here another table's magic.
#[test]
fn slots_past_the_count_are_absent_like_sentinels() -> std::io::Result<()> {
    let mut bytes = table(0x0012_0002, &[0, 1]);
    bytes.extend(table(0x0012_0001, &[0xffff]));
    let k = Kods::parse(&bytes, 0)?;
    assert_eq!(k.internal_address(0)?, Some(12));
    assert_eq!(k.internal_address(1)?, Some(16));
    for slot in 2..10 {
        assert_eq!(k.internal_address(slot)?, None, "slot {slot}");
    }
    assert!(k.raw(2, false).is_err());
    assert_eq!(
        expect(&k.internal_slices()?),
        [(0, 12, 4, 0), (1, 16, 6, 1)]
    );
    Ok(())
}
#[test]
fn external_immediate_end_zero_alias_and_terminator() -> std::io::Result<()> {
    let bytes = table(0x000b_0004, &[0, 2, 2, 3]);
    let k = Kods::parse(&bytes, 0)?;
    assert_eq!(k.external_span(0, 6144)?, Some(0..4096));
    assert_eq!(k.external_span(1, 6144)?, Some(4096..4096));
    assert_eq!(k.external_span(2, 6144)?, Some(4096..6144));
    assert!(k.external_span(3, 6144).is_err());
    assert!(k.external_span(2, 6143).is_err());
    // Read as internal, slot 0 is the buffer's end (an empty member) and
    // slot 1 lies past it.
    assert_eq!(k.internal_address(0)?, Some(24));
    assert!(k.internal_address(1).is_err());
    let bytes = table(4, &[0, u32::MAX, 3, 2]);
    let k = Kods::parse(&bytes, 0)?;
    assert!(k.external_span(0, 100).is_err());
    assert_eq!(k.external_span(1, 100)?, None);
    assert!(k.external_span(2, 100).is_err());
    Ok(())
}
#[test]
fn rejects_truncation_ram_width_and_large_offsets() -> std::io::Result<()> {
    for control in [0x8000_0001, 0x0020_0001, 0x0030_0001, 0x2000_0002] {
        assert!(Kods::parse(&table(control, &[0]), 0).is_err());
    }
    assert!(Kods::parse(b"Kods", 0).is_err());
    assert!(Kods::parse(b"", usize::MAX).is_err());
    let bytes = table(0x000f_0002, &[0xffff_fffe, 0xffff_fffe]);
    let k = Kods::parse(&bytes, 0)?;
    assert!(k.internal_address(0).is_err());
    let offset = 0xffff_fffeu64 << 15;
    assert_eq!(k.external_span(0, offset)?, Some(offset..offset));
    assert!(k.raw(0, true).is_err());
    Ok(())
}
fn slices(control: u32, entries: &[u32], payload: usize) -> std::io::Result<Vec<Slice>> {
    let mut bytes = table(control, entries);
    bytes.resize(bytes.len() + payload, 0);
    Kods::parse(&bytes, 0)?.internal_slices()
}
fn expect(slices: &[Slice]) -> Vec<(usize, usize, usize, usize)> {
    slices
        .iter()
        .map(|slice| (slice.slot, slice.offset, slice.bytes, slice.canonical))
        .collect()
}
/// `GetKodsAddress` (USA 0x304DD0) resolves the one slot it is asked for and
/// bounds nothing. The buffer's end is an empty member; a pointer past it
/// refuses only its own slot and neither hides nor resizes the others.
#[test]
fn past_the_end_slots_fail_alone_and_the_end_is_an_empty_member() -> std::io::Result<()> {
    // Payload at 24, eight bytes: slots at 24, 28, the end (32), and past it.
    let found = slices(4, &[0, 4, 8, 16], 8)?;
    assert_eq!(
        expect(&found),
        [(0, 24, 4, 0), (1, 28, 4, 1), (2, 32, 0, 2)]
    );
    let mut bytes = table(4, &[0, 4, 8, 16]);
    bytes.resize(bytes.len() + 8, 0);
    let k = Kods::parse(&bytes, 0)?;
    assert_eq!(k.internal_address(1)?, Some(28));
    assert_eq!(k.internal_address(2)?, Some(32));
    assert!(k.internal_address(3).is_err());
    Ok(())
}

#[test]
fn aliased_runs_share_one_payload_and_name_their_highest_slot() -> std::io::Result<()> {
    // Two runs of two. Sizing in slot order would give slots 0 and 2 zero bytes
    // and every `if size` caller would drop them (audit finding 2).
    let two = slices(4, &[0, 0, 4, 4], 8)?;
    assert_eq!(
        expect(&two),
        [(0, 24, 4, 1), (1, 24, 4, 1), (2, 28, 4, 3), (3, 28, 4, 3)]
    );
    // Person 232's shape: four numbers answered by one payload, canonical 4.
    let four = slices(6, &[0, 4, 4, 4, 4, 12], 16)?;
    assert_eq!(
        expect(&four),
        [
            (0, 32, 4, 0),
            (1, 36, 8, 4),
            (2, 36, 8, 4),
            (3, 36, 8, 4),
            (4, 36, 8, 4),
            (5, 44, 4, 5)
        ]
    );
    Ok(())
}
