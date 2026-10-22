use super::{PreparedFogColour, map_install_colour};
use std::io;

fn environment_fixture(records: &[[u8; 32]]) -> Vec<u8> {
    let mut payload = Vec::new();
    for word in [2u32, 0, 0] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    for record in records {
        payload.extend_from_slice(&4u32.to_le_bytes());
        payload.extend_from_slice(record);
    }
    payload.extend_from_slice(&1u32.to_le_bytes());
    let mut bytes = b"FSS\0".to_vec();
    for word in [payload.len() as u32, 0, 0] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend(payload);
    bytes
}

#[test]
fn map_install_colour_uses_the_final_record_even_when_fog_is_disabled() -> io::Result<()> {
    // Literal USA map 761 opcode-4 payload, not a screenshot-derived tint.
    let cave = [
        0xc2, 0xc0, 0xc0, 0x3e, 0x8d, 0x8c, 0x0c, 0x3f, 0xcc, 0xca, 0xca, 0x3e, 0x01, 0x96, 0xff,
        0x00, 0x17, 0x16, 0x10, 0x00, 0x14, 0x05, 0x00, 0x00, 0xd0, 0x07, 0x00, 0x00, 0x0b, 0x01,
        0x00, 0x00,
    ];
    assert_eq!(
        map_install_colour(Some(&environment_fixture(&[cave])))?,
        Some(0x101617)
    );
    let mut disabled = cave;
    disabled[12] = 0;
    assert_eq!(
        map_install_colour(Some(&environment_fixture(&[disabled])))?,
        Some(0x101617)
    );
    disabled[16..20].copy_from_slice(&0xab112233u32.to_le_bytes());
    assert_eq!(
        map_install_colour(Some(&environment_fixture(&[cave, disabled])))?,
        Some(0x112233)
    );
    Ok(())
}

/// One literal two-key `FogColor` vector controller in a real FAS/HFAS
/// chain. The cache must own it after these source bytes are dropped.
fn fixture() -> Vec<u8> {
    let mut track = vec![0u8; 0x20];
    track[..8].copy_from_slice(b"FogColor");
    track[0x14..0x16].copy_from_slice(&1i16.to_le_bytes());
    let mut channel = vec![0u8; 0x10];
    channel[3] = 0xe2;
    channel[4..6].copy_from_slice(&1i16.to_le_bytes());
    channel[6..8].copy_from_slice(&2i16.to_le_bytes());
    channel[8..12].copy_from_slice(&48u32.to_le_bytes());
    for value in [0.0f32, 0.0, 0.0, 0.0, 1.0, 0.5, 0.25, 120.0] {
        channel.extend_from_slice(&value.to_le_bytes());
    }
    track.extend(channel);

    let mut header = vec![0u8; 0x20];
    header[..4].copy_from_slice(&1u32.to_le_bytes());
    header[4..8].copy_from_slice(&1u32.to_le_bytes());
    header[8..12].copy_from_slice(&fas_version().to_le_bytes());
    header[12..16].copy_from_slice(&120.0f32.to_le_bytes());
    header.extend_from_slice(&16u32.to_le_bytes());

    let mut bytes = Vec::new();
    let first_length = track.len() as u32 + 16;
    for (magic, payload, previous, next) in [
        (*b"FAS\0", track, 0, first_length),
        (*b"HFAS", header, first_length, 0),
    ] {
        bytes.extend_from_slice(&magic);
        for word in [payload.len() as u32, previous, next] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend(payload);
    }
    bytes
}

fn fas_version() -> u32 {
    lycoris_formats::fas::HFAS_VERSION
}

#[test]
fn prepared_channel_survives_source_drop_and_samples_without_reparse() -> io::Result<()> {
    let prepared = {
        let bytes = fixture();
        PreparedFogColour::prepare(Some(&bytes), 64)?
            .ok_or_else(|| io::Error::other("fixture FogColor was not selected"))?
    };
    assert_eq!(prepared.sample(0)?, [0.0; 3]);
    assert_eq!(prepared.sample(2_613_780)?, [0.5, 0.25, 0.125]);
    Ok(())
}
