use super::*;

#[test]
fn a_row_with_several_candidate_maps_uses_the_first_preview_default() {
    let ambiguous = TriggerMapEntry {
        map: None,
        candidates: vec![130, 131, 210],
        ..TriggerMapEntry::default()
    };
    assert!(ambiguous.preloadable());
    assert_eq!(entry_map(&ambiguous), Some(130));
    let resolved = TriggerMapEntry {
        map: Some(170),
        candidates: vec![170],
        ..TriggerMapEntry::default()
    };
    assert!(resolved.preloadable());
}

fn payload(commands: &[(u8, u8, Vec<u32>)]) -> Vec<u8> {
    let mut out = b"EVD\x01".to_vec();
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (opcode, argument, operands) in commands {
        let count = u32::try_from(operands.len()).unwrap_or(0) & 0xff;
        let header = 0x8000_0000 | (u32::from(*argument) << 16) | (count << 8) | u32::from(*opcode);
        out.extend_from_slice(&header.to_le_bytes());
        for word in operands {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
    out
}

fn debug_gate(displacement_words: u32) -> Vec<(u8, u8, Vec<u32>)> {
    vec![
        (0x14, 0, vec![0x0000_0010, 0x0000_03f1, 0x0000_1f40]),
        (0x10, 0, vec![0x0000_1f40]),
        (
            0x02,
            0,
            vec![0x0200_0000 | displacement_words, 0x0000_03f1, 0x0000_0000],
        ),
    ]
}

#[test]
fn a_slot_zero_load_outside_a_debug_block_is_the_console_path() {
    let bytes = payload(&[(0x40, 0, vec![6]), (0x00, 0, vec![])]);
    let found = map_display_commands(&bytes, DECODE_LIMIT, MARKER_LIMIT);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].opcode, 0x40);
    assert_eq!(found[0].map, Some(6));
    assert!(!found[0].debug_gated);
    assert!(matches!(
        own_map_path(&bytes, DECODE_LIMIT, MARKER_LIMIT),
        OwnMapPath::ConsolePath {
            outside: 1,
            total: 1,
            ..
        }
    ));
}

#[test]
fn authored_preview_pose_uses_the_first_unconditional_retail_snap() {
    // The first snap belongs to the script tester and must not seed a
    // retail preview. The forward jump after the block skips only a nop,
    // so both of its paths reach the literal current-character snap.
    let mut commands = debug_gate(8);
    commands.push((0x40, 0, vec![317]));
    commands.push((
        0x30,
        0x81,
        vec![1, 0x0001_0000, 10.0f32.to_bits(), 0, 20.0f32.to_bits()],
    ));
    commands.push((0x02, 0, vec![1]));
    commands.push((0x0f, 0, vec![]));
    commands.push((
        0x30,
        0x81,
        vec![1, 0x0001_0000, 382.0f32.to_bits(), 0, (-43.0f32).to_bits()],
    ));
    commands.push((0x00, 0, vec![]));
    let bytes = payload(&commands);
    assert_eq!(
        authored_preview_pose(&bytes, 317, 1, DECODE_LIMIT, MARKER_LIMIT),
        Some(AuthoredPreviewPose {
            offset: 96,
            position: [382.0, 0.0, -43.0],
        })
    );
}

#[test]
fn authored_preview_pose_refuses_a_snap_a_retail_branch_can_bypass() {
    let mut commands = debug_gate(3);
    commands.push((0x40, 0, vec![317]));
    commands.push((0x0f, 0, vec![]));
    // False falls through to the snap; true lands on the end after it.
    commands.push((0x02, 0, vec![0x0200_0006, 0, 0]));
    commands.push((
        0x30,
        0x81,
        vec![1, 0x0001_0000, 382.0f32.to_bits(), 0, (-43.0f32).to_bits()],
    ));
    commands.push((0x00, 0, vec![]));
    let bytes = payload(&commands);
    assert_eq!(
        authored_preview_pose(&bytes, 317, 1, DECODE_LIMIT, MARKER_LIMIT),
        None
    );
}

#[test]
fn starting_map_override_is_checked_against_source_candidates() {
    let row = TriggerMapEntry {
        map: None,
        candidates: vec![130, 131, 210],
        origins: [130, 131, 210]
            .into_iter()
            .map(|map| TriggerMapOrigin {
                map,
                ..TriggerMapOrigin::default()
            })
            .collect(),
        ..TriggerMapEntry::default()
    };
    assert_eq!(entry_map(&row), Some(130));
    assert_eq!(entry_map_with_override(&row, Some(210)), Ok(Some(210)));
    assert_eq!(
        entry_map_with_override(&row, Some(999)),
        Err(EntryMapError {
            requested: 999,
            candidates: vec![130, 131, 210],
        })
    );
}
