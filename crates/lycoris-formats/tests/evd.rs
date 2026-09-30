use lycoris_formats::evd::{
    ENTRY_OFFSET, MarkerWalkEnd, ScanLimits, Script, scan_containers, survey_markers,
};
use std::io;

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
    assert!(script.instruction(8).is_err());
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

#[test]
fn entry_walk_ties_unsorted_tables_and_empty_tables() -> std::io::Result<()> {
    // A tie keeps the last match, because a match assigns and continues.
    let data = build(&[f0(2, 100), f0(2, 100)], &[3, 4]);
    let walk = Script::parse(&data, 1024, 8)?.entry_walk(1.0)?;
    assert_eq!(walk.matched.map(|entry| entry.index), Some(1));
    assert_eq!(walk.entry, 20);

    // Unsorted: the first over-value kind-2 entry ends the walk, so the match
    // behind it is never seen. This is "last match before the first miss",
    // not "last match in the table".
    let data = build(&[f0(2, 1000), f0(2, 0)], &[3, 4]);
    let walk = Script::parse(&data, 1024, 8)?.entry_walk(1.0)?;
    assert_eq!(
        (walk.matched, walk.entry, walk.examined),
        (None, ENTRY_OFFSET, 1)
    );

    // No kind-2 entry at all, and no table at all: both end at the payload
    // start with the table simply running out.
    let data = build(&[f0(0, 1), f0(3, 2), f0(7, 3)], &[3, 4, 5]);
    let walk = Script::parse(&data, 1024, 8)?.entry_walk(50.0)?;
    assert_eq!(
        (walk.end, walk.entry, walk.examined),
        (MarkerWalkEnd::TableExhausted, ENTRY_OFFSET, 3)
    );
    let bare: Vec<u8> = [0x0144_5645u32, 0, 0, f0(2, 0)]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let script = Script::parse(&bare, 1024, 8)?;
    assert_eq!(script.marker_count(), 0);
    assert_eq!(script.entry_walk(50.0)?.end, MarkerWalkEnd::TableExhausted);
    assert!(script.entry_walk(50.0)?.walked_without_match());
    Ok(())
}

#[test]
fn markers_outside_the_payload_are_named_and_still_surveyed() -> std::io::Result<()> {
    let mut data = build(&[f0(2, 0)], &[3, 0xdead]);
    let error = Script::parse(&data, 1024, 8)
        .err()
        .ok_or_else(|| std::io::Error::other("an out-of-payload marker must be refused"))?;
    let message = error.to_string();
    assert!(message.contains("marker 1"), "{message}");
    assert!(message.contains("0x0000dead"), "{message}");
    assert!(message.contains("outside"), "{message}");

    // The survey never rejects: a census must be able to name every entry.
    let survey = survey_markers(&data, 8)?;
    assert_eq!(survey.entries.len(), 2);
    assert_eq!(survey.table_word_offset, 4);
    assert_eq!(survey.entries[0].kind(), Some(2));
    assert!(survey.entries[0].in_payload());
    assert_eq!(survey.entries[1].offset, 0xdead * 4);
    assert_eq!(survey.entries[1].kind(), None);
    assert!(!survey.entries[1].in_payload());

    // A word whose byte offset overflows is refused, not wrapped.
    data[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Script::parse(&data, 1024, 8).is_err());
    assert!(!survey_markers(&data, 8)?.entries[1].in_payload());
    assert!(survey_markers(&data, 1).is_err());
    assert!(survey_markers(b"EVD\x02", 8).is_err());
    Ok(())
}

/// `parse_slice` is the Kods-addressed entry point: the slice's length is a
/// tool's bound, so a sub-word tail is trimmed and reported, and nothing the
/// engine actually checks is relaxed. `parse` is untouched by any of it.
#[test]
fn parse_slice_trims_a_sub_word_tail_and_reports_it() -> io::Result<()> {
    let script = build(&[f0(2, 0), f0(0, 5)], &[3, 4]);
    for tail in 1..4usize {
        let mut data = script.clone();
        data.extend(std::iter::repeat_n(0xabu8, tail));
        // A Kods extent that is not a word multiple is exactly what `parse`
        // refuses and what this entry point exists for.
        assert!(Script::parse(&data, 1024, 8).is_err());
        let slice = Script::parse_slice(&data, 1024, 8)?;
        assert_eq!(slice.trimmed_bytes, tail);
        assert_eq!(slice.payload().len(), script.len());
        assert_eq!(slice.payload(), script.as_slice());
        // Trimming can only drop a partial word, so it can never drop a marker
        // target or a command: the table still resolves entry for entry.
        assert_eq!(slice.markers.payload_bytes, script.len());
        assert_eq!(slice.outside_payload().count(), 0);
        let resolved: Vec<(usize, usize)> = slice
            .resolved_markers()
            .map(|entry| (entry.index, entry.offset))
            .collect();
        assert_eq!(resolved, vec![(0, 12), (1, 16)]);
        assert_eq!(slice.script.marker_count(), 2);
        assert_eq!(slice.script.instruction(12)?.opcode(), 0xf0);
        assert_eq!(
            slice.script.entry_walk(1.0)?.matched.map(|e| e.index),
            Some(0)
        );
    }
    // An exact multiple trims nothing, and the payload is the slice itself.
    let slice = Script::parse_slice(&script, 1024, 8)?;
    assert_eq!(slice.trimmed_bytes, 0);
    assert_eq!(slice.payload(), script.as_slice());
    Ok(())
}

