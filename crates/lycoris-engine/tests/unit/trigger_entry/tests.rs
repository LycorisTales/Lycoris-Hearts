use super::*;

#[test]
fn the_trigger_kind_bands_are_the_analysis_bands() {
    // `docs/event_chain_notes.md` §2: script 0 is the init script, 100-199
    // are the contact scripts, and 1-99/200-299 are the engine-armed
    // map-local scripts.
    assert_eq!(TriggerKind::of_script(0), TriggerKind::Init);
    assert_eq!(TriggerKind::of_script(99), TriggerKind::Local);
    assert_eq!(TriggerKind::of_script(100), TriggerKind::Contact);
    assert_eq!(TriggerKind::of_script(199), TriggerKind::Contact);
    assert_eq!(TriggerKind::of_script(218), TriggerKind::Local);
}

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
fn a_load_into_a_staging_slot_displays_nothing() {
    let bytes = payload(&[(0x40, 1, vec![303]), (0x00, 0, vec![])]);
    assert!(map_display_commands(&bytes, DECODE_LIMIT, MARKER_LIMIT).is_empty());
    assert_eq!(
        own_map_path(&bytes, DECODE_LIMIT, MARKER_LIMIT),
        OwnMapPath::None
    );
}

#[test]
fn a_load_inside_the_flag_8000_block_is_debug_only() {
    let mut commands = debug_gate(2);
    commands.push((0x40, 0, vec![393]));
    commands.push((0x00, 0, vec![]));
    let bytes = payload(&commands);
    let found = map_display_commands(&bytes, DECODE_LIMIT, MARKER_LIMIT);
    assert_eq!(found.len(), 1);
    assert!(found[0].debug_gated, "offset {} not gated", found[0].offset);
    let path = own_map_path(&bytes, DECODE_LIMIT, MARKER_LIMIT);
    assert!(matches!(path, OwnMapPath::DebugOnly { .. }));
    assert!(!path.owns_its_map());
    // and the row's map is what the session enters.
    let row = TriggerMapEntry {
        map: Some(393),
        own_map: Some(393),
        ..TriggerMapEntry::default()
    };
    assert_eq!(entry_map(&row), Some(393));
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
fn authored_preview_pose_does_not_skip_a_conditional_current_pose_for_a_later_one() {
    let mut commands = debug_gate(3);
    commands.push((0x40, 0, vec![317]));
    commands.push((0x0f, 0, vec![]));
    // One path bypasses the first current-character pose. Even though a
    // later pose is shared, the entry context is already conditional and
    // the scanner must not choose whichever later teleport looks useful.
    commands.push((0x02, 0, vec![0x0200_0006, 0, 0]));
    commands.push((
        0x30,
        0x81,
        vec![1, 0x0001_0000, 10.0f32.to_bits(), 0, 20.0f32.to_bits()],
    ));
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
fn authored_preview_pose_does_not_cross_scene_animation() {
    let mut commands = debug_gate(3);
    commands.push((0x40, 0, vec![317]));
    commands.push((0x0f, 0, vec![]));
    commands.push((0x23, 1, vec![1, 7, 1]));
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
fn authored_preview_pose_refuses_an_entry_edge_that_bypasses_the_retail_prefix() {
    // From byte 12, the first condition's base is byte 28 and +18 words
    // lands on the end after the retail pose. The later flag-8000 gate is
    // still well formed, but it does not dominate the entry any more.
    let mut commands = vec![(0x02, 0, vec![0x0200_0012, 0, 0])];
    commands.extend(debug_gate(2));
    commands.push((0x40, 0, vec![317]));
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
fn a_later_different_map_does_not_reclassify_the_chain_own_map() {
    // 660/1's shape: its chain-own map is debug-only, then the retail body
    // stages and changes to a different map. Generic payload diagnostics
    // see a retail source, while the map-specific diagnostic does not
    // mistake map 394 for the chain's map 391.
    let mut commands = debug_gate(2);
    commands.push((0x40, 0, vec![391]));
    commands.push((0x40, 1, vec![394]));
    commands.push((0x44, 0x33, vec![]));
    commands.push((0x00, 0, vec![]));
    let bytes = payload(&commands);
    let path = own_map_path(&bytes, DECODE_LIMIT, MARKER_LIMIT);
    assert!(path.owns_its_map(), "{path:?}");
    assert!(matches!(
        own_map_source_path(&bytes, 391, DECODE_LIMIT, MARKER_LIMIT),
        OwnMapPath::DebugOnly { .. }
    ));
    let row = TriggerMapEntry {
        map: Some(396),
        candidates: vec![396],
        own_map: Some(391),
        ..TriggerMapEntry::default()
    };
    assert_eq!(entry_map(&row), Some(396));
}

#[test]
fn setting_map_and_an_unstaged_change_are_not_map_sources() {
    let bytes = payload(&[(0x42, 3, vec![]), (0x44, 0x33, vec![]), (0x00, 0, vec![])]);
    assert!(map_display_commands(&bytes, DECODE_LIMIT, MARKER_LIMIT).is_empty());
    assert_eq!(
        own_map_path(&bytes, DECODE_LIMIT, MARKER_LIMIT),
        OwnMapPath::None
    );
}

#[test]
fn a_staged_load_is_the_source_of_command_44s_map() {
    let bytes = payload(&[
        (0x40, 1, vec![394]),
        (0x44, 0x33, vec![]),
        (0x00, 0, vec![]),
    ]);
    let found = map_display_commands(&bytes, DECODE_LIMIT, MARKER_LIMIT);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].opcode, 0x44);
    assert_eq!(found[0].map, Some(394));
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

#[test]
fn an_override_without_a_source_origin_is_rejected() {
    let row = TriggerMapEntry {
        entry_source: EntrySource::Npc,
        ..TriggerMapEntry::default()
    };
    assert_eq!(entry_map(&row), None);
    assert_eq!(entry_map_with_override(&row, None), Ok(None));
    assert_eq!(
        entry_map_with_override(&row, Some(296)),
        Err(EntryMapError {
            requested: 296,
            candidates: Vec::new(),
        })
    );
}

#[test]
fn a_row_with_no_own_map_claim_keeps_its_trigger_map_whatever_the_payload_shows() {
    // 419/1, 501/5, 501/6, 508/2 and 701/1 display a map only after their
    // first content line, so the chain records no `own_map` and the console
    // still entered them on the trigger's map. The payload is not asked.
    let bytes = payload(&[(0x40, 0, vec![6]), (0x00, 0, vec![])]);
    assert!(own_map_path(&bytes, DECODE_LIMIT, MARKER_LIMIT).owns_its_map());
    let row = TriggerMapEntry {
        map: Some(170),
        own_map: None,
        ..TriggerMapEntry::default()
    };
    assert_eq!(entry_map(&row), Some(170));
}

#[test]
fn an_event_value_map_operand_still_counts_as_displaying_a_map() {
    // Argument bit 7 makes the operand an event value (`command_40`), so
    // the map is unknown — but the slot-0 load is real and the event owns
    // whatever it loads.
    let bytes = payload(&[(0x40, 0x80, vec![7]), (0x00, 0, vec![])]);
    let found = map_display_commands(&bytes, DECODE_LIMIT, MARKER_LIMIT);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].map, None);
    assert!(own_map_path(&bytes, DECODE_LIMIT, MARKER_LIMIT).owns_its_map());
}

#[test]
fn the_rotation_scale_matches_the_entry_format() {
    // pi/2048.
    let scale = f32::from_bits(STAND_ROTATION_SCALE_BITS);
    assert!((scale - std::f32::consts::PI / 2048.0).abs() < 1e-9);
}
