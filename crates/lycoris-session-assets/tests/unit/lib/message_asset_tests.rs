use super::*;

fn le(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// ReMiX `186#751/15~0/1` and `/16`: a sixteen-byte RMF member whose packet
/// count lies past the script's decode buffer. The attachment succeeds and no
/// packet resolves, which is `GetPacketAddress`'s NULL: no window, no error.
#[test]
fn a_header_cut_short_resolves_no_packet() -> io::Result<()> {
    let mut container = Vec::from(*b"RMF1");
    container.extend(le(&[0xce, 0, 0x264]));
    for build in [GameBuild::Usa, GameBuild::Japan] {
        for packet in [0, 1, 7] {
            assert!(message_asset_from_rmf(&container, packet, build)?.is_none());
        }
    }
    Ok(())
}

/// ReMiX `186#999/3~0/1`: packet 1's offset lands mid-stream and reads a
/// speaker word of `0xFF8A2004`. Packet 0 still resolves whole, and packet 1
/// resolves to its own bytes for the talk runtime to open no window on.
#[test]
fn a_mid_stream_packet_does_not_take_its_neighbours_down() -> io::Result<()> {
    let mut first = le(&[1, 1, 0x14]);
    first.extend([0x0f, 0x25, 0, 0, 1, 0, 0x30, 0, 0, 0]);
    let second = [
        0x07, 0x10, 0x00, 0x03, 0x04, 0x20, 0x8a, 0xff, 0xbe, 0x00, 0x0e, 0x4e, 0x03, 0x00, 0x01,
        0x00, 0x00, 0x00,
    ];
    let first_at = 0x20u32;
    let second_at = first_at + first.len() as u32;
    let mut container = Vec::from(*b"RMF1");
    container.extend(le(&[0xce, 0, 0, 2, 0, first_at, second_at]));
    container.extend(&first);
    container.extend(second);

    let whole = message_asset_from_rmf(&container, 0, GameBuild::Usa)?
        .ok_or_else(|| io::Error::other("packet 0"))?;
    assert_eq!(&whole.packet[..], &first[..]);
    let broken = message_asset_from_rmf(&container, 1, GameBuild::Usa)?
        .ok_or_else(|| io::Error::other("packet 1"))?;
    assert_eq!(&broken.packet[..], &second[..]);
    Ok(())
}