#[test]
fn parse_slice_lists_out_of_payload_markers_instead_of_refusing() -> io::Result<()> {
    let data = build(&[f0(2, 0), f0(3, 1)], &[3, 0xdead, 4]);
    assert!(Script::parse(&data, 1024, 8).is_err());

    let slice = Script::parse_slice(&data, 1024, 8)?;
    assert_eq!(slice.trimmed_bytes, 0);
    assert_eq!(slice.markers.entries.len(), 3);
    let outside: Vec<(usize, u32, usize)> = slice
        .outside_payload()
        .map(|entry| (entry.index, entry.word, entry.offset))
        .collect();
    assert_eq!(outside, vec![(1, 0xdead, 0xdead * 4)]);
    // The entries that do address the payload are still resolved, in table
    // order, and the out-of-payload one is simply absent from them.
    let resolved: Vec<(usize, usize, u32)> = slice
        .resolved_markers()
        .map(|entry| (entry.index, entry.offset, entry.kind()))
        .collect();
    assert_eq!(resolved, vec![(0, 12, 2), (2, 16, 3)]);
    assert_eq!(
        slice.outside_payload().count() + slice.resolved_markers().count(),
        slice.markers.entries.len()
    );
    // The walk itself is unchanged: it will not invent the word the engine
    // would have read from past its allocation.
    assert!(slice.script.entry_walk(50.0).is_err());

    // A trimmed slice measures containment against the trimmed payload.
    let mut padded = data.clone();
    padded.push(0);
    let slice = Script::parse_slice(&padded, 1024, 8)?;
    assert_eq!(slice.trimmed_bytes, 1);
    assert_eq!(slice.markers.payload_bytes, data.len());
    assert_eq!(slice.outside_payload().count(), 1);
    Ok(())
}

/// Everything the engine bounds is still bounded, and `parse_slice` refuses
/// rather than inventing a header.
#[test]
fn parse_slice_keeps_every_bound_the_engine_has() -> io::Result<()> {
    let data = build(&[f0(2, 0)], &[3, 3]);
    assert!(Script::parse_slice(&data, data.len(), 8).is_ok());
    // The byte budget is a hard bound, checked before the slice is trimmed.
    assert!(Script::parse_slice(&data, data.len() - 1, 8).is_err());
    // The `lhu` entry count is bounded by the caller's limit.
    assert!(Script::parse_slice(&data, 1024, 1).is_err());
    // No magic, and no header at all.
    assert!(Script::parse_slice(b"EVD\x02\0\0\0\0\0\0\0\0", 1024, 8).is_err());
    for end in 0..12 {
        assert!(
            Script::parse_slice(&data[..end], 1024, 8).is_err(),
            "a {end}-byte slice has no EVD header"
        );
    }
    // A table offset that addresses nothing is still a refusal: the engine
    // reads the count with `lhu` and the slice does not hold it.
    let mut broken = data.clone();
    broken[8..12].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
    assert!(Script::parse_slice(&broken, 1024, 8).is_err());
    // No table at all is not an error; it is a script with no markers.
    let mut bare = data.clone();
    bare[8..12].fill(0);
    let slice = Script::parse_slice(&bare, 1024, 8)?;
    assert_eq!(slice.markers.table_word_offset, 0);
    assert_eq!(slice.markers.entries.len(), 0);
    assert_eq!(slice.resolved_markers().count(), 0);
    Ok(())
}

#[test]
fn container_walk_reaches_record_sequences() -> std::io::Result<()> {
    fn kods(entries: &[u32]) -> Vec<u8> {
        let mut bytes = b"Kods".to_vec();
        bytes.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        bytes.extend(entries.iter().flat_map(|entry| entry.to_le_bytes()));
        bytes
    }
    fn stored_slz(payload: &[u8]) -> Vec<u8> {
        let mut bytes = b"SLZ\x00".to_vec();
        for value in [payload.len() as u32, payload.len() as u32, 0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(payload);
        bytes
    }
    let script = build(&[f0(0, 1)], &[3]);
    let mut inner = kods(&[0]);
    inner.extend_from_slice(&script);
    let mut record = kods(&[0]);
    record.extend(stored_slz(&inner));
    // Two records back to back, reachable only because the walk resumes after
    // the bytes the first record consumed.
    let mut file = record.clone();
    file.extend_from_slice(&record);
    let mut found = Vec::new();
    let skipped = scan_containers(&file, &ScanLimits::default(), &mut |path, payload| {
        found.push((path.to_owned(), payload.len()));
    });
    assert_eq!(skipped, Vec::new());
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0].0, "/k0/z0/k0");
    assert!(found[1].0.starts_with('+'), "{:?}", found[1].0);
    // Both payloads are sized exactly, not run out to the container end.
    assert_eq!((found[0].1, found[1].1), (script.len(), script.len()));
    // A file that does not begin with a record magic is left alone.
    let mut visited = 0usize;
    let skipped = scan_containers(b"not a container", &ScanLimits::default(), &mut |_, _| {
        visited += 1;
    });
    assert_eq!((visited, skipped), (0, Vec::new()));
    Ok(())
}
