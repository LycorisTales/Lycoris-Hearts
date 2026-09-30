use super::{map_path, schedule_list_maps};

fn payload(commands: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::from(&b"EVD\x01\0\0\0\0\0\0\0\0"[..]);
    for word in commands {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    let table_word = (bytes.len() / 4) as u32;
    bytes[8..12].copy_from_slice(&table_word.to_le_bytes());
    // A valid empty marker table. It is payload data, not another command.
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes
}

#[test]
fn event_map_scan_stops_at_authored_marker_data_and_requires_a_real_source() -> std::io::Result<()>
{
    let with_source = payload(&[0x0000_0140, 754, 0x0000_00ff]);
    let row = map_path(&with_source)?;
    assert_eq!(row["class"], "has_console_display_source");
    assert_eq!(row["display_sources"][0]["map"], 754);
    assert_eq!(row["parse_slice"]["command_end"], 24);
    assert!(row["parse_slice"]["command_walk_stop"].is_null());

    let controls_only = payload(&[0x0000_0042, 0x0000_0044, 0x0000_00ff]);
    let row = map_path(&controls_only)?;
    assert_eq!(row["class"], "no_display_source");
    assert!(row["display_sources"].as_array().is_some_and(Vec::is_empty));
    assert_eq!(
        row["all_map_control_commands"][1]["note"],
        "bare promote has no map source in this payload"
    );
    Ok(())
}

#[test]
fn schedule_map_command_keeps_argument_and_full_operand() -> std::io::Result<()> {
    let mut bytes = Vec::from(&b"EVD\x01\0\0\0\0\0\0\0\0"[..]);
    bytes.extend_from_slice(&0x8002_01c1u32.to_le_bytes());
    bytes.extend_from_slice(&0xa5a5_020bu32.to_le_bytes());
    bytes.extend_from_slice(&0xffu32.to_le_bytes());
    let row = schedule_list_maps(&bytes)?;
    assert_eq!(row["candidate_maps"], serde_json::json!([523]));
    assert_eq!(row["commands_c1"][0]["argument"], 2);
    assert_eq!(row["commands_c1"][0]["operand"], 0xa5a5_020bu32);
    Ok(())
}
