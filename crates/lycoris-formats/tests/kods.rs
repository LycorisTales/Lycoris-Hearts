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

mod writer {
    use super::table;
    use lycoris_formats::kods::{Kods, KodsTable, Splice, relocate, replace_members};

    fn members(bytes: &[u8]) -> std::io::Result<Vec<(usize, Vec<u8>)>> {
        let k = Kods::parse(bytes, 0)?;
        Ok(k.internal_slices()?
            .into_iter()
            .map(|s| (s.slot, bytes[s.offset..s.offset + s.bytes].to_vec()))
            .collect())
    }

    #[test]
    fn table_round_trips_flags_widths_and_second_table() -> std::io::Result<()> {
        for (control, entries) in [
            (0x0012_0003u32, vec![0, 0xffff, 3]),
            (0x2011_0002, vec![0, 2, 7, 8]),
            (0x401b_0004, vec![0, 1, 1, 3]),
            (0x0002_0002, vec![0, u32::MAX]),
        ] {
            let bytes = table(control, &entries);
            let read = KodsTable::read(&bytes, 0)?;
            assert_eq!(read.to_bytes()?, bytes);
            assert_eq!(read.byte_len(), bytes.len());
        }
        let mut wide = KodsTable::read(&table(0x0010_0001, &[0]), 0)?;
        wide.first[0] = 0x1_0000;
        assert!(wide.to_bytes().is_err());
        Ok(())
    }

    #[test]
    fn relocation_keeps_starts_moves_ends_and_past_the_end() {
        let splices = [Splice {
            start: 8,
            end: 16,
            len: 24,
        }];
        assert_eq!(relocate(4, &splices), 4);
        assert_eq!(relocate(8, &splices), 8);
        assert_eq!(relocate(12, &splices), 12);
        assert_eq!(relocate(16, &splices), 32);
        assert_eq!(relocate(100, &splices), 116);
        // An insertion at an empty member's position leaves that position.
        let insert = [Splice {
            start: 8,
            end: 8,
            len: 4,
        }];
        assert_eq!(relocate(8, &insert), 8);
        assert_eq!(relocate(9, &insert), 13);
    }

    #[test]
    fn replacing_a_member_moves_later_slots_and_keeps_the_rest() -> std::io::Result<()> {
        // Shift 2, members at 0, 4 (aliased by slot 2), 12 and a sentinel.
        let mut bytes = table(0x0002_0005, &[0, 1, 1, 3, u32::MAX]);
        bytes.extend_from_slice(b"aaaabbbbbbbbcccc");
        let before = members(&bytes)?;
        let out = replace_members(&bytes, &[(1, b"BBBBBBBBBBBBB".to_vec())])?;
        let after = members(&out)?;
        assert_eq!(after[0], before[0]);
        // Thirteen bytes padded to sixteen; slots 1 and 2 share it.
        assert_eq!(after[1].1, b"BBBBBBBBBBBBB\0\0\0");
        assert_eq!(after[2].1, after[1].1);
        assert_eq!(after[3], before[3]);
        let k = Kods::parse(&out, 0)?;
        assert_eq!(k.raw(3, false)?, 5);
        assert_eq!(k.internal_address(4)?, None);
        // Nothing replaced, or the same bytes back: identical output.
        assert_eq!(replace_members(&bytes, &[])?, bytes);
        assert_eq!(replace_members(&bytes, &[(3, b"cccc".to_vec())])?, bytes);
        Ok(())
    }

    #[test]
    fn shrinking_keeps_alignment_and_past_the_end_pointers() -> std::io::Result<()> {
        // Shift 0, members 16-aligned at 0 and 16 past a 16-byte table; slot 2
        // points past the end and must keep doing so.
        let mut bytes = table(0x0000_0002, &[0, 16]);
        bytes.extend([0x11; 16]);
        bytes.extend([0x22; 16]);
        let out = replace_members(&bytes, &[(0, vec![0x33; 3])])?;
        let k = Kods::parse(&out, 0)?;
        assert_eq!(k.internal_address(1)?, Some(16 + 16));
        assert_eq!(&out[32..], [0x22; 16]);
        let mut past = table(0x0000_0003, &[0, 4, 64]);
        past.extend([1u8; 8]);
        let out = replace_members(&past, &[(0, vec![9; 12])])?;
        let k = Kods::parse(&out, 0)?;
        assert!(k.internal_address(2).is_err());
        assert_eq!(k.raw(2, false)?, 72);
        assert!(replace_members(&past, &[(2, vec![0])]).is_err());
        Ok(())
    }
}

/// A new member under an absent slot, past the table or a sentinel.
#[test]
fn a_slot_is_added_past_the_table_or_in_a_sentinel() -> std::io::Result<()> {
    use lycoris_formats::kods::{self, KodsTable};
    // Width 4, shift 2: slot 0 a sentinel, slots 1 and 2 hold members.
    let mut bytes = table(0x0002_0003, &[0xffff_ffff, 0, 1]);
    bytes.extend_from_slice(b"AAAABBB");
    let add = |bytes: &[u8], slot: usize, content: &[u8]| -> std::io::Result<Vec<u8>> {
        let (splices, contents) = kods::add_slot_splices(bytes, slot, content)?;
        let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
        kods::apply_splices(bytes, &splices, &contents)
    };
    let member = |bytes: &[u8], slot: usize| -> std::io::Result<Vec<u8>> {
        let found = Kods::parse(bytes, 0)?
            .internal_slices()?
            .into_iter()
            .find(|slice| slice.slot == slot)
            .ok_or_else(|| std::io::Error::other("no slot"))?;
        Ok(bytes[found.offset..found.offset + found.bytes].to_vec())
    };
    // Past the table: slots 3 and 4 become sentinels, 5 the new member.
    let grown = add(&bytes, 5, b"NEW")?;
    let k = Kods::parse(&grown, 0)?;
    assert_eq!(k.count, 6);
    assert_eq!(k.internal_address(3)?, None);
    assert_eq!(k.internal_address(4)?, None);
    assert_eq!(member(&grown, 1)?, b"AAAA");
    // Slot 2 keeps its bytes (and the alignment pad after them).
    assert_eq!(&member(&grown, 2)?[..3], b"BBB");
    assert_eq!(member(&grown, 5)?, b"NEW\0");
    // A sentinel slot inside the table.
    let filled = add(&grown, 0, b"ZERO")?;
    assert_eq!(member(&filled, 0)?, b"ZERO");
    assert_eq!(member(&filled, 5)?, b"NEW\0");
    assert_eq!(Kods::parse(&filled, 0)?.count, 6);
    // A slot holding bytes is a replacement, not an addition.
    assert!(kods::add_slot_splices(&bytes, 1, b"x").is_err());
    // A second table grows with zeros.
    let mut aliased = table(0x2002_0001, &[0, 0x77]);
    aliased.extend_from_slice(b"AAAA");
    let grown = add(&aliased, 2, b"CCCC")?;
    let read = KodsTable::read(&grown, 0)?;
    // The new member keeps the 16-byte alignment the existing one has.
    assert_eq!(read.first, [0, 0xffff_ffff, 4]);
    assert_eq!(read.second, Some(vec![0x77, 0, 0]));
    assert_eq!(&member(&grown, 2)?[..4], b"CCCC");
    assert_eq!(member(&grown, 0)?, [b"AAAA".as_slice(), &[0; 12]].concat());
    Ok(())
}
