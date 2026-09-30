use super::*;

fn record(colour: [f32; 3], kind_word: u32) -> Vec<u8> {
    let mut payload = vec![0u8; RECORD_BYTES];
    for (lane, value) in colour.iter().enumerate() {
        payload[lane * 4..lane * 4 + 4].copy_from_slice(&value.to_bits().to_le_bytes());
    }
    for (index, byte) in (0x0c..0x1c).enumerate() {
        payload[byte] = (index as u8).wrapping_add(0x40);
    }
    payload[0x1c..0x20].copy_from_slice(&kind_word.to_le_bytes());
    payload
}

#[test]
fn the_handler_clamps_each_lane_at_zero_and_keeps_the_unread_bytes() -> io::Result<()> {
    let decoded = AmbientRecord::decode(&record([0.5, -0.25, 2.0], 0x0000_010b), 0, 16)?;
    assert_eq!(decoded.colour()?, [0.5, 0.0, 2.0]);
    assert!(decoded.authored_scale_flags);
    assert!(matches!(
        decoded.scale_flag_mode(),
        lycoris_assets::transform::ScaleFlagMode::Authored
    ));
    assert_eq!(decoded.unread[0], 0x40);
    assert_eq!(decoded.unread[15], 0x4f);
    assert_eq!(decoded.kind_word, 0x0000_010b);
    Ok(())
}

/// `c.lt.s` is a strict comparison, so a stored negative zero is left
/// alone: `-0.0 < 0.0` is false and the `mov.s` never runs.
#[test]
fn negative_zero_is_not_replaced() -> io::Result<()> {
    let decoded = AmbientRecord::decode(&record([-0.0, 0.0, -1.0], 0x0000_000b), 0, 16)?;
    let colour = decoded.colour()?;
    assert!(colour[0].is_sign_negative() && colour[0] == 0.0);
    assert!(colour[1].is_sign_positive());
    assert_eq!(colour[2], 0.0);
    assert!(!decoded.authored_scale_flags);
    assert!(matches!(
        decoded.scale_flag_mode(),
        lycoris_assets::transform::ScaleFlagMode::ForceInherit
    ));
    Ok(())
}

/// The stale-revision stamp: the ambient still decodes, because the
/// handler stores it before the test, but the tree carrying it would not
/// load. A truncated record is a real decode error.
#[test]
fn a_wrong_revision_byte_is_reported_rather_than_swallowed() -> io::Result<()> {
    let stale = AmbientRecord::decode(&record([1.0; 3], 0x0000_010a), 0, 16)?;
    assert_eq!(stale.node_kind(), 0x0a);
    assert!(!stale.accepted_by_create_tree());
    assert_eq!(stale.colour()?, [1.0; 3]);
    let mut seed = AmbientSeed::default();
    seed.records.push(stale);
    assert_eq!(seed.refused_by_create_tree().len(), 1);
    let live = AmbientRecord::decode(&record([1.0; 3], 0x0000_010b), 0, 16)?;
    assert!(live.accepted_by_create_tree());
    assert!(AmbientRecord::decode(&record([1.0; 3], 0x0000_010b)[..0x1f], 0, 16).is_err());
    Ok(())
}

#[test]
fn the_last_record_wins_and_the_scale_flag_byte_is_sticky() -> io::Result<()> {
    let mut seed = AmbientSeed::default();
    for (index, payload) in [
        record([0.25, 0.5, 0.75], 0x0000_010b),
        record([1.0, 1.0, 1.0], 0x0000_000b),
    ]
    .iter()
    .enumerate()
    {
        let decoded = AmbientRecord::decode(payload, 0, 16 + index * 0x24)?;
        seed.authored_scale_flags |= decoded.authored_scale_flags;
        seed.records.push(decoded);
    }
    assert_eq!(seed.manager_310()?, [1.0, 1.0, 1.0, 1.0]);
    assert!(seed.authored_scale_flags);
    assert!(matches!(
        seed.scale_flag_mode(),
        lycoris_assets::transform::ScaleFlagMode::Authored
    ));
    assert_eq!(AmbientSeed::default().manager_310()?, CONSTRUCTED);
    Ok(())
}
