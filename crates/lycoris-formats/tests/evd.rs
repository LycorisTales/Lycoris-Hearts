use lycoris_formats::evd::{ENTRY_OFFSET, MarkerWalkEnd, Script};

/// `commands` land at word 3 (`ENTRY_OFFSET`); the marker table follows them,
/// so `markers` are word offsets into the whole file exactly as the format
/// stores them.
fn build(commands: &[u32], markers: &[u32]) -> Vec<u8> {
    let table = 3 + commands.len();
    let mut words = vec![0x0144_5645u32, 0, table as u32];
    words.extend_from_slice(commands);
    words.push(markers.len() as u32);
    words.extend_from_slice(markers);
    words.into_iter().flat_map(u32::to_le_bytes).collect()
}

fn f0(kind: u32, value: u32) -> u32 {
    (kind << 28) | (value << 8) | 0xf0
}

#[test]
fn instructions_and_markers_preserve_raw_fields() -> std::io::Result<()> {
    let words = [
        0x01445645u32,
        0xdeadbeef,
        8,
        0x80020114,
        0x12345678,
        0x7ffff0f0,
        0xff00ffff,
        0,
        2,
        3,
        5,
    ];
    let data: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let script = Script::parse(&data, 1024, 2)?;
    assert_eq!(script.flags, 0xdeadbeef);
    assert_eq!(script.marker(0)?, Some(12));
    assert_eq!(script.marker(1)?, Some(20));
    assert_eq!(script.marker(2)?, None);
    let command = script.instruction(12)?;
    assert_eq!(
        (command.opcode(), command.argument(), command.keep_going()),
        (0x14, 2, true)
    );
    assert_eq!(command.operands, &data[16..20]);
    assert_eq!(command.next_offset(), 20);
    for offset in [20, 24] {
        let marker = script.instruction(offset)?;
        assert!(marker.operands.is_empty());
        assert_eq!(marker.next_offset(), offset + 4);
    }
    assert!(!script.instruction(20)?.keep_going());
    assert!(script.instruction(13).is_err());
    // The interpreter's step decodes header words too: word 2 (the marker-table
    // offset, 8) is opcode 8 with no operands; "EVD\x01" is opcode 0x45 with
    // 0x56 operand words, which run past this 44-byte buffer.
    let header = script.instruction(8)?;
    assert_eq!((header.opcode(), header.operands.len()), (8, 0));
    assert!(script.instruction(0).is_err());
    assert!(Script::parse(&data, 1024, 1).is_err());
    assert!(Script::parse(&data, 16, 2).is_err());
    for end in 0..12 {
        assert!(Script::parse(&data[..end], 1024, 2).is_err());
    }
    let mut bad = data.clone();
    bad[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Script::parse(&bad, 1024, 2).is_err());
    bad[8..12].fill(0);
    bad[12..16].copy_from_slice(&0x8000ff14u32.to_le_bytes());
    assert!(Script::parse(&bad, 1024, 2)?.instruction(12).is_err());
    Ok(())
}

#[test]
fn entry_walk_matches_set_script_number() -> std::io::Result<()> {
    // kinds 2,0,2,2,7 at bytes 12,16,20,24,28; percents 0.00, -, 1.50, 10.00, -.
    let data = build(
        &[f0(2, 0), f0(0, 5), f0(2, 150), f0(2, 1000), f0(7, 0)],
        &[3, 4, 5, 6, 7],
    );
    let script = Script::parse(&data, 1024, 8)?;
    assert_eq!(script.marker_count(), 5);

    // 41 of 43 call sites pass 0.0: the walk never runs and nothing is reported.
    let walk = script.entry_walk(0.0)?;
    assert_eq!(walk.entry, ENTRY_OFFSET);
    assert_eq!(walk.end, MarkerWalkEnd::NotWalked);
    assert_eq!(walk.examined, 0);
    assert!(!walk.walked_without_match());
    assert_eq!(script.entry_walk(-0.0)?.end, MarkerWalkEnd::NotWalked);

    // 150/100 == 1.5 exactly, and c.le.s accepts the tie; the kind-0 entry at
    // index 1 is skipped rather than ending the walk; 1000/100 stops it.
    let walk = script.entry_walk(1.5)?;
    assert_eq!(
        walk.matched.map(|entry| (entry.index, entry.offset)),
        Some((2, 20))
    );
    assert_eq!(walk.entry, 24);
    assert_eq!(walk.examined, 4);
    assert!(matches!(walk.end, MarkerWalkEnd::Exceeded(entry) if entry.index == 3));

    // Just under the tie takes the earlier marker instead.
    let walk = script.entry_walk(1.49)?;
    assert_eq!(walk.matched.map(|entry| entry.index), Some(0));
    assert_eq!(walk.entry, 16);

    // Everything at or below the float: the walk runs out of table.
    let walk = script.entry_walk(10.0)?;
    assert_eq!(walk.end, MarkerWalkEnd::TableExhausted);
    assert_eq!((walk.examined, walk.entry), (5, 28));

    // A negative float still walks (only equality with 0.0 skips it) and
    // matches nothing, which the engine leaves silent at the payload start.
    let walk = script.entry_walk(-1.0)?;
    assert_eq!((walk.matched, walk.entry), (None, ENTRY_OFFSET));
    assert!(walk.walked_without_match());
    Ok(())
}
