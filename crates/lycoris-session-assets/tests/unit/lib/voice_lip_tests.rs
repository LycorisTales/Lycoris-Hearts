use super::*;

#[test]
fn primary_voice_duration_and_lip_follow_selected_release_while_recording_stays_independent()
-> io::Result<()> {
    let (Some(usa), Some(japan)) = (
        std::env::var_os("LYCORIS_USA_ISO"),
        std::env::var_os("LYCORIS_JAPAN_ISO"),
    ) else {
        eprintln!("skipped: set both supplied source paths for primary timing checks");
        return Ok(());
    };
    let usa = std::path::PathBuf::from(usa);
    let japan = std::path::PathBuf::from(japan);
    let alias = 10_101_001;
    for (active, selected) in [(&usa, &japan), (&japan, &usa)] {
        let (mut assets, _, _) = SourceAssets::open(active)?;
        let mut other = voice_source::SecondaryVoiceSource::open(selected)?;
        let selected_length = other
            .length(alias)?
            .ok_or_else(|| io::Error::other("selected voice length missing"))?;
        let active_length = assets
            .voice_length(alias)?
            .ok_or_else(|| io::Error::other("active voice length missing"))?;
        let active_lip = assets.voice_lip(alias)?;
        let selected_lip = other.lip(alias)?;
        assert_ne!(
            active_length.samples, selected_length.samples,
            "fixture must exercise different real durations"
        );
        assert_ne!(
            active_lip, selected_lip,
            "fixture must exercise different lip keys"
        );
        assets.attach_primary_voice_source(selected, &Default::default())?;
        assert_eq!(assets.voice_length(alias)?, Some(selected_length));
        assert_eq!(
            assets.voice_lip(alias)?,
            selected_lip,
            "the mouth follows the take that plays"
        );
        assert!(
            assets.voice_length_secondary(alias)?.is_none(),
            "primary choice never enables recording or dual waits"
        );
        assets.attach_recording_voices(active, &[Some(Default::default()), None, None])?;
        assert_eq!(assets.voice_length_secondary(alias)?, Some(active_length));
        assert_eq!(assets.voice_length(alias)?, Some(selected_length));
        // Custom (and the mixes) keep some speakers on the game's own source:
        // their lines keep the game's own take, keys included.
        let own = lycoris_formats::voice_cast::VoicePlan::new(|_| false, false);
        assets.attach_primary_voice_source(selected, &own)?;
        assert_eq!(assets.voice_length(alias)?, Some(active_length));
        assert_eq!(
            assets.voice_lip(alias)?,
            active_lip,
            "an own-source line keeps its keys"
        );
    }
    Ok(())
}

fn lip_container() -> Vec<u8> {
    let count = 4u32;
    let key_offset = 16u32;
    let value_offset = key_offset + count * 2;
    let mut payload = vec![0u8; 16];
    payload[4..8].copy_from_slice(&count.to_le_bytes());
    payload[8..12].copy_from_slice(&key_offset.to_le_bytes());
    payload[12..16].copy_from_slice(&value_offset.to_le_bytes());
    for key in [0u16, 12, 20, 30] {
        payload.extend_from_slice(&key.to_le_bytes());
    }
    payload.extend_from_slice(&[0, 7, 0, 3]);

    let inner_size = 16u32 + u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let outer_size = 16u32 + inner_size;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"LIP ");
    bytes.extend_from_slice(&outer_size.to_le_bytes());
    bytes.extend_from_slice(&outer_size.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(b"VSC ");
    bytes.extend_from_slice(&inner_size.to_le_bytes());
    bytes.extend_from_slice(&inner_size.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&payload);
    bytes
}

#[test]
fn the_voice_container_supplies_its_own_lip_envelope() -> io::Result<()> {
    let lip = parse_voice_lip(&lip_container())?
        .ok_or_else(|| io::Error::other("fixture LIP/VSC was not found"))?;
    assert_eq!(lip.len(), 4);
    assert_eq!(lip.value_at(0.0, 6.0), 0);
    assert_eq!(lip.value_at(4.0, 6.0), 7);
    assert_eq!(lip.value_at(12.0, 6.0), 0);
    Ok(())
}
